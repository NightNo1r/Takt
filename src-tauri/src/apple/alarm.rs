use super::dates;
use crate::domain::ReminderSpec;
use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

// EventKit exposes absolute alarms and offsets. Keep wall-clock schedules in Takt.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Alarm {
    Absolute { epoch: i64 },
    Before { minutes: u32 },
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Mirror {
    pub fixed: BTreeSet<Alarm>,
    pub rolling: BTreeSet<Alarm>,
}

impl Mirror {
    pub fn from_task(db: &Connection, task: &str, fixed: BTreeSet<Alarm>) -> Result<Self> {
        let rolling =
            super::notifications::cloud_repeats(db, task, chrono::Utc::now().timestamp())?
                .into_iter()
                .map(|epoch| Alarm::Absolute { epoch })
                .collect();
        Ok(Self { fixed, rolling })
    }

    pub fn effective(&self) -> BTreeSet<Alarm> {
        self.fixed.union(&self.rolling).cloned().collect()
    }
}

#[derive(Default)]
pub(super) struct Schedule {
    pub offset: Option<String>,
    pub times: Vec<String>,
    pub rules: Vec<ReminderSpec>,
    pub paused_until: Option<i64>,
}

impl Schedule {
    fn offset(&self) -> Option<Alarm> {
        let offset = self.offset.as_deref().unwrap_or("at_due");
        (offset != "off" && (self.times.is_empty() || self.offset.is_some())).then(|| {
            Alarm::Before {
                minutes: (dates::offset(offset).0 / 60) as u32,
            }
        })
    }

    fn clock(due: &str, time: &str) -> Option<Alarm> {
        let date = dates::due(due)?.date_naive();
        Some(Alarm::Absolute {
            epoch: dates::due(&format!("{date}T{time}"))?.timestamp(),
        })
    }

    fn spec(rule: &ReminderSpec, due: Option<&str>) -> Option<Alarm> {
        match rule {
            ReminderSpec::Before { minutes } if due.is_some() => {
                Some(Alarm::Before { minutes: *minutes })
            }
            ReminderSpec::Absolute { at } => Some(Alarm::Absolute {
                epoch: dates::due(at)?.timestamp(),
            }),
            _ => None,
        }
    }

    pub(super) fn allowed(&self, alarm: &Alarm, due: Option<&str>) -> bool {
        let Some(until) = self.paused_until else {
            return true;
        };
        let at = match alarm {
            Alarm::Absolute { epoch } => Some(*epoch),
            Alarm::Before { minutes } => due
                .and_then(dates::due)
                .map(|d| d.timestamp() - i64::from(*minutes) * 60),
        };
        at.is_some_and(|at| at >= until)
    }

    pub fn alarms(&self, due: Option<&str>) -> BTreeSet<Alarm> {
        self.all_alarms(due)
            .into_iter()
            .filter(|a| self.allowed(a, due))
            .collect()
    }

    fn all_alarms(&self, due: Option<&str>) -> BTreeSet<Alarm> {
        let mut alarms: BTreeSet<_> = self
            .rules
            .iter()
            .filter_map(|s| Self::spec(s, due))
            .collect();
        if let Some(due) = due {
            alarms.extend(self.offset());
            alarms.extend(self.times.iter().filter_map(|t| Self::clock(due, t)));
        }
        alarms
    }

    // Keep the user's clock/offset representation when the phone changed a different alarm.
    pub fn pulled(&self, due: Option<&str>, remote: &BTreeSet<Alarm>) -> Result<Value> {
        // Alarms withheld on this Mac still belong to the task when other phone edits arrive.
        let mut remote = remote.clone();
        remote.extend(
            self.all_alarms(due)
                .into_iter()
                .filter(|a| !self.allowed(a, due)),
        );
        let mut added = remote.clone();
        let mut offset = "off";
        if due.is_some() {
            if let Some(alarm) = self.offset() {
                if remote.contains(&alarm) {
                    offset = self.offset.as_deref().unwrap_or("at_due");
                    added.remove(&alarm);
                }
            }
        }
        let mut times = vec![];
        for time in &self.times {
            let Some(alarm) = due.and_then(|d| Self::clock(d, time)) else {
                continue;
            };
            if remote.contains(&alarm) {
                added.remove(&alarm);
                times.push(time);
            }
        }
        let mut rules = vec![];
        for rule in &self.rules {
            if let Some(alarm) = Self::spec(rule, due) {
                if !remote.contains(&alarm) {
                    continue;
                }
                added.remove(&alarm);
            }
            rules.push(rule.clone());
        }
        for alarm in added {
            rules.push(match alarm {
                Alarm::Before { minutes } => ReminderSpec::Before { minutes },
                Alarm::Absolute { epoch } => ReminderSpec::Absolute {
                    at: DateTime::from_timestamp(epoch, 0)
                        .context("Invalid EventKit alarm date")?
                        .to_rfc3339_opts(SecondsFormat::Secs, true),
                },
            });
        }
        Ok(json!({"reminderOffset":offset,"reminderTimes":times,"reminderRules":rules}))
    }
}
