use super::{dates, lock_db, setting, write_setting};
use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, Duration, Local, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

const ENABLED: &str = "calendar.sync_enabled";
const SELECTED: &str = "calendar.sync_id";
const SOURCE: &str = "calendar.source_id";
const SOURCE_TITLE: &str = "calendar.source_title";
const LAST_SYNC: &str = "calendar.last_sync";
const LAST_ERROR: &str = "calendar.last_error";
const SKIPPED: &str = "calendar.skipped_series";
const EVENT_MINUTES: i64 = 30;
// Bound new occurrence imports. Existing links remain synchronized outside this window.
const OCCURRENCE_DAYS: i64 = 30;
const SCAN_DAYS: i64 = 365;
const TASK_URL: &str = "takt://task/";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Schedule {
    title: String,
    due_date: String,
    start: String,
    end: String,
    all_day: bool,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    id: String,
    external_id: Option<String>,
    task_url: Option<String>,
    recurring: bool,
    #[serde(default)]
    occurrence: bool,
    series_external_id: Option<String>,
    legacy_external_id: Option<String>,
    modified: String,
    #[serde(flatten)]
    schedule: Schedule,
}

impl Event {
    fn discoverable(&self, now: DateTime<Utc>) -> bool {
        if !self.recurring {
            return true;
        }
        let today = now.with_timezone(&Local).date_naive();
        DateTime::parse_from_rfc3339(&self.schedule.start).is_ok_and(|at| {
            let days = (at.with_timezone(&Local).date_naive() - today).num_days();
            (0..OCCURRENCE_DAYS).contains(&days)
        })
    }

    fn task_id(&self) -> Option<String> {
        let marker = self
            .task_url
            .as_deref()
            .and_then(|u| u.strip_prefix(TASK_URL));
        super::cloud_task_id("event", marker, self.external_id.as_deref())
    }
}

struct Link {
    event: Option<String>,
    external: Option<String>,
    base: Schedule,
}

// Equate offset representations of the same instant, but keep date-only deadlines distinct.
fn same_due(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if a.len() == 10 || b.len() == 10 {
        return false;
    }
    dates::due(a)
        .zip(dates::due(b))
        .is_some_and(|(x, y)| x == y)
}

fn schedule(title: String, due: String, former: Option<&Schedule>) -> Result<Schedule> {
    let all_day = due.len() == 10;
    if let Some(old) = former.filter(|s| same_due(&s.due_date, &due)) {
        return Ok(Schedule {
            title,
            due_date: due,
            ..old.clone()
        });
    }
    let previous = former
        .filter(|s| s.all_day == all_day)
        .map(|s| -> Result<_> {
            Ok((
                DateTime::parse_from_rfc3339(&s.start)?,
                DateTime::parse_from_rfc3339(&s.end)?,
            ))
        })
        .transpose()?;
    // Move the existing event by wall-date or by elapsed time, preserving its duration and personal fields.
    let (start, end) = if all_day {
        let day: jiff::civil::Date = due.parse()?;
        let zone = jiff::tz::TimeZone::system();
        let days = previous
            .map(|(s, e)| {
                e.with_timezone(&Local)
                    .date_naive()
                    .signed_duration_since(s.with_timezone(&Local).date_naive())
                    .num_days()
                    .max(1)
            })
            .unwrap_or(1);
        let end = day.checked_add(jiff::Span::new().try_days(days)?)?;
        (
            day.to_zoned(zone.clone())?.timestamp().to_string(),
            end.to_zoned(zone)?.timestamp().to_string(),
        )
    } else {
        let start = dates::due(&due)
            .context("Invalid Calendar task deadline")?
            .to_utc();
        let duration = previous
            .map(|(s, e)| e - s)
            .unwrap_or(Duration::minutes(EVENT_MINUTES));
        let end = start
            .checked_add_signed(duration)
            .context("Invalid event end")?;
        (start.to_rfc3339(), end.to_rfc3339())
    };
    Ok(Schedule {
        title,
        due_date: due,
        start,
        end,
        all_day,
    })
}

