use super::*;
use chrono::{DateTime, Local, NaiveDate};
use jiff::{tz::TimeZone, Timestamp};
use rusqlite::{functions::FunctionFlags, types::Value as SqlValue};

// Date-only values use local civil midnight. Explicit offsets identify instants, including DST folds.
pub(super) fn in_zone(value: &str, zone: &TimeZone) -> Option<Timestamp> {
    let value = value.replace(' ', "T");
    if let Some(instant) = recurrence::offset_time(&value) {
        return Timestamp::from_millisecond(instant.timestamp_millis()).ok();
    }
    let wall = recurrence::wall(&value)?;
    let civil = wall
        .format("%Y-%m-%dT%H:%M:%S%.f")
        .to_string()
        .parse::<jiff::civil::DateTime>()
        .ok()?;
    Some(civil.to_zoned(zone.clone()).ok()?.timestamp())
}

fn timestamp(value: &str) -> Option<i64> {
    Some(in_zone(value, &TimeZone::system())?.as_millisecond())
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DIRECTONLY;
    db.create_scalar_function("takt_millis", 1, flags, |c| {
        Ok(c.get::<Option<String>>(0)?.as_deref().and_then(timestamp))
    })?;
    db.create_scalar_function("takt_day", 1, flags, |c| {
        Ok(c.get::<Option<String>>(0)?
            .as_deref()
            .and_then(timestamp)
            .and_then(|ms| Timestamp::from_millisecond(ms).ok())
            .map(|instant| instant.to_zoned(TimeZone::system()).date().to_string()))
    })?;
    db.create_scalar_function("takt_overdue_at", 1, flags, |c| {
        let value = c.get::<Option<String>>(0)?;
        Ok(value.as_deref().and_then(|v| {
            if v.len() == 10 {
                return timestamp(
                    &NaiveDate::parse_from_str(v, "%Y-%m-%d")
                        .ok()?
                        .succ_opt()?
                        .to_string(),
                );
            }
            timestamp(v)?.checked_add(1)
        }))
    })?;
    Ok(())
}

