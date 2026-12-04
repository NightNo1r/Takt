//! Task reminder slots are absolute instants. A persisted rule generation bounds their lifetime.
mod occurrences;
mod coverage;
pub(super) use coverage::report;

use super::{dates, setting};
use crate::domain::{IntervalWindow, ReminderSpec};
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Datelike, Days, Local, NaiveTime, Timelike};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const QUEUE_LIMIT: usize = 32;
const HORIZON: i64 = 7 * 24 * 60 * 60;

struct Rule {
    id: String,
    task: String,
    title: String,
    started: i64,
    stopped: Option<i64>,
    fixed: BTreeMap<i64, &'static str>,
    calendar_from: i64,
    window_from: i64,
    calendar: Vec<ReminderSpec>,
    intervals: Vec<(i64, i64)>,
    observed: BTreeSet<i64>,
}

// A window restarts from its opening time on each selected local date.
fn add_window_slots(
    slots: &mut BTreeSet<i64>,
    day: chrono::NaiveDate,
    window: &IntervalWindow,
    minutes: u32,
    from: i64,
    end: i64,
) {
    if from > end
        || !window
            .weekdays
            .contains(&(day.weekday().number_from_monday() as u8))
    {
        return;
    }
    let minute = |clock: &str| {
        NaiveTime::parse_from_str(clock, "%H:%M").map(|t| t.num_seconds_from_midnight() / 60)
    };
    let (Ok(start), Ok(stop)) = (minute(&window.start), minute(&window.end)) else {
        return;
    };
    for m in (start..=stop).step_by(minutes as usize) {
        let wall = day.and_hms_opt(m / 60, m % 60, 0).unwrap();
        // Nonexistent clocks are skipped. A repeated clock contributes its first instant only.
        if let Some(at) = dates::wall(wall).filter(|at| at.naive_local() == wall) {
            if (from..=end).contains(&at.timestamp()) {
                slots.insert(at.timestamp());
            }
        }
    }
}

impl Rule {
    fn load(db: &Connection, row: &rusqlite::Row<'_>) -> Result<Self> {
        let mut rule = Self::from_row(row)?;
        let mut query =
            db.prepare_cached("SELECT at,snooze_until FROM reminder_receipts WHERE rule_id=?")?;
        let mut receipts = query.query([&rule.id])?;
        while let Some(receipt) = receipts.next()? {
            rule.observed.insert(receipt.get(0)?);
            if let Some(at) = receipt.get::<_, Option<i64>>(1)? {
                rule.fixed.insert(at, "Snoozed reminder");
            }
        }
        Ok(rule)
    }

