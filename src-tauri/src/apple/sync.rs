mod signals;

use super::alarm::{Alarm, Mirror, Schedule};
use super::{dates, local_edit, lock_db, setting, write_setting};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Mutex;

pub(super) const ENABLED: &str = "reminders.sync_enabled";
pub(super) const LIST_ID: &str = "reminders.list_id";
pub(super) const SOURCE_ID: &str = "reminders.source_id";
pub(super) const SOURCE_TITLE: &str = "reminders.source_title";
pub(super) const FILTER: &str = "reminders.sync_filter";
pub(super) const IMPORT: &str = "reminders.import_enabled";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Sync,
    Filter,
    Force,
    Pull,
}

struct Task {
    id: String,
    title: String,
    body: Option<String>,
    due: Option<String>,
    status: String,
    priority: String,
    today: bool,
    revision: String,
    schedule: Schedule,
}

impl Task {
    fn terminal(&self) -> bool {
        matches!(self.status.as_str(), "done" | "cancelled")
    }

    fn included(&self, filter: &str) -> bool {
        !self.terminal()
            && (self.due.is_some() || filter == "all" || (filter == "today" && self.today))
    }

    fn outbound(&self, list: &str) -> Result<Value> {
        let priority = match self.priority.as_str() {
            "low" => 9,
            "medium" => 5,
            "high" => 1,
            _ => 0,
        };
        let notes = self
            .body
            .as_deref()
            .map(crate::domain::block_markdown)
            .map(|s| s.chars().take(500).collect::<String>())
            .filter(|s| !s.is_empty());
        let due = self
            .due
            .as_deref()
            .map(|d| dates::local_date(d).context("Invalid task due date"))
            .transpose()?;
        Ok(
            json!({"taskId":self.id,"listId":list,"title":self.title,"notes":notes,"dueDate":due,"priority":priority,"alarms":self.schedule.alarms(self.due.as_deref())}),
        )
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reminder {
    reminder_id: String,
    external_id: Option<String>,
    task_id: Option<String>,
    signal_at: Option<i64>,
    title: String,
    notes: Option<String>,
    due_date: Option<String>,
    priority: i64,
    is_completed: bool,
    modified: Option<f64>,
    recurrence: Option<String>,
    #[serde(default)]
    alarms: BTreeSet<Alarm>,
}

impl Reminder {
    fn signal_target(&self, list: &str) -> Value {
        json!({"listId":list, "reminderId":self.reminder_id, "modified":self.modified,
            "taskId":self.task_id, "signalAt":self.signal_at})
    }

    fn priority(&self) -> &'static str {
        match self.priority {
            1..=4 => "high",
            5..=8 => "medium",
            9 => "low",
            _ => "none",
        }
    }

    fn pulled_due<'a>(&'a self, task: &'a Task) -> Option<&'a str> {
        let local = task.due.as_deref();
        let remote = self.due_date.as_deref();
        // Keep the original all-day or zoned representation when only the title/priority changed.
        if remote.and_then(dates::local_date) == local.and_then(dates::local_date) {
            local
        } else {
            remote
        }
    }

    fn differs(&self, task: &Task) -> bool {
        self.title != task.title
            || self.priority() != task.priority
            || self.pulled_due(task) != task.due.as_deref()
    }
}

struct Link {
    id: String,
    external: Option<String>,
    revision: Option<String>,
    alarms: Option<String>,
}

fn sql_json<T: serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<T> {
    serde_json::from_slice(row.get_ref(index)?.as_bytes()?).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn get_task(db: &Connection, id: &str) -> Result<Option<Task>> {
    Ok(db.query_row("SELECT id,title,body,due_date,coalesce(status,'inbox'),coalesce(priority,'none'),
        coalesce(today,0),coalesce((SELECT id FROM task_events WHERE task_id=tasks.id ORDER BY created_at DESC,rowid DESC LIMIT 1),''),reminder_offset,reminder_times,reminder_rules,unixepoch(reminder_paused_until)
        FROM tasks WHERE id=?1 AND deleted_at IS NULL", [id], |r| {
        Ok(Task {id:r.get(0)?,title:r.get(1)?,body:r.get(2)?,due:r.get(3)?,
                 status:r.get(4)?,priority:r.get(5)?,today:r.get(6)?,revision:r.get(7)?, schedule:Schedule{
                     offset:r.get(8)?,times:sql_json(r,9)?,rules:sql_json(r,10)?,paused_until:r.get(11)?}})
    }).optional()?)
}

pub(super) fn task_link(db: &Connection, id: &str) -> Result<Value> {
    let task = get_task(db, id)?;
    let filter = setting(db, FILTER, "due_date_only")?;
    let link = db
        .query_row(
            "SELECT m.reminder_id,m.last_synced_at,v.revision FROM reminders_mapping m
        LEFT JOIN takt_reminders_revisions v USING(task_id) WHERE m.task_id=?",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    let eligible = task.as_ref().is_some_and(|t| t.included(&filter));
    let pending = match (&link, &task) {
        (Some((_, _, revision)), Some(task)) if eligible => {
            revision.as_ref().map(|r| r != &task.revision)
        }
        _ => Some(eligible || link.is_some()),
    };
    Ok(json!({"eligible":eligible, "localChangePending":pending,
        "remoteId":link.as_ref().map(|l| &l.0), "lastLinkedAt":link.and_then(|l|l.1)}))
}

fn save_link(
    db: &Connection,
    task: &str,
    id: &str,
    external: Option<&str>,
    alarms: &Mirror,
) -> Result<()> {
    db.execute(
        "INSERT INTO reminders_mapping(task_id,reminder_id,external_id,alarm_snapshot,last_synced_at)
        VALUES (?1,?2,?3,?4,strftime('%Y-%m-%dT%H:%M:%fZ','now'))
        ON CONFLICT(task_id) DO UPDATE SET reminder_id=excluded.reminder_id,
        external_id=excluded.external_id,alarm_snapshot=excluded.alarm_snapshot,last_synced_at=excluded.last_synced_at",
        params![task, id, external,serde_json::to_string(alarms)?],
    )?;
    db.execute("INSERT INTO takt_reminders_revisions(task_id,revision) VALUES (?1,
        coalesce((SELECT id FROM task_events WHERE task_id=?1 ORDER BY created_at DESC,rowid DESC LIMIT 1),''))
        ON CONFLICT(task_id) DO UPDATE SET revision=excluded.revision",[task])?;
    Ok(())
}

fn forget(db: &Connection, task: &str) -> Result<()> {
    db.execute("DELETE FROM reminders_mapping WHERE task_id=?1", [task])?;
    Ok(())
}

fn edit(db: &mut Connection, channel: &str, arg: Value) -> Result<Value> {
    crate::domain::dispatch_apple(db, channel, arg)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ListAction<'a> {
    Connect(Option<&'a str>),
    Resume,
}

pub(super) fn select_list(
    db: &Mutex<Connection>,
    action: ListAction<'_>,
    native: &impl Fn(&str, Value) -> Result<Value>,
) -> Result<String> {
    let (cached, source, title) = {
        let db = lock_db(db)?;
        (
            setting(&db, LIST_ID, "")?,
            setting(&db, SOURCE_ID, "")?,
            setting(&db, SOURCE_TITLE, "")?,
        )
    };
    let requested = match action {
        ListAction::Connect(Some(source)) => Some(source),
        _ => (!source.is_empty()).then_some(source.as_str()),
    };
    let result = native(
        "ensure",
        json!({"listId":(!cached.is_empty()).then_some(&cached),"attach":matches!(action, ListAction::Connect(_)), "sourceId":requested}),
    )?;
    let id = crate::field(&result, "listId")?;
    let source_id = crate::field(&result, "sourceId")?;
    let source_title = crate::field(&result, "sourceTitle")?;
    ensure!(
        requested.is_none_or(|selected| selected == source_id),
        "Reminders returned a different account"
    );
    ensure!(
        action != ListAction::Resume || id == cached,
        "The linked reminders list changed. Reconnect in Settings."
    );
    if cached != id || source != source_id || title != source_title {
        let mut db = lock_db(db)?;
        let tx = db.transaction()?;
        // Never interpret old mappings against a different list. Upgrade legacy links in place.
        if cached != id {
            tx.execute("DELETE FROM reminders_mapping", [])?;
            tx.execute(
                "DELETE FROM apple_task_sync_errors WHERE service='reminders'",
                [],
            )?;
        }
        write_setting(&tx, LIST_ID, id)?;
        write_setting(&tx, SOURCE_ID, source_id)?;
        write_setting(&tx, SOURCE_TITLE, source_title)?;
        tx.commit()?;
    }
    Ok(id.to_owned())
}

struct Index<'a> {
    ids: HashMap<&'a str, &'a Reminder>,
    signals: HashMap<&'a str, Vec<&'a Reminder>>,
    external: HashMap<&'a str, Option<&'a Reminder>>,
    tasks: HashMap<String, Option<&'a Reminder>>,
}

impl<'a> Index<'a> {
    fn new(rows: &'a [Reminder]) -> Self {
        let mut index = Self {
            ids: HashMap::new(),
            signals: HashMap::new(),
            external: HashMap::new(),
            tasks: HashMap::new(),
        };
        for r in rows {
            if r.signal_at.is_some() {
                if let Some(task) = r.task_id.as_deref() {
                    index.signals.entry(task).or_default().push(r);
                }
                continue;
            }
            index.ids.insert(&r.reminder_id, r);
            if let Some(ext) = r.external_id.as_deref().filter(|s| !s.is_empty()) {
                // Some recurring reminders share an external identifier. Never write to an ambiguous match.
                index
                    .external
                    .entry(ext)
                    .and_modify(|v| *v = None)
                    .or_insert(Some(r));
            }
            if let Some(id) =
                super::cloud_task_id("reminder", r.task_id.as_deref(), r.external_id.as_deref())
                    .filter(|_| !r.is_completed)
            {
                index
                    .tasks
                    .entry(id)
                    .and_modify(|v| *v = None)
                    .or_insert(Some(r));
            }
        }
        index
    }

    fn resolve(&self, task: &str, link: Option<&Link>) -> Result<Option<&'a Reminder>> {
        if let Some((link, r)) = link.and_then(|m| self.ids.get(m.id.as_str()).map(|r| (m, *r))) {
            ensure!(
                r.task_id.as_deref().is_none_or(|id| id == task),
                "A different task now owns this reminder"
            );
            ensure!(
                link.external
                    .as_deref()
                    .zip(r.external_id.as_deref())
                    .is_none_or(|(a, b)| a == b)
                    || r.task_id.as_deref() == Some(task),
                "Reminder device identifier was reused"
            );
            if let Some(other) = self.tasks.get(task) {
                ensure!(
                    other.is_some_and(|other| other.reminder_id == r.reminder_id),
                    "Multiple reminders claim the same Takt task"
                );
            }
            return Ok(Some(r));
        }
        // A reopened task needs a fresh reminder after its previous one was completed.
        if let Some(found) = self.tasks.get(task) {
            return found
                .map(Some)
                .context("Multiple reminders claim the same Takt task");
        }
        if let Some(found) = link
            .and_then(|m| m.external.as_deref())
            .and_then(|id| self.external.get(id))
        {
            return found
                .map(Some)
                .context("Multiple reminders share the former iCloud identifier");
        }
        Ok(None)
    }
}

struct SyncOptions<'a> {
    mode: Mode,
    filter: String,
    cancel: &'static str,
    list: &'a str,
}

