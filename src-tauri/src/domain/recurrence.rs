use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, NaiveDateTime, Weekday};

use anyhow::{Context, Result};
use jiff::{tz::TimeZone, Timestamp};

enum Cadence {
    Days(u64),
    Months(u32),
    Weekdays,
    Weekday(u32),
}

fn cadence(rule: &str) -> Option<Cadence> {
    let normalized = rule.trim().to_ascii_lowercase();
    let words: Vec<_> = normalized.split_whitespace().collect();
    use Cadence::*;
    Some(match words.as_slice() {
        ["daily"] => Days(1),
        ["weekly"] => Days(7),
        ["monthly"] => Months(1),
        ["quarterly"] => Months(3),
        ["yearly" | "annually"] => Months(12),
        ["every", "weekday" | "workday"] => Weekdays,
        ["every", day] => {
            let names = [
                "monday",
                "tuesday",
                "wednesday",
                "thursday",
                "friday",
                "saturday",
                "sunday",
            ];
            Weekday(
                names
                    .iter()
                    .position(|name| name == day || &name[..3] == *day)? as u32,
            )
        }
        ["every", n, unit] => {
            let n = n.parse::<u32>().ok().filter(|n| *n > 0)?;
            match *unit {
                "day" | "days" => Days(n.into()),
                "week" | "weeks" => Days(u64::from(n) * 7),
                "month" | "months" => Months(n),
                "year" | "years" => Months(n.checked_mul(12)?),
                _ => return None,
            }
        }
        _ => return None,
    })
}

pub(super) fn supported(rule: &str) -> bool {
    cadence(rule).is_some()
}

pub(super) fn offset_time(value: &str) -> Option<DateTime<chrono::FixedOffset>> {
    DateTime::parse_from_rfc3339(value)
        .or_else(|_| DateTime::parse_from_str(value, "%Y-%m-%dT%H:%M%:z"))
        .ok()
}

// Calendar series follow local wall time, including timestamps imported with a UTC offset.
pub(super) fn wall(value: &str) -> Option<NaiveDateTime> {
    if value.len() == 10 {
        return NaiveDate::parse_from_str(value, "%Y-%m-%d")
            .ok()?
            .and_hms_opt(0, 0, 0);
    }
    let value = value.replace(' ', "T");
    offset_time(&value)
        .map(|d| d.with_timezone(&Local).naive_local())
        .or_else(|| NaiveDateTime::parse_from_str(&value, "%Y-%m-%dT%H:%M:%S%.f").ok())
        .or_else(|| NaiveDateTime::parse_from_str(&value, "%Y-%m-%dT%H:%M").ok())
}

const OFFSET_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%.f%:z";

// Explicit offsets identify instants; offset-free inputs are wall times in the selected zone.
fn instant(value: &str) -> Option<Timestamp> {
    let date = offset_time(value)?;
    Timestamp::new(date.timestamp(), date.timestamp_subsec_nanos() as i32).ok()
}

pub(super) fn series_wall(value: &str, zone: Option<&TimeZone>) -> Option<NaiveDateTime> {
    if let (Some(zone), Some(at)) = (zone, instant(value)) {
        return zone.to_datetime(at).to_string().parse().ok();
    }
    wall(value)
}

pub(super) fn pin_input(value: &str, zone: &TimeZone) -> Result<String> {
    if value.len() == 10 {
        return Ok(value.parse::<NaiveDate>()?.to_string());
    }
    let zoned = if let Some(at) = instant(value) {
        at.to_zoned(zone.clone())
    } else {
        let civil = value.parse::<jiff::civil::DateTime>()?;
        zone.to_ambiguous_zoned(civil).unambiguous()
            .context("This time is skipped or occurs twice in the series zone; choose another time or include a UTC offset")?
    };
    Ok(zoned.strftime(OFFSET_FORMAT).to_string())
}

// Automatic slots shift across a gap and use the earlier instant in a fold.
pub(super) fn series_date(
    wall: NaiveDateTime,
    original: &str,
    zone: Option<&TimeZone>,
) -> Option<String> {
    let local = format_wall(wall, original);
    let Some(zone) = zone.filter(|_| original.len() != 10) else {
        return Some(local);
    };
    Some(
        zone.to_zoned(local.parse().ok()?)
            .ok()?
            .strftime(OFFSET_FORMAT)
            .to_string(),
    )
}

fn next_month(base: NaiveDate, minimum: NaiveDate, step: u32) -> Option<NaiveDate> {
    let difference =
        (minimum.year() - base.year()) * 12 + minimum.month() as i32 - base.month() as i32;
    let mut jumps = ((difference as u32) / step).max(1);
    let first = base.with_day(1)?;
    loop {
        let start = first.checked_add_months(Months::new(jumps.checked_mul(step)?))?;
        // A missing April 31 or February 29 skips the slot without shifting the anchor.
        if let Some(candidate) = start.with_day(base.day()).filter(|d| *d >= minimum) {
            return Some(candidate);
        }
        jumps = jumps.checked_add(1)?;
    }
}

pub(super) fn after(rule: &str, from: &str, clock: NaiveDateTime) -> Option<String> {
    let base = wall(from)?;
    let cutoff = clock.max(base);
    let minimum = if base.time() > cutoff.time() {
        cutoff.date()
    } else {
        cutoff.date().succ_opt()?
    };
    let date = match cadence(rule)? {
        Cadence::Days(n) => {
            let gap = (minimum - base.date()).num_days() as u64;
            base.date()
                .checked_add_days(Days::new(gap.div_ceil(n).max(1).checked_mul(n)?))?
        }
        Cadence::Months(n) => next_month(base.date(), minimum, n)?,
        Cadence::Weekdays => minimum.checked_add_days(Days::new(match minimum.weekday() {
            Weekday::Sat => 2,
            Weekday::Sun => 1,
            _ => 0,
        }))?,
        Cadence::Weekday(wanted) => {
            let gap = (wanted + 7 - minimum.weekday().num_days_from_monday()) % 7;
            minimum.checked_add_days(Days::new(gap.into()))?
        }
    };
    Some(format_wall(date.and_time(base.time()), from))
}

pub(super) fn format_wall(wall: NaiveDateTime, original: &str) -> String {
    if original.len() == 10 {
        return wall.date().to_string();
    }
    let fmt = if original.get(16..17) == Some(":") {
        "%Y-%m-%dT%H:%M:%S%.f"
    } else {
        "%Y-%m-%dT%H:%M"
    };
    wall.format(fmt).to_string()
}

#[cfg(test)]
pub(super) fn next(rule: &str, from: &str) -> Option<String> {
    after(rule, from, wall(from)?)
}