    fn from_row(row: &rusqlite::Row<'_>) -> Result<Self> {
        let id: String = row.get("id")?;
        let started: i64 = row.get("started")?;
        let due = row
            .get::<_, Option<String>>("due_date")?
            .and_then(|s| dates::due(&s));
        let plan: Option<String> = row.get("planned_date")?;
        let planned_at = plan.as_deref().and_then(dates::due).map(|d| d.timestamp());
        // A date-only plan lets a morning calendar alarm precede the default 09:00 interval.
        let calendar_from = match plan.as_deref() {
            Some(day) if day.len() == 10 => {
                dates::due(&format!("{day}T00:00")).map(|d| d.timestamp())
            }
            _ => planned_at,
        }
        .unwrap_or(started);
        let times: Value = serde_json::from_str(row.get_ref("times")?.as_str()?)?;
        let times = crate::domain::reminder_times(&times)?;
        let mut fixed = BTreeMap::new();
        let mut calendar = vec![];
        let mut minutes = BTreeSet::new();
        if let Some(duration) = row.get::<_, Option<u32>>("minutes")? {
            let window = row
                .get::<_, Option<String>>("interval_window")?
                .map(|w| serde_json::from_str::<IntervalWindow>(&w))
                .transpose()?;
            if window.is_some() {
                calendar.push(ReminderSpec::Interval {
                    minutes: duration,
                    window,
                });
            } else {
                minutes.insert(i64::from(duration));
            }
        }
        if let Some(due) = due {
            let offset = row.get::<_, Option<String>>("offset")?;
            if offset.as_deref() != Some("off") && (offset.is_some() || times.is_empty()) {
                let (seconds, caption) = dates::offset(offset.as_deref().unwrap_or("at_due"));
                fixed.insert(due.timestamp() - seconds, caption);
            }
            for time in times {
                if let Some(at) = dates::due(&format!("{}T{time}", due.date_naive())) {
                    fixed.insert(at.timestamp(), "Task reminder");
                }
            }
        }
        let specs: Vec<ReminderSpec> = serde_json::from_str(row.get_ref("specs")?.as_str()?)?;
        for spec in specs {
            let at = match spec {
                ReminderSpec::Planned {} => {
                    if let Some(at) = planned_at {
                        fixed.insert(at, "Planned start");
                    }
                    None
                }
                ReminderSpec::Before { minutes } => {
                    due.map(|d| d.timestamp() - i64::from(minutes) * 60)
                }
                ReminderSpec::Absolute { at } => dates::due(&at).map(|d| d.timestamp()),
                ReminderSpec::Interval {
                    minutes: n,
                    window: None,
                } => {
                    minutes.insert(i64::from(n));
                    None
                }
                local => {
                    calendar.push(local);
                    None
                }
            };
            if let Some(at) = at {
                fixed.insert(at, "Task reminder");
            }
        }
        let anchors: BTreeMap<i64, i64> = serde_json::from_str(row.get_ref("anchors")?.as_str()?)?;
        let mut intervals: Vec<(i64, i64)> = vec![];
        for duration in minutes {
            let step = duration * 60;
            let anchor = planned_at
                .or_else(|| due.map(|d| d.timestamp()))
                .unwrap_or_else(|| anchors.get(&duration).copied().unwrap_or(started) + step);
            // Drop covered cadences only when both their start and their phase match.
            if !intervals.iter().any(|&(first, faster)| {
                anchor >= first && step % faster == 0 && (anchor - first) % faster == 0
            }) {
                intervals.push((anchor, step));
            }
        }
        // Preserve the phase while clipping every kind of signal to this generation’s pause.
        let paused = row
            .get::<_, Option<String>>("paused_until")?
            .map(|s| DateTime::parse_from_rfc3339(&s).map(|d| d.timestamp()))
            .transpose()?;
        let started = started.max(paused.unwrap_or(started));
        let window_from = planned_at
            .or_else(|| due.map(|d| d.timestamp()))
            .unwrap_or(started);
        let calendar_from = if !calendar.is_empty()
            && calendar
                .iter()
                .all(|s| matches!(s, ReminderSpec::Interval { .. }))
        {
            window_from
        } else {
            calendar_from
        };
        Ok(Self {
            id,
            task: row.get("task_id")?,
            title: row.get("title")?,
            started,
            stopped: row.get("stopped")?,
            fixed,
            calendar_from,
            window_from,
            calendar,
            intervals,
            observed: BTreeSet::new(),
        })
    }

    fn on_interval(&self, at: i64) -> bool {
        self.intervals
            .iter()
            .any(|&(first, step)| at >= first && (at - first) % step == 0)
    }

    // Finite calendars can exhaust a page before it fills. Stop scanning at the last cutoff.
    fn calendar_end(&self, end: i64) -> i64 {
        self.calendar
            .iter()
            .map(|spec| match spec {
                ReminderSpec::Daily { until: Some(until), .. } => until.timestamp().min(end),
                _ => end,
            })
            .max()
            .unwrap_or(end)
    }