fn reconcile_task(
    db: &mut Connection,
    id: &str,
    link: Option<&Link>,
    remote: Option<&Reminder>,
    entries: &[&Reminder],
    opt: &SyncOptions<'_>,
    native: &impl Fn(&str, Value) -> Result<Value>,
) -> Result<bool> {
    let task = get_task(db, id)?;
    let push = opt.mode != Mode::Pull;
    if push && (task.as_ref().is_none_or(Task::terminal) || remote.is_some_and(|r| r.is_completed))
    {
        signals::remove_open(entries, opt.list, native)?;
    }
    let Some(reminder) = remote else {
        if let Some(link) = link {
            if let Some(task) = task.filter(|t| !t.terminal()) {
                // A peer removes the reminder when its Calendar event is deleted and the task loses its deadline.
                // With two independent iCloud streams, a missing mirror cannot by itself prove completion.
                let calendar_linked: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM calendar_links WHERE task_id=?)",
                    [id],
                    |r| r.get(0),
                )?;
                let locally_changed = link
                    .revision
                    .as_ref()
                    .is_some_and(|rev| *rev != task.revision);
                if calendar_linked || (locally_changed && task.due.is_none()) {
                    if locally_changed {
                        forget(db, id)?;
                    }
                    return Ok(false);
                }
                if push {
                    signals::remove_open(entries, opt.list, native)?;
                }
                local_edit(db, |db| {
                    edit(db, opt.cancel, json!(task.id))?;
                    forget(db, id)
                })?;
                return Ok(true);
            }
            forget(db, id)?;
        } else if let Some(task) = task.filter(|t| push && t.included(&opt.filter)) {
            let created = native("create", task.outbound(opt.list)?)?;
            let mut mirror = Mirror {
                fixed: task.schedule.alarms(task.due.as_deref()),
                ..Mirror::default()
            };
            let rid = created["reminderId"]
                .as_str()
                .context("Missing created reminder identifier")?;
            save_link(db, id, rid, created["externalId"].as_str(), &mirror)?;
            signals::publish(db, &task, opt.list, entries, &mut mirror, native)?;
        }
        return Ok(false);
    };

    let target =
        json!({"listId":opt.list,"reminderId":reminder.reminder_id,"modified":reminder.modified});
    let Some(task) = task else {
        if push {
            native("delete", target)?;
            forget(db, id)?;
        }
        return Ok(false);
    };
    if reminder.is_completed {
        if !task.terminal() {
            local_edit(db, |db| {
                edit(db, "task:complete", json!(id))?;
                forget(db, id)
            })?;
            return Ok(true);
        }
        forget(db, id)?;
        return Ok(false);
    }
    if task.terminal() {
        if push {
            native("complete", target)?;
            forget(db, id)?;
        }
        return Ok(false);
    }
    // Local edits win on push. Pull-only and unedited mappings take phone changes.
    let dirty = link
        .and_then(|m| m.revision.as_deref())
        .is_some_and(|v| v != task.revision);
    let send = push && (dirty || opt.mode == Mode::Force);
    if push && !task.included(&opt.filter) && (send || opt.mode == Mode::Filter) {
        signals::remove_open(entries, opt.list, native)?;
        native("delete", target)?;
        forget(db, id)?;
        return Ok(false);
    }
    let different = reminder.differs(&task);
    let local_alarms = task.schedule.alarms(task.due.as_deref());
    let base: Mirror = match link.and_then(|l| l.alarms.as_deref()) {
        Some(snapshot) => serde_json::from_str(snapshot)?,
        None => {
            // Recover an old primary saved to EventKit before its alarm snapshot reached SQLite.
            let rolling =
                super::notifications::cloud_repeats(db, id, chrono::Utc::now().timestamp())?
                    .into_iter()
                    .map(|epoch| Alarm::Absolute { epoch })
                    .collect();
            Mirror {
                rolling,
                ..Mirror::default()
            }
        }
    };
    let mut alarms = reminder.alarms.clone();
    let effective_due = if send {
        task.due.as_deref()
    } else {
        reminder.pulled_due(&task)
    };
    alarms.retain(|a| task.schedule.allowed(a, effective_due));
    alarms.retain(|a| {
        !base.rolling.contains(a) || base.fixed.contains(a) || local_alarms.contains(a)
    });
    let mut mirror = base;
    if push {
        for removed in mirror.fixed.difference(&local_alarms) {
            alarms.remove(removed);
        }
        alarms.extend(local_alarms.difference(&mirror.fixed).cloned());
        mirror.rolling.clear();
    }
    mirror.fixed = alarms.clone();
    let push_alarms = push && alarms != reminder.alarms;
    let pull_alarms = alarms != local_alarms;
    let changed = (different && !send) || pull_alarms;
    if push_alarms || send {
        let mut payload = task.outbound(opt.list)?;
        if push_alarms || different || payload["notes"].as_str() != reminder.notes.as_deref() {
            payload["alarmOnly"] = json!(!send);
            if push_alarms {
                payload["alarms"] = json!(alarms);
            } else {
                payload.as_object_mut().unwrap().remove("alarms");
            }
            payload["reminderId"] = json!(reminder.reminder_id);
            payload["modified"] = json!(reminder.modified);
            native("update", payload)?;
        }
    }
    local_edit(db, |db| {
        if changed {
            let mut patch = json!({"id":id});
            if different && !send {
                patch["title"] = json!(reminder.title);
                patch["dueDate"] = json!(reminder.pulled_due(&task));
                patch["priority"] = json!(reminder.priority());
            }
            if pull_alarms {
                let fields = task.schedule.pulled(
                    if send {
                        task.due.as_deref()
                    } else {
                        reminder.pulled_due(&task)
                    },
                    &alarms,
                )?;
                patch
                    .as_object_mut()
                    .unwrap()
                    .extend(fields.as_object().unwrap().clone());
            }
            edit(db, "task:update", patch)?;
        }
        save_link(
            db,
            id,
            &reminder.reminder_id,
            reminder.external_id.as_deref(),
            &mirror,
        )
    })?;
    if push {
        let task = if changed {
            get_task(db, id)?.context("Synced task disappeared")?
        } else {
            task
        };
        if task.included(&opt.filter) {
            signals::publish(db, &task, opt.list, entries, &mut mirror, native)?;
        }
    }
    Ok(changed)
}