fn remember(db: &Connection, id: &str, event: Option<&Event>, base: &Schedule) -> Result<()> {
    db.execute("INSERT INTO calendar_links(task_id,event_id,external_id,baseline) VALUES (?,?,?,?)
        ON CONFLICT(task_id) DO UPDATE SET event_id=excluded.event_id,external_id=excluded.external_id,baseline=excluded.baseline",
        params![id,event.map(|e|&e.id),event.and_then(|e|e.external_id.as_deref()),serde_json::to_string(base)?])?;
    Ok(())
}

fn forget(db: &Connection, id: &str) -> Result<()> {
    db.execute("DELETE FROM calendar_links WHERE task_id=?", [id])?;
    Ok(())
}

fn read_link(db: &Connection, id: &str) -> Result<Option<Link>> {
    let row: Option<(Option<String>, Option<String>, String)> = db
        .query_row(
            "SELECT event_id,external_id,baseline FROM calendar_links WHERE task_id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    row.map(|(event, external, data)| {
        Ok(Link {
            event,
            external,
            base: serde_json::from_str(&data)?,
        })
    })
    .transpose()
}

pub(super) fn task_link(db: &Connection, id: &str) -> Result<Value> {
    let local = get_task(db, id)?;
    let link = read_link(db, id)?;
    let desired = local.and_then(|(title, due)| Some((title, due?)));
    let pending = match (&desired, &link) {
        (Some((title, due)), Some(link)) => {
            link.event.is_none() || title != &link.base.title || !same_due(due, &link.base.due_date)
        }
        _ => desired.is_some() || link.is_some(),
    };
    Ok(
        json!({"eligible":desired.is_some(), "localChangePending":pending, "unconfirmed":link.as_ref().is_some_and(|l| l.event.is_none()),
        "remoteId":link.and_then(|l| l.event)}),
    )
}

fn get_task(db: &Connection, id: &str) -> Result<Option<(String, Option<String>)>> {
    Ok(db.query_row("SELECT title,due_date FROM tasks WHERE id=? AND deleted_at IS NULL AND coalesce(status,'inbox') NOT IN ('done','cancelled')",[id],
        |r|Ok((r.get(0)?,r.get(1)?))).optional()?)
}

fn edit(db: &mut Connection, data: Value) -> Result<()> {
    crate::domain::dispatch_apple(db, "task:update", data)?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Automatic,
    RetryPending,
}

struct Cycle<'a, F> {
    mode: Mode,
    calendar: &'a str,
    native: &'a F,
    rows: BTreeMap<String, Event>,
    owners: HashMap<String, String>,
    occurrence_ids: HashMap<String, String>,
    consumed: HashSet<String>,
    series: HashSet<String>,
}

enum Located {
    Found(Box<Event>),
    Missing,
    Moved,
    SeriesChanged,
}