    // Resolve each matching wall clock on its own date, including DST gaps and overlaps.
    fn calendar_slots(&self, from: i64, end: i64) -> BTreeSet<i64> {
        let mut result = BTreeSet::new();
        let from = from.max(self.calendar_from);
        if self.calendar.is_empty() || end < from {
            return result;
        }
        let Some(mut day) =
            DateTime::from_timestamp(from, 0).map(|t| t.with_timezone(&Local).date_naive())
        else {
            return result;
        };
        let Some(last) =
            DateTime::from_timestamp(end, 0).map(|t| t.with_timezone(&Local).date_naive())
        else {
            return result;
        };
        while day <= last {
            for spec in &self.calendar {
                let time = match spec {
                    ReminderSpec::Interval {
                        minutes,
                        window: Some(window),
                    } => {
                        add_window_slots(
                            &mut result,
                            day,
                            window,
                            *minutes,
                            from.max(self.window_from),
                            end,
                        );
                        continue;
                    }
                    ReminderSpec::Daily { time, .. } => time,
                    ReminderSpec::Weekly { weekdays, time }
                        if weekdays.contains(&(day.weekday().number_from_monday() as u8)) =>
                    {
                        time
                    }
                    ReminderSpec::Monthly { day: n, time } if day.day() == u32::from(*n) => time,
                    _ => continue,
                };
                if let Some(slot) = dates::due(&format!("{day}T{time}")) {
                    if matches!(spec, ReminderSpec::Daily { until: Some(end), .. } if slot >= *end)
                    {
                        continue;
                    }
                    if (from..=end).contains(&slot.timestamp()) {
                        result.insert(slot.timestamp());
                    }
                }
            }
            let Some(next) = day.succ_opt() else {
                break;
            };
            day = next;
        }
        result
    }

    // Dense minute windows only need the first few local days to fill a native queue or a page.
    fn queued_calendar(&self, from: i64, end: i64, limit: usize) -> BTreeSet<i64> {
        let mut slots = BTreeSet::new();
        let mut from = from.max(self.calendar_from);
        let end = self.calendar_end(end);
        while !self.calendar.is_empty() && from <= end && slots.len() < limit {
            let stop = end.min(from + 86_400 - 1);
            slots.extend(
                self.calendar_slots(from, stop)
                    .into_iter()
                    .filter(|at| !self.observed.contains(at))
                    .take(limit - slots.len()),
            );
            from = stop + 1;
        }
        slots
    }

    fn next_slot(&self, now: i64) -> Option<i64> {
        let from = (now + 1).max(self.started);
        let fixed = self
            .fixed
            .range(from..)
            .map(|(&at, _)| at)
            .find(|at| !self.observed.contains(at));
        let repeat = self
            .first_repeats(from)
            .filter_map(|(first, step)| {
                (first..)
                    .step_by(step as usize)
                    .find(|at| !self.observed.contains(at))
            })
            .min();
        // A 31st may skip a whole intervening month.
        let calendar_from = from.max(self.calendar_from);
        let calendar = self
            .queued_calendar(calendar_from, calendar_from + 63 * 86_400, 1)
            .first()
            .copied();
        [fixed, repeat, calendar].into_iter().flatten().min()
    }

    fn has_slot(&self, at: i64) -> bool {
        at >= self.started
            && (self.fixed.contains_key(&at)
                || self.on_interval(at)
                || self.calendar_slots(at, at).contains(&at))
    }