pub(super) fn reconcile(
    db: &Mutex<Connection>,
    list: &str,
    mode: Mode,
    native: &impl Fn(&str, Value) -> Result<Value>,
    changed: &mut bool,
    interrupted: &impl Fn() -> bool,
) -> Result<()> {
    // Fetch and decode the entire scoped list before inferring any remote deletions.
    ensure!(!interrupted(), "Reminders sync interrupted");
    ensure!(
        setting(&*lock_db(db)?, ENABLED, "false")? == "true",
        "Reminders sync is not active"
    );
    let fetched: Vec<Reminder> = serde_json::from_value(native("fetch", json!({"listId":list}))?)?;
    let index = Index::new(&fetched);
    let (opt, import, ids, links) = {
        let db = lock_db(db)?;
        ensure!(
            setting(&db, ENABLED, "false")? == "true",
            "Reminders sync is not active"
        );
        let statuses = setting(&db, "task_statuses", "{}")?;
        let statuses: Value = serde_json::from_str(&statuses).unwrap_or_default();
        let cancel = if statuses["enabled"]
            .as_array()
            .is_some_and(|xs| xs.iter().any(|v| v == "cancelled"))
        {
            "task:cancel"
        } else {
            "task:complete"
        };
        let mut stmt = db.prepare("SELECT id FROM tasks WHERE deleted_at IS NULL UNION SELECT task_id FROM reminders_mapping")?;
        let ids = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt = db.prepare(
            "SELECT m.task_id,m.reminder_id,m.external_id,v.revision,m.alarm_snapshot
            FROM reminders_mapping m LEFT JOIN takt_reminders_revisions v ON m.task_id=v.task_id",
        )?;
        let links = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Link {
                        id: r.get(1)?,
                        external: r.get(2)?,
                        revision: r.get(3)?,
                        alarms: r.get(4)?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        (
            SyncOptions {
                list,
                mode,
                filter: setting(&db, FILTER, "due_date_only")?,
                cancel,
            },
            setting(&db, IMPORT, "true")? == "true",
            ids,
            links,
        )
    };

    let mut consumed = HashSet::with_capacity(links.len());
    let mut resolved = Vec::with_capacity(ids.len());
    for id in &ids {
        ensure!(!interrupted(), "Reminders sync interrupted");
        let link = links.get(id);
        let resolution = index.resolve(id, link).and_then(|remote| {
            if let Some(r) = remote {
                ensure!(
                    consumed.insert(r.reminder_id.as_str()),
                    "Two tasks are linked to the same reminder"
                );
            }
            Ok(remote)
        });
        if let Err(e) = &resolution {
            super::task_sync_error(&*lock_db(db)?, "reminders", id, Some(&e.to_string()))?;
        }
        let remote = resolution?;
        resolved.push((id, link, remote));
    }
    let mut first_error = None;
    for (id, link, remote) in resolved {
        ensure!(!interrupted(), "Reminders sync interrupted");
        let mut conn = lock_db(db)?;
        let entries = index
            .signals
            .get(id.as_str())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let result = reconcile_task(&mut conn, id, link, remote, entries, &opt, native);
        super::task_sync_error(
            &conn,
            "reminders",
            id,
            result.as_ref().err().map(ToString::to_string).as_deref(),
        )?;
        match result {
            Ok(edited) => *changed |= edited,
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    if import {
        for r in &fetched {
            ensure!(!interrupted(), "Reminders sync interrupted");
            if r.signal_at.is_some() || consumed.contains(r.reminder_id.as_str()) || r.is_completed
            {
                continue;
            }
            let mut conn = lock_db(db)?;
            let result = local_edit(&mut conn, |db| {
                let mut fields = Schedule::default().pulled(r.due_date.as_deref(), &r.alarms)?;
                fields.as_object_mut().unwrap().extend(
                    json!({"title":r.title,"body":r.notes,"status":"inbox",
                    "dueDate":r.due_date,"priority":r.priority(),"recurrence":r.recurrence})
                    .as_object()
                    .unwrap()
                    .clone(),
                );
                let task = crate::domain::import_apple_task(
                    db,
                    &fields,
                    super::cloud_task_id(
                        "reminder",
                        r.task_id.as_deref(),
                        r.external_id.as_deref(),
                    )
                    .as_deref(),
                )?;
                save_link(
                    db,
                    task["id"]
                        .as_str()
                        .context("Missing imported task identifier")?,
                    &r.reminder_id,
                    r.external_id.as_deref(),
                    &Mirror {
                        fixed: r.alarms.clone(),
                        ..Mirror::default()
                    },
                )
            });
            match result {
                Ok(()) => *changed = true,
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
    }
    if let Some(error) = first_error {
        bail!(error);
    }
    Ok(())
}
