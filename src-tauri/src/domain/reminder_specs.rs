use anyhow::{ensure, Context, Result};
use chrono::{DateTime, NaiveDateTime};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
pub(crate) struct IntervalWindow {
    pub(crate) start: String,
    pub(crate) end: String,
    pub(crate) weekdays: Vec<u8>,
}

fn normalize_days(days: &mut Vec<u8>) -> Result<()> {
    ensure!(
        !days.is_empty() && days.iter().all(|n| (1..=7).contains(n)),
        "Choose weekdays from 1 (Monday) to 7 (Sunday)"
    );
    days.sort_unstable();
    days.dedup();
    Ok(())
}

impl IntervalWindow {
    fn validate(&mut self) -> Result<()> {
        super::reminder_times(&json!([self.start, self.end]))?;
        ensure!(
            self.start < self.end,
            "Window end must follow its start on the same day."
        );
        normalize_days(&mut self.weekdays)
    }

    pub(super) fn parse(value: &Value) -> Result<Self> {
        let mut window: Self =
            serde_json::from_value(value.clone()).context("Invalid reminder window")?;
        window.validate()?;
        Ok(window)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum ReminderSpec {
    Planned {},
    Before {
        minutes: u32,
    },
    Interval {
        minutes: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<IntervalWindow>,
    },
    Absolute {
        at: String,
    },
    Daily {
        time: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<DateTime<chrono::Utc>>,
    },
    Weekly {
        weekdays: Vec<u8>,
        time: String,
    },
    Monthly {
        day: u8,
        time: String,
    },
}

// Canonical order keeps equivalent edits from restarting an active reminder generation.
pub(crate) fn reminder_specs(value: &Value) -> Result<Vec<ReminderSpec>> {
    let mut specs: Vec<ReminderSpec> =
        serde_json::from_value(value.clone()).context("Invalid reminder rules")?;
    for spec in &mut specs {
        match spec {
            ReminderSpec::Planned {} | ReminderSpec::Before { .. } => {}
            ReminderSpec::Interval { minutes, window } => {
                if let Some(window) = window {
                    window.validate()?;
                }
                ensure!(
                    (1..=10_080).contains(minutes),
                    "Reminder interval must be 1 to 10080 whole minutes."
                );
            }
            ReminderSpec::Absolute { at } => {
                if let Ok(date) = DateTime::parse_from_rfc3339(at) {
                    *at = date
                        .to_utc()
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                } else {
                    let date = NaiveDateTime::parse_from_str(at, "%Y-%m-%dT%H:%M")
                        .or_else(|_| NaiveDateTime::parse_from_str(at, "%Y-%m-%dT%H:%M:%S%.f"))
                        .context("Expected an ISO reminder date and time")?;
                    *at = date.format("%Y-%m-%dT%H:%M:%S").to_string();
                }
            }
            ReminderSpec::Weekly { weekdays, .. } => {
                normalize_days(weekdays)?;
            }
            ReminderSpec::Monthly { day, .. } => {
                ensure!((1..=31).contains(day), "Month day must be 1 to 31")
            }
            ReminderSpec::Daily { .. } => {}
        }
        if let ReminderSpec::Daily { time, .. }
        | ReminderSpec::Weekly { time, .. }
        | ReminderSpec::Monthly { time, .. } = spec
        {
            super::reminder_times(&json!([time]))?;
        }
    }
    specs.sort_unstable();
    specs.dedup();
    Ok(specs)
}