    // Jump straight to the first nominal slot after time spent asleep or quit.
    fn first_repeats(&self, from: i64) -> impl Iterator<Item = (i64, i64)> + '_ {
        self.intervals.iter().map(move |&(anchor, step)| {
            let delta = (from - anchor).max(0);
            (
                anchor + (delta / step + i64::from(delta % step != 0)) * step,
                step,
            )
        })
    }

    fn upcoming(&self, now: i64) -> Vec<Value> {
        // Queue distant starts even if Takt quits before the usual seven-day window opens.
        let from = (now + 1).max(self.started);
        let end = now.max(self.calendar_from).max(self.started) + HORIZON;
        if from > end {
            return vec![];
        }
        let mut slots: BTreeMap<_, _> = self
            .fixed
            .range(from..=end)
            .map(|(&at, &title)| (at, (title, None)))
            .collect();
        // A native repeat can cover many work-window slots with one request. Keep later independent alarms.
        let calendar = if self.intervals.is_empty() {
            self.queued_calendar(from, end, QUEUE_LIMIT)
        } else {
            self.calendar_slots(from, end)
        };
        for at in calendar {
            slots.entry(at).or_insert(("Task reminder", None));
        }
        for (first, step) in self.first_repeats(from) {
            // Fixed UTC components keep the original phase even if the app stays quit for weeks.
            let period = [60, 3600, 86400, HORIZON].into_iter().find(|p| {
                self.intervals.len() == 1
                    && first <= now + step
                    && p % step == 0
                    && p / step <= QUEUE_LIMIT as i64
                    && self.observed.range(from..).next().is_none()
            });
            let slots_needed = period.map_or(QUEUE_LIMIT, |p| (p / step) as usize);
            for at in (first..=end).step_by(step as usize).take(slots_needed) {
                slots.entry(at).or_insert(("Task reminder", None)).1 = period;
            }
            // A snooze on any later native repeat shares that banner.
            if let Some(period) = period {
                slots.retain(|at, (_, native)| {
                    native.is_some() || !self.on_interval(*at) || *at < first + period
                });
            }
        }
        slots
            .into_iter()
            .filter(|(at, _)| !self.observed.contains(at))
            .take(QUEUE_LIMIT)
            .map(|(at, (caption, period))| {
                let key = match period {
                    Some(period) => format!("repeat.{}.{}", self.id, at.rem_euclid(period)),
                    None => format!("slot.{}.{at}", self.id),
                };
                let title = if period.is_some() {
                    "Task reminder"
                } else {
                    caption
                };
                json!({"key":key, "id":self.task, "generation":self.id, "at":at,
                    "period":period, "title":title, "body":self.title})
            })
            .collect()
    }

    fn unconfirmed(&self, now: i64) -> (i64, Option<i64>) {
        let end = self.stopped.unwrap_or(now).min(now);
        if end < self.started {
            return (0, None);
        }
        let mut repeats = 0;
        let mut latest_repeat = None;
        for (index, (first, step)) in self.first_repeats(self.started).enumerate() {
            if first > end {
                continue;
            }
            let count = 1 + (end - first) / step;
            if index == 0 {
                repeats += count;
            } else {
                // Count each collision once, including intervals with a shared nontrivial factor.
                repeats += (first..=end)
                    .step_by(step as usize)
                    .filter(|at| {
                        !self.intervals[..index].iter().any(|&(anchor, earlier)| {
                            *at >= anchor && (*at - anchor) % earlier == 0
                        })
                    })
                    .count() as i64;
            }
            let latest = (0..count)
                .rev()
                .map(|n| first + n * step)
                .find(|at| !self.observed.contains(at));
            latest_repeat = latest_repeat.max(latest);
        }
        let mut other = 0;
        let mut latest_other = None;
        let mut count_other = |at| {
            if !self.on_interval(at) && !self.observed.contains(&at) {
                other += 1;
                latest_other = latest_other.max(Some(at));
            }
        };
        for (&at, _) in self.fixed.range(self.started..=end) {
            count_other(at);
        }
        // Count dense windows in bounded batches even after years offline.
        let mut from = self.started.max(self.calendar_from);
        let calendar_end = self.calendar_end(end);
        while !self.calendar.is_empty() && from <= calendar_end {
            let stop = calendar_end.min(from + HORIZON - 1);
            for at in self.calendar_slots(from, stop) {
                if !self.fixed.contains_key(&at) {
                    count_other(at);
                }
            }
            from = stop + 1;
        }
        let confirmed = self
            .observed
            .range(self.started..=end)
            .filter(|at| self.on_interval(**at))
            .count();
        (
            repeats - confirmed as i64 + other,
            latest_repeat.max(latest_other),
        )
    }
}