impl<F: Fn(&str, Value) -> Result<Value>> Cycle<'_, F> {
    fn lookup(&self, id: &str, link: Option<&Link>) -> Result<Located> {
        let marker = self.owners.get(id);
        if let Some(e) = link
            .and_then(|l| l.event.as_ref())
            .and_then(|key| self.rows.get(key))
            .or_else(|| {
                let key = self.occurrence_ids.get(link?.external.as_ref()?)?;
                self.rows.get(key)
            })
        {
            ensure!(
                marker.is_none_or(|key| key == &e.id),
                "Multiple Calendar events claim the same task"
            );
            return Ok(Located::Found(Box::new(e.clone())));
        }
        if let Some(event) = marker.and_then(|key| self.rows.get(key)) {
            return Ok(Located::Found(Box::new(event.clone())));
        }
        let Some(link) = link else {
            return Ok(Located::Missing);
        };
        let found = (self.native)(
            "calendar-find",
            json!({"calendarId":self.calendar,"eventId":link.event,
            "externalId":link.external,"taskUrl":format!("{TASK_URL}{id}"),"start":link.base.start,"end":link.base.end}),
        )?;
        match found["state"].as_str() {
            Some("found") => Ok(Located::Found(serde_json::from_value(
                found["event"].clone(),
            )?)),
            Some("series-changed") => Ok(Located::SeriesChanged),
            Some("missing") => Ok(Located::Missing),
            Some("moved") => Ok(Located::Moved),
            _ => bail!("Cannot uniquely identify a previously linked Calendar event"),
        }
    }

    fn check_owner(&self, id: &str, link: Option<&Link>, event: &Event) -> Result<()> {
        // Device IDs can be reused after an account reset. Prefer the stable task URL and external ID.
        let marker = event
            .task_url
            .as_deref()
            .and_then(|u| u.strip_prefix(TASK_URL));
        ensure!(
            marker.is_none_or(|m| m == id),
            "A different task now owns this Calendar event"
        );
        if let Some((before, after)) = link
            .and_then(|l| l.external.as_deref())
            .zip(event.external_id.as_deref())
        {
            ensure!(
                before == after
                    || (event.occurrence && event.legacy_external_id.as_deref() == Some(before))
                    || marker == Some(id)
                    || (event.occurrence && event.series_external_id.as_deref() == Some(before)),
                "Calendar event identifier was reused"
            );
        }
        Ok(())
    }

    fn write(&self, id: &str, plan: &Schedule, old: Option<&Event>) -> Result<Option<Event>> {
        let response = (self.native)(
            "calendar-write",
            json!({"calendarId":self.calendar,"taskId":id,"taskUrl":format!("{TASK_URL}{id}"),
            "title":plan.title,"allDay":plan.all_day,"start":plan.start,"end":plan.end,
            "eventId":old.map(|e|&e.id),"modified":old.map(|e|&e.modified),"previousStart":old.map(|e|&e.schedule.start),"externalId":old.and_then(|e|e.external_id.as_deref())}),
        )?;
        if response["unconfirmed"] == true {
            return Ok(None);
        }
        Ok(Some(serde_json::from_value(response)?))
    }

    fn task(
        &mut self,
        db: &mut Connection,
        id: &str,
        link: Option<Link>,
        remote: Option<Event>,
        changed: &mut bool,
    ) -> Result<()> {
        let local = get_task(db, id)?;
        if let Some(event) = &remote {
            if event.recurring && !event.occurrence {
                self.series.insert(
                    event
                        .external_id
                        .clone()
                        .unwrap_or_else(|| event.id.clone()),
                );
                return Ok(());
            }
        }
        let Some(remote) = remote else {
            if let Some(link) = link {
                // Missing containers/permissions are native errors. Only a scoped lookup can unlink an event.
                let Some((_, Some(due))) = &local else {
                    return forget(db, id);
                };
                if link.event.is_some() && same_due(due, &link.base.due_date) {
                    super::local_edit(db, |db| {
                        edit(db, json!({"id":id,"dueDate":null}))?;
                        forget(db, id)
                    })?;
                    *changed = true;
                    return Ok(());
                }
                // Retry a missing pending creation only after the user checks Calendar and selects Sync now.
                ensure!(
                    link.event.is_some() || self.mode == Mode::RetryPending,
                    "An event creation is unconfirmed. Check Calendar, then use Sync now to retry."
                );
            }
            if let Some((title, Some(due))) = local {
                let plan = schedule(title, due, None)?;
                // Journal intent before EventKit commits. A crash retry must recover by marker, never blindly create.
                remember(db, id, None, &plan)?;
                match self.write(id, &plan, None) {
                    Ok(Some(event)) => remember(db, id, Some(&event), &plan)?,
                    Ok(None) => bail!("Calendar creation is unconfirmed"),
                    Err(error) => {
                        forget(db, id)?;
                        return Err(error);
                    }
                }
            }
            return Ok(());
        };
        let Some((title, due)) = local else {
            if link.is_some() {
                (self.native)(
                    "calendar-delete",
                    json!({"calendarId":self.calendar,"eventId":remote.id,"modified":remote.modified,"previousStart":remote.schedule.start,"externalId":remote.external_id}),
                )?;
                forget(db, id)?;
            }
            return Ok(());
        };
        if due.is_none() && link.is_some() {
            (self.native)(
                "calendar-delete",
                json!({"calendarId":self.calendar,"eventId":remote.id,"modified":remote.modified,"previousStart":remote.schedule.start,"externalId":remote.external_id}),
            )?;
            return forget(db, id);
        }
        // Merge independently changed fields against the last committed common state; local wins a same-field conflict.
        let old = link.as_ref().map(|l| &l.base);
        let next_title = if old.is_some_and(|b| b.title != title) {
            &title
        } else {
            &remote.schedule.title
        };
        let next_due = due
            .as_deref()
            .filter(|d| {
                same_due(d, &remote.schedule.due_date)
                    || old.is_some_and(|b| !same_due(d, &b.due_date))
            })
            .unwrap_or(&remote.schedule.due_date);
        let plan = schedule(
            next_title.clone(),
            next_due.to_owned(),
            Some(&remote.schedule),
        )?;
        let event = if plan.title != remote.schedule.title
            || !same_due(&plan.due_date, &remote.schedule.due_date)
        {
            self.write(id, &plan, Some(&remote))?
                .context("Calendar update is unconfirmed")?
        } else {
            remote
        };
        let update = title != plan.title || due.as_deref() != Some(&plan.due_date);
        super::local_edit(db, |db| {
            if update {
                edit(
                    db,
                    json!({"id":id,"title":plan.title,"dueDate":plan.due_date}),
                )?;
            }
            remember(db, id, Some(&event), &plan)
        })?;
        *changed |= update;
        Ok(())
    }
}

