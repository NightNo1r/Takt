use super::{put_setting, reminder_times, setting, DAILY_REMINDERS};
use anyhow::{ensure, Result};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{json, Value};

pub(super) const BOARD_WEEKDAYS: &str = "notifications.board_weekdays";
const ALL_DAYS: &str = "[1,2,3,4,5,6,7]";

#[derive(Serialize)]
pub(crate) struct BoardSchedule {
    pub(crate) weekdays: Vec<u8>,
    pub(crate) times: Vec<String>,
}

fn weekdays(value: &Value) -> Result<Vec<u8>> {
    let mut days: Vec<u8> = serde_json::from_value(value.clone())?;
    ensure!(
        days.iter().all(|day| (1..=7).contains(day)),
        "Choose weekdays from 1 (Monday) to 7 (Sunday)"
    );
    days.sort_unstable();
    days.dedup();
    Ok(days)
}

pub(crate) fn read(db: &Connection) -> Result<BoardSchedule> {
    // Profiles created before weekday selection repeat their existing times every day.
    let days = setting(db, BOARD_WEEKDAYS)?;
    let times = setting(db, DAILY_REMINDERS)?;
    let clocks = serde_json::from_str(times.as_deref().unwrap_or("[]"))?;
    Ok(BoardSchedule {
        weekdays: weekdays(&serde_json::from_str(days.as_deref().unwrap_or(ALL_DAYS))?)?,
        times: reminder_times(&clocks)?
            .into_iter()
            .map(str::to_owned)
            .collect(),
    })
}

pub(super) fn write_field(db: &Connection, key: &str, value: &Value) -> Result<String> {
    let normalized = if key == BOARD_WEEKDAYS {
        serde_json::to_string(&weekdays(value)?)?
    } else {
        serde_json::to_string(&reminder_times(value)?)?
    };
    put_setting(db, key, &normalized)?;
    Ok(normalized)
}

pub(super) fn update(db: &Connection, patch: &Value) -> Result<Value> {
    // CLI updates commit both fields together and leave omitted fields intact.
    ensure!(
        patch.as_object().is_some_and(|fields| !fields.is_empty()
            && fields
                .keys()
                .all(|key| matches!(key.as_str(), "weekdays" | "times"))),
        "Expected weekdays or times"
    );
    for (field, key) in [("weekdays", BOARD_WEEKDAYS), ("times", DAILY_REMINDERS)] {
        if let Some(value) = patch.get(field) {
            write_field(db, key, value)?;
        }
    }
    Ok(json!(read(db)?))
}