const RULES: &str = "SELECT r.*,t.title FROM reminder_rules r JOIN tasks t ON t.id=r.task_id";

// EventKit has no alarm cadence on a single unfinished reminder. Export its upcoming instants.
pub(super) fn cloud_repeats(db: &Connection, task: &str, now: i64) -> Result<BTreeSet<i64>> {
    let mut query = db.prepare_cached("SELECT t.id AS task_id, coalesce(r.id,t.id) AS id, t.title,
        coalesce(r.started,unixepoch(t.created_at),?2) AS started, NULL AS stopped, t.due_date, t.planned_date,
        'off' AS offset, '[]' AS times, t.reminder_interval_minutes AS minutes, t.reminder_rules AS specs,coalesce(r.anchors,'{}') AS anchors,
        t.reminder_paused_until AS paused_until, t.reminder_interval_window AS interval_window
        FROM tasks t LEFT JOIN reminder_rules r ON r.task_id=t.id AND r.stopped IS NULL
        WHERE t.id=?1 AND (t.reminder_interval_minutes IS NOT NULL OR EXISTS(
        SELECT 1 FROM json_each(t.reminder_rules) WHERE value->>'kind' IN ('daily','weekly','monthly','interval','planned')))")?;
    let mut rows = query.query(params![task, now])?;
    let Some(row) = rows.next()? else {
        return Ok(BTreeSet::new());
    };
    let rule = Rule::load(db, row)?;
    let from = (now + 1).max(rule.started);
    let end = now.max(rule.calendar_from).max(rule.started) + HORIZON;
    let mut slots = rule.queued_calendar(from, end, QUEUE_LIMIT);
    for (first, step) in rule.first_repeats(from) {
        slots.extend(
            (first..=end)
                .step_by(step as usize)
                .filter(|at| !rule.observed.contains(at))
                .take(QUEUE_LIMIT),
        );
    }
    slots.extend(
        rule.fixed
            .range(from..)
            .take_while(|(at, _)| **at <= end)
            .filter(|(_, caption)| matches!(**caption, "Snoozed reminder" | "Planned start"))
            .map(|(&at, _)| at),
    );
    Ok(slots
        .into_iter()
        .filter(|at| !rule.observed.contains(at))
        .take(QUEUE_LIMIT)
        .collect())
}

pub(super) fn plan(db: &Connection, now: i64) -> Result<Value> {
    let language = setting(db, crate::UI_LANGUAGE, "en")?;
    let enabled = setting(db, "notifications.enabled", "true")? != "false";
    let mut rows = vec![];
    let mut generations = vec![];
    let mut next = BTreeMap::new();
    if enabled {
        let schedule = crate::domain::board_schedule::read(db)?;
        let today = DateTime::from_timestamp(now, 0)
            .context("Invalid reminder date")?
            .with_timezone(&Local)
            .date_naive();
        // Keep one native daily trigger per time for old profiles. Partial weeks need one per day.
        let weekdays = if schedule.weekdays.len() == 7 {
            vec![None]
        } else {
            schedule.weekdays.into_iter().map(Some).collect()
        };
        for weekday in weekdays {
            for time in &schedule.times {
                let next_day = (0..=7)
                    .filter_map(|n| today.checked_add_days(Days::new(n)))
                    .filter(|day| {
                        weekday.is_none_or(|d| d == day.weekday().number_from_monday() as u8)
                    })
                    .filter_map(|day| dates::due(&format!("{day}T{time}")))
                    .find(|at| at.timestamp() > now);
                if let Some(at) = next_day {
                    let key = weekday
                        .map_or_else(|| format!("daily.{time}"), |d| format!("weekly.{d}.{time}"));
                    rows.push(
                        json!({"key":key, "daily":time, "weekday":weekday, "at":at.timestamp(),
                        "title":"Takt","body":"Review your task list."}),
                    );
                }
            }
        }
        let mut query = db.prepare(&format!("{RULES} WHERE r.stopped IS NULL"))?;
        let mut rules = query.query([])?;
        while let Some(row) = rules.next()? {
            let rule = Rule::load(db, row)?;
            rows.extend(rule.upcoming(now));
            if let Some(at) = rule.next_slot(now) {
                next.insert(rule.task.clone(), json!({"at":at,"generation":rule.id}));
            }
            generations.push(rule.id);
        }
        rows.sort_by(|a, b| {
            a["at"]
                .as_i64()
                .cmp(&b["at"].as_i64())
                .then_with(|| a["key"].as_str().cmp(&b["key"].as_str()))
        });
        rows.truncate(QUEUE_LIMIT);
        if language == "ru" {
            // Only Takt captions are translated. Task titles are written by the user.
            for row in &mut rows {
                if row["daily"].is_string() {
                    row["body"] = json!("Проверьте список задач.");
                    continue;
                }
                let caption = match row["title"].as_str() {
                    Some("Planned start") => "Время начать задачу",
                    Some("Snoozed reminder") => "Отложенное напоминание",
                    Some("Task due in 15 minutes") => "До срока 15 минут",
                    Some("Task due in 1 hour") => "До срока 1 час",
                    Some("Task due in 1 day") => "До срока 1 день",
                    Some("Task due now") => "Срок задачи наступил",
                    _ => "Напоминание о задаче",
                };
                row["title"] = json!(caption);
            }
        }
    }
    Ok(
        json!({"language":language,"rows":rows, "next":next, "generations":generations, "sound":setting(db,"notifications.sound","true")? != "false"}),
    )
}

pub(super) fn history(db: &Connection, now: i64) -> Result<Value> {
    // Count elapsed intervals arithmetically, including those outside the native queue at quit.
    let mut query = db.prepare(&format!("{RULES} WHERE t.deleted_at IS NULL"))?;
    let mut rules = query.query([])?;
    let mut tasks = BTreeMap::<String, (String, i64, Option<(String, i64)>)>::new();
    while let Some(row) = rules.next()? {
        let rule = Rule::load(db, row)?;
        let (count, latest) = rule.unconfirmed(now);
        if count > 0 {
            let item = tasks.entry(rule.task).or_insert((rule.title, 0, None));
            item.1 += count;
            if rule.stopped.is_none() {
                item.2 = latest.map(|at| (rule.id, at));
            }
        }
    }
    let mut result: Vec<_> = tasks
        .into_iter()
        .map(|(id, (title, count, latest))| {
            json!({"taskId":id,"title":title,"count":count,
            "generation":latest.as_ref().map(|(id,_)| id), "at":latest.map(|(_,at)|at)})
        })
        .collect();
    result.sort_by(|a, b| {
        b["count"]
            .as_i64()
            .cmp(&a["count"].as_i64())
            .then_with(|| a["title"].as_str().cmp(&b["title"].as_str()))
    });
    Ok(json!(result))
}

pub(super) fn occurrences(db: &Connection, options: &Value, now: i64) -> Result<Value> {
    occurrences::page(db, options, now)
}

pub(super) fn last_observed(db: &Connection) -> Result<Value> {
    let mut query = db.prepare(
        "SELECT r.task_id,max(receipt.at) FROM reminder_rules r
        JOIN reminder_receipts receipt ON receipt.rule_id=r.id
        WHERE r.stopped IS NULL AND receipt.observed=1 GROUP BY r.task_id",
    )?;
    let times = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    Ok(json!(times))
}

pub(super) fn observe(db: &Connection, rows: &Value) -> Result<()> {
    for row in rows
        .as_array()
        .context("Expected delivered task notifications")?
    {
        // Keep positive observations even after the banner disappears from Notification Center.
        db.execute(
            "INSERT INTO reminder_receipts(rule_id,at,observed)
            SELECT id,?,1 FROM reminder_rules WHERE id=? AND task_id=?
            ON CONFLICT(rule_id,at) DO UPDATE SET observed=1 WHERE reminder_receipts.observed=0",
            params![
                row["at"].as_i64(),
                row["generation"].as_str(),
                row["id"].as_str()
            ],
        )?;
    }
    Ok(())
}

pub(super) fn act(db: &mut Connection, data: &Value, now: i64) -> Result<bool> {
    // A native user response proves delivery even when a guarded completion fails.
    observe(db, &json!([data]))?;
    apply_action(db, data, now, Origin::Banner)
}

enum Origin {
    Banner,
    Command,
}

pub(super) fn snooze(db: &mut Connection, data: &Value, now: i64) -> Result<bool> {
    anyhow::ensure!(
        matches!(data["action"].as_str(), Some("30m" | "2h" | "tomorrow")),
        "Choose a snooze duration"
    );
    apply_action(db, data, now, Origin::Command)
}

fn apply_action(db: &mut Connection, data: &Value, now: i64, origin: Origin) -> Result<bool> {
    let action = data["action"]
        .as_str()
        .context("Missing notification action")?;
    // Native banners and older CLI clients supply the task, rule and instant separately.
    let (generation, at, task) = match data.get("signal") {
        Some(value) => {
            let (generation, at) =
                occurrences::parse_signal(value.as_str().context("Expected signal ID")?)?;
            (generation, at, None)
        }
        None => (
            data["generation"]
                .as_str()
                .context("Missing notification rule")?,
            data["at"].as_i64().context("Missing notification time")?,
            Some(data["id"].as_str().context("Missing notification task")?),
        ),
    };
    anyhow::ensure!(
        DateTime::from_timestamp(at, 0).is_some(),
        "Invalid notification time"
    );
    let mut applied = false;
    super::local_edit(db, |db| {
        let rule = {
            let mut query = db.prepare(&format!(
                "{RULES} WHERE r.id=?1 AND (?2 IS NULL OR r.task_id=?2) AND r.stopped IS NULL"
            ))?;
            let mut rules = query.query(params![generation, task])?;
            let Some(row) = rules.next()? else {
                return Ok(());
            };
            Rule::from_row(row)?
        };
        // A snooze creates one additional valid instant; identify it through its indexed target.
        let deferred: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM reminder_receipts WHERE rule_id=? AND snooze_until=?)",
            params![rule.id, at],
            |r| r.get(0),
        )?;
        if (!deferred && !rule.has_slot(at)) || (at > now && matches!(origin, Origin::Banner)) {
            return Ok(());
        }
        let now = now.max(at);
        let until = match action {
            "done" => None,
            "30m" => Some(now + 30 * 60),
            "2h" => Some(now + 2 * 60 * 60),
            "tomorrow" => {
                let tomorrow = DateTime::from_timestamp(now, 0)
                    .context("Invalid reminder date")?
                    .with_timezone(&Local)
                    .date_naive()
                    .checked_add_days(Days::new(1))
                    .context("Invalid tomorrow")?;
                Some(
                    dates::due(&tomorrow.to_string())
                        .context("Invalid local reminder time")?
                        .timestamp(),
                )
            }
            _ => return Err(anyhow!("Unknown notification action")),
        };
        let changed = db.execute("INSERT INTO reminder_receipts(rule_id,at,action,snooze_until,observed) VALUES(?,?,?,?,0)
        ON CONFLICT(rule_id,at) DO UPDATE SET action=excluded.action,snooze_until=excluded.snooze_until
        WHERE reminder_receipts.action IS NULL", params![rule.id,at,action,until])?;
        if changed == 0 {
            return Ok(());
        }
        if action == "done" {
            // Use the ordinary completion/undo/recurrence path and its active-subtask guard.
            crate::domain::dispatch(db, "task:complete", &[json!(rule.task)])
                .map_err(anyhow::Error::msg)?;
        }
        applied = true;
        Ok(())
    })?;
    Ok(applied)
}