pub(super) fn reconcile(
    db: &Mutex<Connection>,
    native: &impl Fn(&str, Value) -> Result<Value>,
    interrupted: &impl Fn() -> bool,
    changed: &mut bool,
    now: DateTime<Utc>,
    mode: Mode,
) -> Result<()> {
    ensure!(enabled(&*lock_db(db)?)?, "Calendar sync is disabled");
    let calendar = connect(db, None, native, ConnectionMode::Resume)?;
    let mut cycle = Cycle {
        mode,
        calendar: &calendar,
        native,
        rows: BTreeMap::new(),
        owners: HashMap::new(),
        occurrence_ids: HashMap::new(),
        consumed: HashSet::new(),
        series: HashSet::new(),
    };
    // EventKit predicates have a bounded horizon. Follow mapped events outside discovery by their locators.
    for year in -1..3 {
        ensure!(!interrupted(), "Calendar sync interrupted");
        let start = now + Duration::days(year * SCAN_DAYS);
        let rows: Vec<Event> = serde_json::from_value(native(
            "calendar-snapshot",
            json!({"calendarId":calendar,
            "start":start.to_rfc3339(),"end":(start+Duration::days(SCAN_DAYS)).to_rfc3339()}),
        )?)?;
        for e in rows {
            if e.recurring && !e.occurrence {
                cycle
                    .series
                    .insert(e.external_id.clone().unwrap_or_else(|| e.id.clone()));
                continue;
            }
            if e.occurrence {
                // Older profiles may identify this slot by its detached external identifier.
                for key in [&e.external_id, &e.legacy_external_id]
                    .into_iter()
                    .flatten()
                {
                    ensure!(
                        cycle
                            .occurrence_ids
                            .insert(key.clone(), e.id.clone())
                            .is_none_or(|old| old == e.id),
                        "Multiple Calendar events claim the same occurrence"
                    );
                }
            }
            if let Some(owner) = e.task_id() {
                ensure!(
                    cycle
                        .owners
                        .insert(owner, e.id.clone())
                        .is_none_or(|old| old == e.id),
                    "Multiple Calendar events claim the same task"
                );
            }
            cycle.rows.insert(e.id.clone(), e);
        }
    }
    let ids = {
        let db = lock_db(db)?;
        let mut q=db.prepare("SELECT id FROM tasks WHERE deleted_at IS NULL AND due_date IS NOT NULL AND coalesce(status,'inbox') NOT IN ('done','cancelled')
            UNION SELECT task_id FROM calendar_links UNION SELECT task_id FROM apple_task_sync_errors WHERE service='calendar'")?;
        let mut ids = q
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        for owner in cycle.owners.keys() {
            if !ids.contains(owner)
                && db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?)",
                    [owner],
                    |r| r.get::<_, bool>(0),
                )?
            {
                ids.insert(owner.clone());
            }
        }
        ids
    };
    // Resolve every relationship first; ambiguous snapshots must never trigger a delete or duplicate import.
    let mut first_error = None;
    let mut resolved = Vec::with_capacity(ids.len());
    for id in ids {
        ensure!(!interrupted(), "Calendar sync interrupted");
        let link = read_link(&*lock_db(db)?, &id)?;
        let located = cycle.lookup(&id, link.as_ref());
        if let Err(e) = &located {
            super::task_sync_error(&*lock_db(db)?, "calendar", &id, Some(&e.to_string()))?;
        }
        let remote = match located? {
            Located::Found(e) => Some(*e),
            Located::Missing => None,
            Located::SeriesChanged => {
                // Keep the original local deadline and avoid importing duplicates of an ambiguous conversion.
                if let Some(series) = link.as_ref().and_then(|l| l.external.as_deref()) {
                    for event in cycle
                        .rows
                        .values()
                        .filter(|e| e.series_external_id.as_deref() == Some(series))
                    {
                        cycle.consumed.insert(event.id.clone());
                    }
                }
                let message = "A Calendar event became a series with a different first date. The original task deadline was retained.";
                super::task_sync_error(&*lock_db(db)?, "calendar", &id, Some(message))?;
                first_error.get_or_insert_with(|| anyhow::anyhow!(message));
                continue;
            }
            Located::Moved => {
                let message =
                    "A linked event moved to a different calendar. Its task deadline was retained.";
                super::task_sync_error(&*lock_db(db)?, "calendar", &id, Some(message))?;
                first_error.get_or_insert_with(|| anyhow::anyhow!(message));
                continue;
            }
        };
        if let Some(ref event) = remote {
            let ownership = cycle.check_owner(&id, link.as_ref(), event).and_then(|()| {
                ensure!(
                    cycle.consumed.insert(event.id.clone()),
                    "Two tasks claim the same Calendar event"
                );
                Ok(())
            });
            if let Err(e) = ownership {
                super::task_sync_error(&*lock_db(db)?, "calendar", &id, Some(&e.to_string()))?;
                return Err(e);
            }
        }
        resolved.push((id, link, remote));
    }
    for (id, link, remote) in resolved {
        ensure!(!interrupted(), "Calendar sync interrupted");
        let mut conn = lock_db(db)?;
        let result = cycle.task(&mut conn, &id, link, remote, changed);
        super::task_sync_error(
            &conn,
            "calendar",
            &id,
            result.as_ref().err().map(ToString::to_string).as_deref(),
        )?;
        if let Err(e) = result {
            first_error.get_or_insert(e);
        }
    }
    for event in cycle
        .rows
        .values()
        .filter(|e| !cycle.consumed.contains(&e.id) && e.discoverable(now))
    {
        ensure!(!interrupted(), "Calendar sync interrupted");
        let mut db = lock_db(db)?;
        let tx = db.savepoint()?;
        let created = crate::domain::import_apple_task(
            &tx,
            &json!({"title":event.schedule.title,"dueDate":event.schedule.due_date,"status":"inbox"}),
            event.task_id().as_deref(),
        )?;
        remember(
            &tx,
            crate::field(&created, "id")?,
            Some(event),
            &event.schedule,
        )?;
        tx.commit()?;
        *changed = true;
    }
    write_setting(&*lock_db(db)?, SKIPPED, &cycle.series.len().to_string())?;
    if let Some(error) = first_error {
        return Err(error);
    }
    write_setting(&*lock_db(db)?, LAST_SYNC, &crate::now())?;
    Ok(())
}

