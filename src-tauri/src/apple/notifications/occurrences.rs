//! Page real instants directly from a rule's cadence, including years spent outside the native queue.
use super::{Rule, RULES};
use anyhow::{ensure, Context, Result};
use chrono::DateTime;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const MAX_PAGE: usize = 100;
const LAST_RFC3339_SECOND: i64 = 253_402_300_799;
const CALENDAR_WINDOW: i64 = 63 * 86_400;

#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum View {
    #[default]
    History,
    Upcoming,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Query {
    view: View,
    cursor: Option<String>,
    task_id: Option<String>,
    limit: Option<usize>,
}

pub(super) fn parse_signal(signal: &str) -> Result<(&str, i64)> {
    let (generation, time) = signal.split_once('.').context("Invalid reminder signal")?;
    ensure!(
        generation.len() == 32 && generation.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid reminder generation"
    );
    let at = time.parse().context("Invalid reminder timestamp")?;
    ensure!(
        DateTime::from_timestamp(at, 0).is_some(),
        "Invalid reminder timestamp"
    );
    Ok((generation, at))
}

// Fixed times, receipt times and each cadence contribute at most one page of distinct candidates.
fn rule_times(
    db: &Connection,
    rule: &Rule,
    from: i64,
    end: i64,
    view: View,
    size: usize,
) -> Result<Vec<i64>> {
    let upcoming = view == View::Upcoming;
    let mut times = BTreeSet::new();
    let fixed = rule.fixed.range(from..=end).map(|(&at, _)| at);
    if upcoming {
        times.extend(fixed.take(size));
    } else {
        times.extend(fixed.rev().take(size));
    }
    let order = if upcoming { "ASC" } else { "DESC" };
    for column in ["at", "snooze_until"] {
        let mut query = db.prepare_cached(&format!(
            "SELECT DISTINCT {column} FROM reminder_receipts
            WHERE rule_id=? AND {column} BETWEEN ? AND ? ORDER BY {column} {order} LIMIT ?"
        ))?;
        let rows = query.query_map(params![rule.id, from, end, size as i64], |row| {
            row.get::<_, i64>(0)
        })?;
        for at in rows {
            times.insert(at?);
        }
    }
    for (first, step) in rule.first_repeats(from) {
        if first > end {
            continue;
        }
        let count = (end - first) / step + 1;
        let n = count.min(size as i64);
        let start = if upcoming { 0 } else { count - n };
        times.extend((start..start + n).map(|i| first + i * step));
    }

    // Stop reading calendar dates once even a new wall-clock match could not enter this page.
    let mut lo = from.max(rule.calendar_from);
    let mut hi = rule.calendar_end(end);
    let span = if rule
        .calendar
        .iter()
        .any(|spec| matches!(spec, crate::domain::ReminderSpec::Interval { .. }))
    {
        86_400
    } else {
        CALENDAR_WINDOW
    };
    while !rule.calendar.is_empty() && lo <= hi {
        if upcoming {
            if let Some(&cutoff) = times.iter().nth(size - 1) {
                hi = hi.min(cutoff);
            }
            if lo > hi {
                break;
            }
            let stop = hi.min(lo + span);
            times.extend(rule.calendar_slots(lo, stop));
            lo = stop + 1;
        } else {
            if let Some(&cutoff) = times.iter().rev().nth(size - 1) {
                lo = lo.max(cutoff);
            }
            if lo > hi {
                break;
            }
            let start = lo.max(hi - span);
            times.extend(rule.calendar_slots(start, hi));
            hi = start - 1;
        }
    }
    Ok(if upcoming {
        times.into_iter().take(size).collect()
    } else {
        times.into_iter().rev().take(size).collect()
    })
}

pub(super) fn page(db: &Connection, options: &Value, now: i64) -> Result<Value> {
    let query: Query = if options.is_null() {
        Query::default()
    } else {
        serde_json::from_value(options.clone())?
    };
    let limit = query.limit.unwrap_or(25);
    ensure!(
        (1..=MAX_PAGE).contains(&limit),
        "Reminder page limit must be 1..100"
    );
    let cursor = query.cursor.as_deref().map(parse_signal).transpose()?;
    let upcoming = query.view == View::Upcoming;
    let mut result = BTreeMap::new();
    let mut statement = db.prepare(&format!(
        "{RULES} WHERE t.deleted_at IS NULL
        AND (?1 IS NULL OR r.task_id=?1) AND (?2=0 OR r.stopped IS NULL)"
    ))?;
    let mut rules = statement.query(params![query.task_id, upcoming])?;
    while let Some(row) = rules.next()? {
        let rule = Rule::from_row(row)?;
        let (mut from, mut end) = if upcoming {
            (rule.started.max(now + 1), LAST_RFC3339_SECOND)
        } else {
            (rule.started, now.min(rule.stopped.unwrap_or(now)))
        };
        // Include equal timestamps from other generations exactly once across page boundaries.
        if let Some((id, at)) = cursor {
            if upcoming {
                from = from.max(at + i64::from(rule.id.as_str() <= id));
            } else {
                end = end.min(at - i64::from(rule.id.as_str() >= id));
            }
        }
        if from > end {
            continue;
        }
        for at in rule_times(db, &rule, from, end, query.view, limit + 1)? {
            result.insert(
                (at, rule.id.clone()),
                (
                    rule.task.clone(),
                    rule.title.clone(),
                    rule.stopped.is_none(),
                ),
            );
            if result.len() > limit + 1 {
                if upcoming {
                    result.pop_last();
                } else {
                    result.pop_first();
                }
            }
        }
    }

    let has_more = result.len() > limit;
    let mut receipt = db.prepare_cached(
        "SELECT observed,action,snooze_until FROM reminder_receipts WHERE rule_id=? AND at=?",
    )?;
    let mut items = Vec::new();
    while items.len() < limit {
        let Some(((at, generation), (task, title, active))) = (if upcoming {
            result.pop_first()
        } else {
            result.pop_last()
        }) else {
            break;
        };
        let (observed, action, until): (bool, Option<String>, Option<i64>) = receipt
            .query_row(params![generation, at], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?
            .unwrap_or_default();
        let state = match action.as_deref() {
            Some("done") => "completed",
            Some(_) => "snoozed",
            None if observed => "delivered",
            None if upcoming => "planned",
            None => "unconfirmed",
        };
        items.push(json!({"signal":format!("{generation}.{at}"),"taskId":task,"title":title,"at":at,
            "state":state,"active":active,"actionable":active && action.is_none(),"snoozeUntil":until}));
    }
    Ok(json!({"nextCursor":items.last().filter(|_|has_more).map(|i|&i["signal"]),"items":items}))
}
