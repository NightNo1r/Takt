use chrono::{DateTime, Days, Local, NaiveDate, NaiveDateTime, TimeZone};

// Date-only tasks are due at 09:00 local, including across daylight-saving changes.
pub(super) fn due(value: &str) -> Option<DateTime<Local>> {
    if let Ok(date) = DateTime::parse_from_rfc3339(value) {
        return Some(date.with_timezone(&Local));
    }
    let wall = if value.len() == 10 {
        NaiveDate::parse_from_str(value, "%Y-%m-%d")
            .ok()?
            .and_hms_opt(9, 0, 0)?
    } else {
        NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f")
            .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M"))
            .ok()?
    };
    self::wall(wall)
}

pub(super) fn wall(wall: NaiveDateTime) -> Option<DateTime<Local>> {
    // JavaScript Date picks the first repeated time and advances nonexistent times by the DST gap.
    let actual = Local
        .from_local_datetime(&wall)
        .earliest()
        .filter(|d| d.naive_local() == wall);
    let Some(prior) = wall
        .checked_sub_days(Days::new(1))
        .and_then(|d| Local.from_local_datetime(&d).earliest())
    else {
        return actual;
    };
    let earlier = prior
        .offset()
        .from_local_datetime(&wall)
        .single()?
        .with_timezone(&Local);
    if earlier.naive_local() == wall {
        Some(earlier)
    } else {
        actual.or(Some(earlier))
    }
}

pub(super) fn local_date(value: &str) -> Option<String> {
    due(value).map(|date| date.format("%Y-%m-%dT%H:%M").to_string())
}

pub(super) fn offset(offset: &str) -> (i64, &'static str) {
    match offset {
        "15m" => (15 * 60, "Task due in 15 minutes"),
        "1h" => (60 * 60, "Task due in 1 hour"),
        "1d" => (24 * 60 * 60, "Task due in 1 day"),
        _ => (0, "Task due now"),
    }
}