pub(super) fn enabled(db: &Connection) -> Result<bool> {
    Ok(setting(db, ENABLED, "false")? == "true")
}

enum ConnectionMode {
    Attach,
    Resume,
}

fn connect(
    db: &Mutex<Connection>,
    requested: Option<&str>,
    native: &impl Fn(&str, Value) -> Result<Value>,
    mode: ConnectionMode,
) -> Result<String> {
    let (cached, source) = {
        let db = lock_db(db)?;
        (setting(&db, SELECTED, "")?, setting(&db, SOURCE, "")?)
    };
    let selected = requested.or_else(|| (!source.is_empty()).then_some(source.as_str()));
    let row = native(
        "calendar-ensure",
        json!({"calendarId":(!cached.is_empty()).then_some(&cached),"sourceId":selected,"attach":matches!(mode,ConnectionMode::Attach)}),
    )?;
    let id = crate::field(&row, "calendarId")?;
    let account = crate::field(&row, "sourceId")?;
    ensure!(
        selected.is_none_or(|s| s == account),
        "Calendar returned a different account"
    );
    ensure!(
        matches!(mode, ConnectionMode::Attach) || id == cached,
        "The linked calendar changed. Reconnect in Settings."
    );
    let mut db = lock_db(db)?;
    let tx = db.transaction()?;
    if id != cached {
        tx.execute("DELETE FROM calendar_links", [])?;
        tx.execute(
            "DELETE FROM apple_task_sync_errors WHERE service='calendar'",
            [],
        )?;
        tx.execute(
            "DELETE FROM settings WHERE key IN (?,?)",
            [LAST_SYNC, SKIPPED],
        )?;
    }
    write_setting(&tx, SELECTED, id)?;
    write_setting(&tx, SOURCE, account)?;
    write_setting(&tx, SOURCE_TITLE, crate::field(&row, "sourceTitle")?)?;
    tx.commit()?;
    Ok(id.into())
}