pub(super) fn select(
    db: &Connection,
    arg: &Value,
    mut predicates: Vec<&str>,
    mut values: Vec<SqlValue>,
) -> Result<Vec<Value>> {
    let clock: DateTime<Local> = Local::now();
    let day = clock.date_naive().to_string();
    // Bind both inclusive ranges before applying the view, ordering and pagination.
    for (lower, upper, after, before) in [
        (
            "dueFrom",
            "dueTo",
            "takt_day(due_date)>=?",
            "takt_day(due_date)<=?",
        ),
        (
            "planFrom",
            "planTo",
            "takt_day(planned_date)>=?",
            "takt_day(planned_date)<=?",
        ),
    ] {
        let parse = |key: &str| -> Result<Option<&str>> {
            let Some(v) = arg.get(key) else {
                return Ok(None);
            };
            let date = string(v)?;
            ensure!(
                date.len() == 10 && NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok(),
                "Expected YYYY-MM-DD for {key}."
            );
            Ok(Some(date))
        };
        let (from, to) = (parse(lower)?, parse(upper)?);
        ensure!(
            !from.zip(to).is_some_and(|(a, b)| a > b),
            "{lower} must precede or equal {upper}."
        );
        for (bound, predicate) in [(from, after), (to, before)] {
            if let Some(date) = bound {
                predicates.push(predicate);
                values.push(date.to_owned().into());
            }
        }
    }
    let view = arg
        .get("view")
        .map(|v| choice(v, &["all", "inbox", "today", "upcoming", "overdue"]))
        .transpose()?
        .unwrap_or("all");
    let today = arg
        .get("today")
        .map(|v| v.as_bool().ok_or_else(|| anyhow!("Expected today flag.")))
        .transpose()?;
    let open = "coalesce(status,'inbox') NOT IN ('done','cancelled')";
    for key in ["started", "withoutNextReminder"] {
        let Some(flag) = arg.get(key) else { continue };
        if !flag
            .as_bool()
            .ok_or_else(|| anyhow!("Expected {key} flag."))?
        {
            continue;
        }
        predicates.push(open);
        if key == "started" {
            predicates.push("takt_millis(planned_date)<=?");
            values.push(clock.timestamp_millis().into());
        } else {
            // Exclude tasks with a computed future slot before applying sort, offset and limit.
            let ids = crate::apple::next_reminder_tasks(db, clock.timestamp())?;
            predicates.push("id NOT IN (SELECT value FROM json_each(?))");
            values.push(serde_json::to_string(&ids)?.into());
        }
    }
    if let Some(flag) = arg.get("unscheduled") {
        if flag
            .as_bool()
            .ok_or_else(|| anyhow!("Expected unscheduled flag"))?
        {
            predicates.extend([open, "planned_date IS NULL AND due_date IS NULL"]);
        }
    }
    // The Started board scope spans days. An explicit Today flag still narrows the result.
    let today_scope = view == "today" && arg["started"] != true;
    if today_scope || today.is_some() {
        // A bookmark on a finished task lasts through its completion day.
        predicates.push("(CASE WHEN coalesce(status,'inbox') IN ('done','cancelled') THEN
            coalesce(today,0)=1 AND coalesce(takt_day(coalesce(completed_at,cancelled_at)),?)=?
            ELSE coalesce(today,0)=1 OR coalesce(takt_day(due_date),'')=? OR coalesce(takt_day(planned_date),'')=? END)=?");
        values.extend((0..4).map(|_| day.clone().into()));
        values.push((today.unwrap_or(true) as i64).into());
        if today_scope && today == Some(false) {
            predicates.push("0");
        }
    }
    let sort = arg
        .get("sort")
        .map(|v| choice(v, &["default", "due", "plan", "created", "priority"]))
        .transpose()?
        .unwrap_or("default");
    let mut order = match sort {
        "due" => "takt_millis(due_date) ASC NULLS LAST,id",
        "plan" => "takt_millis(planned_date) ASC NULLS LAST,id",
        "created" => "created_at DESC NULLS LAST,id",
        "priority" => {
            "CASE priority WHEN 'high' THEN 0 WHEN 'medium' THEN 1 WHEN 'low' THEN 2 ELSE 3 END,id"
        }
        _ => "\"order\",rowid",
    };
    match view {
        "inbox" if arg["withoutNextReminder"] != true => {
            predicates.push("status='inbox' AND parent_id IS NULL")
        }
        "upcoming" => {
            predicates.push(open);
            predicates.push("(takt_day(due_date)>? OR takt_day(planned_date)>?)");
            values.extend([day.clone().into(), day.clone().into()]);
            if sort == "default" {
                order="min(CASE WHEN takt_day(due_date)>? THEN takt_millis(due_date) ELSE 9223372036854775807 END, CASE WHEN takt_day(planned_date)>? THEN takt_millis(planned_date) ELSE 9223372036854775807 END),id";
            }
        }
        "overdue" => {
            predicates.push(open);
            predicates.push("takt_overdue_at(due_date)<=?");
            values.push(clock.timestamp_millis().into());
            if sort == "default" {
                order = "takt_overdue_at(due_date),id";
            }
        }
        _ => {}
    }
    let mut sql = format!(
        "SELECT * FROM tasks WHERE {} ORDER BY {order}",
        predicates.join(" AND ")
    );
    if view == "upcoming" && sort == "default" {
        values.extend([day.clone().into(), day.into()]);
    }
    let offset = arg
        .get("offset")
        .map(|v| {
            v.as_i64()
                .filter(|n| *n >= 0)
                .ok_or_else(|| anyhow!("Expected a non-negative offset."))
        })
        .transpose()?
        .unwrap_or(0);
    if arg.get("limit").is_some() || offset > 0 {
        sql.push_str(" LIMIT ? OFFSET ?");
        let limit = arg
            .get("limit")
            .map(|v| limit(Some(v), 500, 500))
            .transpose()?
            .map_or(-1, |n| n as i64);
        values.extend([limit.into(), offset.into()]);
    }
    rows(db, &sql, params_from_iter(values))
}