pub(super) fn record_error(db: &Connection, error: Option<&str>) -> Result<()> {
    write_setting(db, LAST_ERROR, error.unwrap_or(""))
}

pub(super) fn handle(
    db: &Mutex<Connection>,
    channel: &str,
    args: &[Value],
    native: &impl Fn(&str, Value) -> Result<Value>,
) -> Result<Value> {
    let arg = args.first().unwrap_or(&Value::Null);
    match channel {
        "calendar:request-access" => native("calendar-request", json!({})),
        "calendar:list-sources" => native("calendar-sources", json!({})),
        "calendar:get-status" => {
            let authorized = native("calendar-access", json!({}))?["authorized"] == true;
            let db = lock_db(db)?;
            let optional = |key| -> Result<Option<String>> {
                let s = setting(&db, key, "")?;
                Ok((!s.is_empty()).then_some(s))
            };
            let count: i64 = db.query_row(
                "SELECT count(*) FROM calendar_links WHERE event_id IS NOT NULL",
                [],
                |r| r.get(0),
            )?;
            Ok(
                json!({"authorized":authorized,"enabled":enabled(&db)?,"sourceId":optional(SOURCE)?,
                "sourceTitle":optional(SOURCE_TITLE)?,"calendarId":optional(SELECTED)?,"syncedCount":count,
                "lastSyncAt":optional(LAST_SYNC)?,"lastError":optional(LAST_ERROR)?,"skippedRecurring":setting(&db,SKIPPED,"0")?.parse::<u64>()?}),
            )
        }
        "calendar:toggle" | "calendar:resume" => {
            let resume = channel == "calendar:resume";
            let on = resume || arg.as_bool().context("Expected Calendar sync switch")?;
            if resume {
                connect(db, None, native, ConnectionMode::Resume)?;
            } else if on {
                let source = args
                    .get(1)
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        v.as_str()
                            .filter(|s| !s.is_empty())
                            .context("Expected Calendar account")
                    })
                    .transpose()?;
                {
                    let db = lock_db(db)?;
                    let current = setting(&db, SOURCE, "")?;
                    ensure!(
                        !enabled(&db)? || source.is_none_or(|s| s == current),
                        "Disable Calendar sync before changing account"
                    );
                }
                connect(db, source, native, ConnectionMode::Attach)?;
            }
            write_setting(&*lock_db(db)?, ENABLED, if on { "true" } else { "false" })?;
            if !on {
                native("calendar-unwatch", json!({}))?;
            }
            Ok(Value::Null)
        }
        _ => bail!("Unknown Calendar operation"),
    }
}
