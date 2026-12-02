use super::*;
use jiff::tz::TimeZone;
use rusqlite::{functions::FunctionFlags, types::Value as SqlValue};
use std::collections::{BTreeMap, HashSet};

const STATUSES: &[&str] = &[
    "inbox",
    "active",
    "in_progress",
    "waiting",
    "review",
    "someday",
    "cancelled",
    "done",
];
const PRIORITIES: &[&str] = &["none", "low", "medium", "high"];
const AT_DUE: &str = "at_due";
const REMINDER_OFFSETS: &[&str] = &[AT_DUE, "15m", "1h", "1d", "off"];
const COLUMNS: &[(&str, &str)] = &[
    ("parentId", "parent_id"),
    ("title", "title"),
    ("body", "body"),
    ("status", "status"),
    ("priority", "priority"),
    ("today", "today"),
    ("tags", "tags"),
    ("dueDate", "due_date"),
    ("plannedDate", "planned_date"),
    ("dueType", "due_type"),
    ("recurrence", "recurrence"),
    ("recurrenceZone", "recurrence_zone"),
    ("recurrenceSourceId", "recurrence_source_id"),
    ("reminderOffset", "reminder_offset"),
    ("reminderRules", "reminder_rules"),
    ("reminderTimes", "reminder_times"),
    ("reminderIntervalWindow", "reminder_interval_window"),
    ("reminderPausedUntil", "reminder_paused_until"),
    ("reminderIntervalMinutes", "reminder_interval_minutes"),
    ("order", "order"),
];
const EXTRA: &[(&str, &str)] = &[
    ("recurrencePreviousId", "recurrence_previous_id"),
    ("recurrenceSlot", "recurrence_slot"),
    ("skippedAt", "skipped_at"),
    ("createdAt", "created_at"),
    ("completedAt", "completed_at"),
    ("cancelledAt", "cancelled_at"),
    ("deletedAt", "deleted_at"),
    ("effort", "effort"),
];

fn default_statuses() -> Value {
    json!({"enabled":["inbox","active","in_progress","waiting","done"],"order":["active","in_progress","waiting","done"]})
}

fn config(db: &Connection) -> Result<Value> {
    Ok(setting(db, "task_statuses")?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(default_statuses))
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    task_query::initialize(db)?;
    // SQLite's built-in lower() only handles ASCII. Task filters also accept Cyrillic.
    db.create_scalar_function(
        "takt_lower",
        1,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_DIRECTONLY,
        |ctx| Ok(ctx.get::<Option<String>>(0)?.map(|s| s.to_lowercase())),
    )?;
    if setting(db, "task_statuses")?.is_none() {
        put_setting(db, "task_statuses", &default_statuses().to_string())?;
    }
    // Completed items stay on Today until the next local midnight.
    db.execute_batch("UPDATE tasks SET today=0 WHERE deleted_at IS NULL AND today=1 AND status IN ('done','cancelled')
        AND coalesce(completed_at,cancelled_at,'1970-01-01') < strftime('%Y-%m-%dT%H:%M:%fZ','now','localtime','start of day','utc');")?;
    if let Some(days) = setting(db, "tasks.auto_clean_days")?
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|n| *n > 0)
    {
        // Restoring an old completed task starts a fresh cleanup period.
        let mut statement = db.prepare("UPDATE tasks SET deleted_at=? WHERE deleted_at IS NULL
            AND status IN ('done','cancelled') AND
            max(coalesce(completed_at,cancelled_at),coalesce((SELECT max(created_at) FROM task_events
            WHERE task_id=tasks.id AND action='restore'),'')) < strftime('%Y-%m-%dT%H:%M:%fZ','now',?) RETURNING id")?;
        let ids = statement.query_map(params![now(),format!("-{days} days")], |row| row.get::<_,String>(0))?;
        for task_id in ids {
            trash::mark(db, &task_id?)?;
        }
    }
    db.execute(
        "DELETE FROM tasks WHERE deleted_at < strftime('%Y-%m-%dT%H:%M:%fZ','now','-30 days')",
        [],
    )?;
    Ok(())
}

pub(super) fn tags(v: &Value) -> Vec<String> {
    let parsed;
    let arr = if let Some(raw) = v.as_str() {
        parsed = serde_json::from_str::<Value>(raw).unwrap_or_default();
        parsed.as_array()
    } else {
        v.as_array()
    };
    let mut result = Vec::new();
    for tag in arr.into_iter().flatten().filter_map(Value::as_str) {
        let name = tag.replace(',', "").trim().to_lowercase();
        if !name.is_empty() && !result.contains(&name) {
            result.push(name);
        }
    }
    result
}

fn hydrate(mut row: Value) -> Value {
    row["tags"] = json!(tags(&row["tags"]));
    row
}

pub(super) fn get(db: &Connection, id: &str) -> Result<Value> {
    db.query_row(
        "SELECT * FROM tasks WHERE id=? AND deleted_at IS NULL",
        [id],
        row_json,
    )
    .optional()?
    .map(hydrate)
    .ok_or_else(|| anyhow!("Task not found: {id}"))
}

pub(super) fn list(db: &Connection, arg: &Value) -> Result<Vec<Value>> {
    ensure!(arg.is_null() || arg.is_object(), "Expected task filters.");
    let mut predicates = vec!["deleted_at IS NULL"];
    let mut values: Vec<SqlValue> = Vec::new();
    for (field, allowed) in [("status", STATUSES), ("priority", PRIORITIES)] {
        if let Some(v) = arg.get(field) {
            values.push(choice(v, allowed)?.to_owned().into());
            predicates.push(if field == "status" {
                "status=?"
            } else {
                "priority=?"
            });
        }
    }
    if let Some(parent) = arg.get("parentId") {
        if parent.is_null() {
            predicates.push("parent_id IS NULL");
        } else {
            predicates.push("parent_id=?");
            values.push(string(parent)?.to_owned().into());
        }
    }
    for (field,clause) in [("search","takt_lower(title) LIKE ?"),("tag","EXISTS(SELECT 1 FROM json_each(CASE WHEN json_valid(tags) THEN tags ELSE '[]' END) WHERE takt_lower(CAST(value AS TEXT)) LIKE ?)")] {
        if let Some(v)=arg.get(field) {
            let term=string(v)?.trim().to_lowercase();
            if !term.is_empty(){predicates.push(clause);values.push(format!("%{term}%").into());}
        }
    }
    Ok(task_query::select(db, arg, predicates, values)?
        .into_iter()
        .map(hydrate)
        .collect())
}

fn validate(input: &Value) -> Result<()> {
    ensure!(input.is_object(), "Expected task fields.");
    for &(key, _) in COLUMNS {
        let Some(v) = input.get(key) else { continue };
        match key {
            "status" => {
                choice(v, STATUSES)?;
            }
            "priority" => {
                choice(v, PRIORITIES)?;
            }
            "title" => {
                ensure!(!string(v)?.is_empty(), "Task title cannot be empty.");
            }
            "tags" => {
                ensure!(
                    v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
                    "Expected an array of tags."
                );
            }
            "today" => {
                ensure!(v.is_boolean(), "Expected a boolean today flag.");
            }
            "order" => {
                ensure!(v.is_number(), "Expected numeric task order.");
            }
            "plannedDate" if !v.is_null() => {
                ensure!(
                    recurrence::wall(string(v)?).is_some(),
                    "Invalid planned date."
                );
            }
            "recurrence" if !v.is_null() => {
                ensure!(
                    recurrence::supported(string(v)?),
                    "Unsupported recurrence rule."
                );
            }
            "dueType" if !v.is_null() => {
                choice(v, &["hard", "soft"])?;
            }
            "reminderOffset" if !v.is_null() => {
                choice(v, REMINDER_OFFSETS)?;
            }
            "reminderIntervalMinutes" if !v.is_null() => {
                ensure!(
                    v.as_i64().is_some_and(|n| (1..=10_080).contains(&n)),
                    "Reminder interval must be 1 to 10080 whole minutes."
                );
            }
            "reminderIntervalWindow" if !v.is_null() => {
                IntervalWindow::parse(v)?;
            }
            "reminderPausedUntil" if !v.is_null() => {
                chrono::DateTime::parse_from_rfc3339(string(v)?)
                    .map_err(|_| anyhow!("Pause until requires a date, time and UTC offset."))?;
            }
            "reminderRules" => {
                reminder_specs(v)?;
            }
            "reminderTimes" => {
                ensure!(v.is_array(), "Expected an array of reminder times.");
            }
            _ => {
                ensure!(
                    v.is_null() || v.is_string(),
                    "Expected string or null for {key}."
                );
            }
        }
    }
    Ok(())
}

fn default_offset(db: &Connection, input: &Value, before: &Value) -> Result<Option<Value>> {
    let has_start_rule = |task: &Value| {
        task["reminderRules"]
            .as_array()
            .is_some_and(|rules| rules.iter().any(|rule| rule["kind"] == "planned"))
    };
    // A task can retain a dormant rule after clearing its plan. Editing another rule preserves it.
    if has_start_rule(input) && (!has_start_rule(before) || input.get("plannedDate").is_some()) {
        ensure!(
            input
                .get("plannedDate")
                .unwrap_or(&before["plannedDate"])
                .is_string(),
            "Set a planned date before adding a start reminder."
        );
    }
    // Explicit reminder hours need an effective due date, including during partial updates.
    let due = input.get("dueDate").unwrap_or(&before["dueDate"]);
    let has_due = due.as_str().is_some_and(|s| !s.is_empty());
    if input["reminderTimes"]
        .as_array()
        .is_some_and(|times| !times.is_empty())
    {
        ensure!(has_due, "Set a due date before adding reminder times.");
    }

    // A user adding the first deadline inherits the profile preference exactly once.
    if !has_due
        || before["dueDate"].as_str().is_some_and(|s| !s.is_empty())
        || input.get("reminderOffset").is_some()
    {
        return Ok(None);
    }
    let value = setting(db, "notifications.default_offset")?;
    let offset = value
        .as_deref()
        .filter(|v| REMINDER_OFFSETS.contains(v))
        .unwrap_or(AT_DUE);
    Ok(Some(json!(offset)))
}

// Snapshot writes use UPSERT to preserve rowid, attachments and child references.
pub(super) fn store(db: &Connection, snapshot: &Value) -> Result<Value> {
    let task_id = identifier(&snapshot["id"])?;
    if snapshot["reminderIntervalWindow"].is_object() {
        ensure!(
            snapshot["reminderIntervalMinutes"].is_number(),
            "Set a reminder interval before choosing working hours."
        );
    }
    let mut columns = vec!["id"];
    let mut values = vec![SqlValue::Text(task_id.to_owned())];
    let mut assignments = Vec::new();
    for &(field, column) in COLUMNS.iter().chain(EXTRA.iter()) {
        let Some(v) = snapshot.get(field) else {
            continue;
        };
        let val = match v {
            _ if field == "tags" => SqlValue::Text(json!(tags(v)).to_string()),
            _ if field == "reminderIntervalWindow" && !v.is_null() => {
                SqlValue::Text(serde_json::to_string(&IntervalWindow::parse(v)?)?)
            }
            _ if field == "reminderPausedUntil" && !v.is_null() => {
                // Native fire times use whole seconds. A fractional pause must not end early.
                let at = chrono::DateTime::parse_from_rfc3339(string(v)?)?;
                let second = at.timestamp() + i64::from(at.timestamp_subsec_nanos() != 0);
                let until = chrono::DateTime::from_timestamp(second, 0)
                    .ok_or_else(|| anyhow!("Invalid pause timestamp"))?;
                SqlValue::Text(until.to_rfc3339_opts(SecondsFormat::Secs, true))
            }
            _ if field == "reminderRules" => {
                SqlValue::Text(serde_json::to_string(&reminder_specs(v)?)?)
            }
            _ if field == "reminderTimes" => {
                SqlValue::Text(serde_json::to_string(&reminder_times(v)?)?)
            }
            Value::String(s) => s.clone().into(),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    i.into()
                } else {
                    n.as_f64().unwrap_or_default().into()
                }
            }
            Value::Bool(b) => (*b as i64).into(),
            Value::Null => SqlValue::Null,
            _ => bail!("Invalid task field {field}."),
        };
        columns.push(column);
        values.push(val);
        assignments.push(format!("\"{column}\"=excluded.\"{column}\""));
    }
    let names = columns
        .iter()
        .map(|col| format!("\"{col}\""))
        .collect::<Vec<_>>()
        .join(",");
    let slots = vec!["?"; columns.len()].join(",");
    let stmt = format!(
        "INSERT INTO tasks({names}) VALUES ({slots}) ON CONFLICT(id) DO UPDATE SET {} RETURNING *",
        assignments.join(",")
    );
    Ok(hydrate(db.query_row(
        &stmt,
        params_from_iter(values),
        row_json,
    )?))
}

fn check_parent(db: &Connection, parent: &str) -> Result<()> {
    let parent = get(db, parent).map_err(|_| anyhow!("Parent task not found: {parent}"))?;
    ensure!(
        parent["parentId"].is_null(),
        "Tasks support one nesting level only. Choose a top-level parent task."
    );
    Ok(())
}

// Pin only new or changed times. Existing offset-free series keep following the Mac.
fn pin_series_dates(fields: &mut Map<String, Value>, before: &Value) -> Result<()> {
    if fields.get("recurrence").is_some_and(Value::is_null) && before["recurrenceZone"].is_string()
        && !fields.contains_key("recurrenceZone")
    {
        fields.insert("recurrenceZone".into(), Value::Null);
    }
    let zone = fields.get("recurrenceZone").unwrap_or(&before["recurrenceZone"]);
    let Some(name) = zone.as_str() else { return Ok(()) };
    ensure!(fields.get("recurrence").unwrap_or(&before["recurrence"]).is_string(),
        "A series time zone requires a recurrence rule.");
    let zone = TimeZone::get(name).map_err(|_| anyhow!("Unknown IANA time zone: {name}"))?;
    let zone_changed = fields.contains_key("recurrenceZone");
    for key in ["dueDate", "plannedDate"] {
        let value = fields.get(key).or_else(|| zone_changed.then_some(&before[key]));
        if let Some(text) = value.and_then(Value::as_str) {
            let pinned = recurrence::pin_input(text, &zone)?;
            fields.insert(key.into(), json!(pinned));
        }
    }
    Ok(())
}

fn insert_task(
    db: &Connection,
    input: &Value,
    source: Source,
    task_id: &str,
    predecessor: Option<(&Value, &str)>,
) -> Result<(Value, String)> {
    validate(input)?;
    identifier(&input["title"])?;
    let mut task = json!({"id":task_id,"createdAt":now()});
    // Copy only fields accepted by the create contract, including explicit nulls.
    for &(key, _) in COLUMNS {
        if let Some(v) = input.get(key) {
            task[key] = v.clone();
        }
    }
    pin_series_dates(task.as_object_mut().unwrap(), &Value::Null)?;
    if let Some((previous, slot)) = predecessor {
        task["recurrencePreviousId"] = previous["id"].clone();
        task["recurrenceSlot"] = json!(slot);
    }
    let parent = task["parentId"].as_str().filter(|s| !s.is_empty());
    if let Some(parent) = parent {
        check_parent(db, parent)?;
    }
    if task.get("order").is_none() {
        let order = if parent.is_some() {
            "max(\"order\")+1"
        } else {
            "min(\"order\")-1"
        };
        task["order"] = db.query_row(
            &format!("SELECT coalesce({order},0) AS position FROM tasks WHERE deleted_at IS NULL"),
            [],
            row_json,
        )?["position"]
            .clone();
    }
    let created = store(db, &task)?;
    let event = history::log(db, "create", source, &Value::Null, &created)?;
    Ok((created, event))
}

fn create(db: &Connection, input: &Value, source: Source, task_id: &str) -> Result<Value> {
    let (created, event) = insert_task(db, input, source, task_id, None)?;
    history::push(db, source, &[event])?;
    Ok(created)
}

// Keep Takt's UUID across iCloud devices so Calendar and Reminders converge on the same task.
pub(super) fn import_apple(db: &Connection, input: &Value, marker: Option<&str>) -> Result<Value> {
    let Some(uuid) = marker.and_then(|id| Uuid::parse_str(id).ok()) else {
        return create(db, input, Source::User, &id());
    };
    let id = uuid.to_string();
    ensure!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?)",
            [&id],
            |r| r.get::<_, bool>(0)
        )?,
        "An existing task already owns this Apple record marker"
    );
    create(db, input, Source::User, &id)
}

fn change(
    db: &Connection,
    before: &Value,
    patch: &Value,
    action: &str,
    source: Source,
) -> Result<(Value, String)> {
    let mut next = before.clone();
    for (k, v) in patch
        .as_object()
        .ok_or_else(|| anyhow!("Invalid task patch."))?
    {
        next[k] = v.clone();
    }
    let after = store(db, &next)?;
    let event = history::log(db, action, source, before, &after)?;
    Ok((after, event))
}

fn edit_reminder_rule(
    db: &Connection,
    channel: &str,
    arg: &Value,
    source: Source,
) -> Result<Value> {
    let task = get(db, identifier(&arg["id"])?)?;
    // Compare canonical rules under the caller's savepoint. Other reminder fields are independent.
    let mut rules = reminder_specs(&task["reminderRules"])?;
    let rule = reminder_specs(&json!([arg["rule"]]))?.remove(0);
    match (rules.binary_search(&rule), channel) {
        (Err(index), "task:add-reminder-rule") => rules.insert(index, rule),
        (Ok(index), "task:remove-reminder-rule") => {
            rules.remove(index);
        }
        _ => return Ok(task),
    }
    update(db, &json!({"id":task["id"], "reminderRules":rules}), source)
}

fn update(db: &Connection, arg: &Value, source: Source) -> Result<Value> {
    validate(arg)?;
    let id = identifier(&arg["id"])?;
    let before = get(db, id)?;
    if let Some(parent) = arg["parentId"].as_str().filter(|s| !s.is_empty()) {
        ensure!(id != parent, "A task cannot be its own parent.");
        check_parent(db, parent)?;
        let children: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE parent_id=? AND deleted_at IS NULL)",
            [id],
            |r| r.get(0),
        )?;
        ensure!(!children,"Cannot move a task with subtasks under another parent. Move or complete subtasks first.");
    }
    let mut patch: Map<String, Value> = COLUMNS
        .iter()
        .filter_map(|(key, _)| arg.get(*key).map(|v| ((*key).to_owned(), v.clone())))
        .collect();
    ensure!(!patch.is_empty(), "No values to set.");
    // Turning off the main interval clears its dependent window in the same update.
    if arg.get("reminderIntervalMinutes").is_some_and(Value::is_null)
        && !patch.contains_key("reminderIntervalWindow")
    {
        patch.insert("reminderIntervalWindow".into(), Value::Null);
    }
    // Editing a pinned series' anchor starts subsequent occurrences at the new wall time.
    if arg.get("recurrenceZone").is_some_and(|zone| zone != &before["recurrenceZone"])
        || (before["recurrenceZone"].is_string() &&
            (arg.get("dueDate").is_some() || (before["dueDate"].is_null() && arg.get("plannedDate").is_some())))
    {
        patch.insert("recurrenceSlot".into(), Value::Null);
    }
    pin_series_dates(&mut patch, &before)?;
    if source == Source::User {
        if let Some(offset) = default_offset(db, arg, &before)? {
            patch.insert("reminderOffset".to_owned(), offset);
        }
    }
    // A detached former root can start a new series without claiming its existing successors.
    if arg["recurrence"].is_string()
        && before["recurrence"].is_null()
        && before["recurrenceSourceId"].is_null()
    {
        let has_series: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE recurrence_source_id=? AND deleted_at IS NULL)",
            [id],
            |r| r.get(0),
        )?;
        if has_series {
            patch.insert("recurrenceSourceId".into(), json!(super::id()));
        }
    }
    let mut events = Vec::new();
    let completing = arg["status"] == "done" && before["status"] != "done";
    if completing {
        patch.remove("status");
    } else if let Some(status) = arg["status"]
        .as_str()
        .filter(|s| Some(*s) != before["status"].as_str())
    {
        if status != "cancelled" {
            retract_successor(db, &before, source, &mut events)?;
            patch.insert("skippedAt".into(), Value::Null);
        }
        patch.insert("completedAt".into(), Value::Null);
        patch.insert(
            "cancelledAt".into(),
            json!((status == "cancelled").then(now)),
        );
    }
    let mut after = before;
    if patch.iter().any(|(key, value)| after[key] != *value) {
        let changed = change(db, &after, &Value::Object(patch), "update", source)?;
        after = changed.0;
        events.push(changed.1);
    }
    if completing {
        after = visit(
            db,
            &after,
            Operation::Complete,
            Children::Guard,
            source,
            &mut HashSet::new(),
            &mut events,
        )?;
    }
    history::push(db, source, &events)?;
    Ok(after)
}

fn terminal(task: &Value) -> bool {
    matches!(task["status"].as_str(), Some("done" | "cancelled"))
}

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Complete,
    Delete,
}

#[derive(Clone, Copy, PartialEq)]
enum Children {
    Guard,
    Cascade,
    Selected,
}

fn visit(
    db: &Connection,
    task: &Value,
    op: Operation,
    children_mode: Children,
    source: Source,
    seen: &mut HashSet<String>,
    events: &mut Vec<String>,
) -> Result<Value> {
    let id = identifier(&task["id"])?;
    if op == Operation::Complete && task["status"] == "done" {
        return Ok(task.clone());
    }
    ensure!(
        op != Operation::Complete || task["skippedAt"].is_null(),
        "Reopen the skipped occurrence before completing it."
    );
    ensure!(
        seen.insert(id.to_owned()),
        "Task hierarchy cycle detected for task {id}."
    );
    let mut children = rows(
        db,
        "SELECT * FROM tasks WHERE parent_id=? AND deleted_at IS NULL",
        [id],
    )?;
    if op == Operation::Complete && children_mode == Children::Selected {
        // A successor generated earlier in this same selection belongs to the next cycle.
        children.retain(|child| !child["recurrencePreviousId"].as_str().is_some_and(|id| seen.contains(id) && !terminal(child)));
    }
    let active = children.iter().filter(|c| !terminal(c)).count();
    if active > 0 && children_mode != Children::Cascade {
        if children_mode == Children::Selected {
            bail!(
                "Select or resolve the {active} active subtask(s) of ‘{}’ first.",
                string(&task["title"])?
            );
        }
        let (action, flag) = if op == Operation::Complete {
            ("complete", "completeChildren")
        } else {
            ("delete", "cascade")
        };
        bail!("Cannot {action} parent task with active subtasks. Resolve {active} active subtask(s) first or retry with {flag}.");
    }
    for child in children.into_iter().map(hydrate) {
        if op == Operation::Complete && terminal(&child) {
            continue;
        }
        if children_mode == Children::Cascade {
            visit(db, &child, op, Children::Cascade, source, seen, events)?;
        } else {
            let (_, event) = change(db, &child, &json!({"parentId":null}), "move", source)?;
            events.push(event);
        }
    }
    if op == Operation::Delete {
        db.execute(
            "UPDATE tasks SET deleted_at=? WHERE id=?",
            params![now(), id],
        )?;
        trash::mark(db, id)?;
        events.push(history::log(db, "delete", source, task, &Value::Null)?);
        return Ok(Value::Null);
    }
    let (result, event) = change(
        db,
        task,
        &json!({"status":"done","completedAt":now(),"cancelledAt":null}),
        "complete",
        source,
    )?;
    events.push(event);
    if let Some((input, slot)) = next_occurrence(&result) {
        events.push(insert_task(db, &input, source, &super::id(), Some((&result, &slot)))?.1);
    }
    Ok(result)
}

fn change_tree(db: &Connection, arg: &Value, op: Operation, source: Source) -> Result<Value> {
    let id = identifier(if arg.is_string() { arg } else { &arg["id"] })?;
    let flag = if op == Operation::Complete {
        "completeChildren"
    } else {
        "cascade"
    };
    let cascade = match arg.get(flag) {
        None => false,
        Some(v) => v
            .as_bool()
            .ok_or_else(|| anyhow!("Expected boolean {flag}."))?,
    };
    let mut events = Vec::new();
    let result = visit(
        db,
        &get(db, id)?,
        op,
        if cascade {
            Children::Cascade
        } else {
            Children::Guard
        },
        source,
        &mut HashSet::new(),
        &mut events,
    )?;
    history::push(db, source, &events)?;
    Ok(result)
}

fn next_occurrence(task: &Value) -> Option<(Value, String)> {
    let rule = task["recurrence"].as_str()?;
    let zone = task["recurrenceZone"].as_str().map(TimeZone::get).transpose().ok()?;
    let zone = zone.as_ref();
    let clock = match zone {
        Some(zone) => zone.to_datetime(jiff::Timestamp::now()).to_string().parse().ok()?,
        None => chrono::Local::now().naive_local(),
    };
    let today = clock.date().to_string();
    let due = task["dueDate"].as_str();
    let planned = task["plannedDate"].as_str();
    let anchor = task["recurrenceSlot"]
        .as_str()
        .or(due)
        .or(planned)
        .unwrap_or(&today);
    // Retain the nominal clock separately so a DST gap affects only its own occurrence.
    let anchor = recurrence::format_wall(recurrence::series_wall(anchor, zone)?, anchor);
    let slot = recurrence::after(rule, &anchor, clock)?;
    let next_wall = recurrence::wall(&slot)?;
    let next = recurrence::series_date(next_wall, &slot, zone)?;
    let mut input = json!({"title":task["title"],"body":task["body"],"tags":task["tags"],"status":"inbox",
        "recurrence":rule,"recurrenceSourceId":task["recurrenceSourceId"].as_str().or(task["id"].as_str())});
    if due.is_some() || planned.is_none() {
        input["dueDate"] = json!(next);
    }
    if let (Some(plan), Some(due)) = (planned, due) {
        // Keep the relative calendar-day lead between planning and delivery.
        let shift = next_wall.date() - recurrence::series_wall(due, zone)?.date();
        let day = recurrence::series_wall(plan, zone)?.checked_add_signed(shift)?;
        input["plannedDate"] = json!(recurrence::series_date(day, plan, zone)?);
    } else if planned.is_some() {
        input["plannedDate"] = json!(next);
    }
    for field in [
        "parentId",
        "recurrenceZone",
        "priority",
        "dueType",
        "reminderOffset",
        "reminderTimes",
        "reminderIntervalMinutes",
        "reminderIntervalWindow",
    ] {
        if !task[field].is_null() {
            input[field] = task[field].clone();
        }
    }
    if let Some(rules) = task["reminderRules"].as_array() {
        input["reminderRules"] = json!(rules
            .iter()
            .filter(|r| r["kind"] != "absolute")
            .collect::<Vec<_>>());
    }
    Some((input, slot))
}

// A skip archives this slot and advances exactly once, sharing the completion scheduler.
fn skip(db: &Connection, arg: &Value, source: Source) -> Result<Value> {
    let task = get(db, identifier(&arg["id"])?)?;
    if task["skippedAt"].is_string() {
        return Ok(task);
    }
    ensure!(!terminal(&task), "Only an open occurrence can be skipped.");
    let (input, slot) = next_occurrence(&task)
        .ok_or_else(|| anyhow!("Set a valid repeat rule before skipping an occurrence."))?;
    let has_children: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE parent_id=? AND deleted_at IS NULL AND coalesce(status,'inbox') NOT IN ('done','cancelled'))",
        [identifier(&task["id"])?], |r| r.get(0))?;
    ensure!(
        !has_children,
        "Resolve active subtasks before skipping this occurrence."
    );
    let at = now();
    let (skipped, event) = change(
        db,
        &task,
        &json!({"status":"cancelled","cancelledAt":at,"skippedAt":at,"completedAt":null}),
        "skip",
        source,
    )?;
    let (_, generated) = insert_task(db, &input, source, &id(), Some((&skipped, &slot)))?;
    history::push(db, source, &[event, generated])?;
    Ok(skipped)
}

fn series(db: &Connection, arg: &Value) -> Result<Value> {
    let task = get(db, identifier(&arg["id"])?)?;
    ensure!(
        task["recurrence"].is_string() || task["recurrenceSourceId"].is_string(),
        "This task does not belong to a series."
    );
    let root = task["recurrenceSourceId"]
        .as_str()
        .unwrap_or(identifier(&task["id"])?);
    let members = rows(
        db,
        "SELECT * FROM tasks WHERE deleted_at IS NULL AND coalesce(recurrence_source_id,id)=?
        AND (recurrence IS NOT NULL OR recurrence_source_id IS NOT NULL) ORDER BY created_at,rowid",
        [root],
    )?;
    let items = members.into_iter().map(hydrate).collect::<Vec<_>>();
    // The preview uses the same clock, anchors and catch-up rule as completion.
    let next = items
        .iter()
        .find(|t| !terminal(t))
        .and_then(next_occurrence)
        .map(|(input, _)| json!({"dueDate":input["dueDate"],"plannedDate":input["plannedDate"]}));
    Ok(json!({"items":items, "next":next}))
}

// Reopening may retract only the untouched, directly generated occurrence.
fn retract_successor(
    db: &Connection,
    task: &Value,
    source: Source,
    events: &mut Vec<String>,
) -> Result<()> {
    if !terminal(task) || (task["recurrence"].is_null() && task["recurrenceSourceId"].is_null()) {
        return Ok(());
    }
    let id = identifier(&task["id"])?;
    let root = task["recurrenceSourceId"].as_str().unwrap_or(id);
    let successors = rows(db, "SELECT * FROM tasks WHERE deleted_at IS NULL AND id!=?1 AND
        coalesce(recurrence_source_id,id)=?2 AND (recurrence_source_id IS NOT NULL OR recurrence IS NOT NULL) AND
        (recurrence_previous_id=?1 OR coalesce(status,'inbox') NOT IN ('done','cancelled'))",
        params![id,root])?;
    if successors.is_empty() {
        return Ok(());
    }
    let conflict = "The series has advanced. Resolve the next occurrence before reopening.";
    ensure!(successors.len() == 1, "{conflict}");
    let next = hydrate(successors.into_iter().next().unwrap());
    ensure!(
        next["recurrencePreviousId"] == task["id"] && !terminal(&next),
        "{conflict}"
    );
    let next_id = identifier(&next["id"])?;
    check_successor(db, next_id)?;
    db.execute(
        "UPDATE tasks SET deleted_at=? WHERE id=?",
        params![now(), next_id],
    )?;
    events.push(history::log(db, "retract", source, &next, &Value::Null)?);
    Ok(())
}

// A later edit from another client, a child or attachment must survive any type of Undo.
pub(super) fn check_successor(db: &Connection, next_id: &str) -> Result<()> {
    let current = get(db, next_id)?;
    let conflict = "The next occurrence was edited. Resolve it before undoing the series change.";
    let snapshot: Option<String> = db.query_row("SELECT after FROM task_events WHERE task_id=?1
        AND (action='create' OR id='series-parent-repair:' || ?1)
        ORDER BY (id='series-parent-repair:' || ?1) DESC,rowid LIMIT 1", [next_id], |r| r.get(0)).optional()?;
    ensure!(
        snapshot
            .and_then(|s| serde_json::from_str(&s).ok())
            .map(hydrate)
            .map(|mut snapshot| {
                // Older create snapshots predate optional series fields.
                if snapshot.get("recurrenceZone").is_none() {
                    snapshot["recurrenceZone"] = Value::Null;
                }
                if snapshot.get("skippedAt").is_none() {
                    snapshot["skippedAt"] = Value::Null;
                }
                snapshot
            })
            .as_ref()
            == Some(&current),
        "{conflict}"
    );
    let linked: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE parent_id=?1 AND deleted_at IS NULL)
        OR EXISTS(SELECT 1 FROM attachments WHERE task_id=?1)",
        [next_id],
        |r| r.get(0),
    )?;
    ensure!(!linked, "{conflict}");
    Ok(())
}

fn selected_tasks(db: &Connection, arg: &Value) -> Result<Vec<Value>> {
    let ids = arg
        .as_array()
        .ok_or_else(|| anyhow!("Expected a list of task IDs."))?;
    ensure!(!ids.is_empty(), "Select at least one task.");
    for id in ids {
        identifier(id)?;
    }
    // Visit children before selected ancestors, including nested tasks in imported profiles.
    let tasks = rows(db,
        "WITH RECURSIVE selected AS (
             SELECT id,parent_id FROM tasks WHERE deleted_at IS NULL AND id IN (SELECT value FROM json_each(?))
         ), ordered(id,depth) AS (
             SELECT id,0 FROM selected WHERE parent_id IS NULL OR parent_id NOT IN (SELECT id FROM selected)
             UNION ALL SELECT child.id,parent.depth+1 FROM selected child JOIN ordered parent ON child.parent_id=parent.id
         ) SELECT tasks.* FROM tasks JOIN ordered USING (id) ORDER BY ordered.depth DESC, tasks.rowid",
        [arg.to_string()])?;
    ensure!(
        tasks.len() == ids.len(),
        "The selection contains a missing or duplicate task, or a hierarchy cycle."
    );
    Ok(tasks.into_iter().map(hydrate).collect())
}

// Append canonical rules without replacing each task's existing reminders or their cadence.
fn add_reminders(db: &Connection, ids: &Value, add: &Value, source: Source) -> Result<Value> {
    let rules = reminder_specs(add)?;
    ensure!(!rules.is_empty(), "Choose at least one reminder rule.");
    let mut events = Vec::new();
    for task in selected_tasks(db, ids)? {
        ensure!(
            !matches!(task["status"].as_str(), Some("done" | "cancelled")),
            "Select open tasks to add reminders."
        );
        for rule in &rules {
            match rule {
                ReminderSpec::Before { .. } => ensure!(
                    task["dueDate"].is_string(),
                    "Set a deadline on every selected task first."
                ),
                ReminderSpec::Planned {} => ensure!(
                    task["plannedDate"].is_string(),
                    "Set a planned date on every selected task first."
                ),
                _ => {}
            }
        }
        let mut combined = reminder_specs(&task["reminderRules"])?;
        combined.extend_from_slice(&rules);
        combined.sort_unstable();
        combined.dedup();
        let combined = json!(combined);
        if combined != task["reminderRules"] {
            events.push(
                change(
                    db,
                    &task,
                    &json!({"reminderRules":combined}),
                    "update",
                    source,
                )?
                .1,
            );
        }
    }
    history::push(db, source, &events)?;
    Ok(json!({"changed":events.len()}))
}

fn bulk_change(db: &Connection, arg: &Value, source: Source) -> Result<Value> {
    if let Some(add) = arg.get("addReminderRules") {
        ensure!(
            arg.get("status").is_none() && arg.get("delete").is_none(),
            "Choose one bulk action."
        );
        return add_reminders(db, &arg["ids"], add, source);
    }
    let status = match (arg.get("status"), arg.get("delete")) {
        (Some(status), None) => Some(choice(status, STATUSES)?),
        (None, Some(Value::Bool(true))) => None,
        _ => bail!("Choose a destination status or delete the selected tasks."),
    };
    let mut events = Vec::new();
    let mut seen = HashSet::new();
    let mut changed = 0;
    for task in selected_tasks(db, &arg["ids"])? {
        if status.is_some() && task["status"].as_str() == status {
            continue;
        }
        changed += 1;
        let op = match status {
            None => Operation::Delete,
            Some("done") => Operation::Complete,
            Some(status) => {
                let cancelled = status == "cancelled";
                if !cancelled {
                    retract_successor(db, &task, source, &mut events)?;
                }
                let patch = json!({"status":status,"completedAt":null,"cancelledAt":cancelled.then(now),"skippedAt":null});
                let action = if cancelled { "cancel" } else { "move" };
                events.push(change(db, &task, &patch, action, source)?.1);
                continue;
            }
        };
        visit(
            db,
            &task,
            op,
            Children::Selected,
            source,
            &mut seen,
            &mut events,
        )?;
    }
    // One undo also restores detached children and removes generated recurrence instances.
    history::push(db, source, &events)?;
    Ok(json!({"changed":changed}))
}

fn reorder(db: &Connection, arg: &Value, source: Source) -> Result<Value> {
    let ids = arg
        .as_array()
        .ok_or_else(|| anyhow!("Expected task IDs."))?;
    ensure!(
        (1..=500).contains(&ids.len()),
        "Expected 1 to 500 task IDs."
    );
    let mut seen = HashSet::new();
    for (position, v) in ids.iter().enumerate() {
        let id = identifier(v)?;
        ensure!(
            seen.insert(id),
            "Task reorder payload contains duplicate task IDs."
        );
        let task = get(db, id)?;
        if task["order"] != json!(position) {
            change(db, &task, &json!({"order":position}), "move", source)?;
        }
    }
    Ok(Value::Null)
}

pub(super) fn command(
    db: &Connection,
    channel: &str,
    arg: &Value,
    source: Source,
) -> Result<Value> {
    match channel {
        "task:get" => get(db, identifier(arg)?),
        "task:list" => Ok(json!(list(db, arg)?)),
        "task:create" => {
            if source == Source::User {
                if let Some(offset) = default_offset(db, arg, &Value::Null)? {
                    let mut input = arg.clone();
                    input["reminderOffset"] = offset;
                    return create(db, &input, source, &id());
                }
            }
            create(db, arg, source, &id())
        }
        "task:update" => update(db, arg, source),
        "task:add-reminder-rule" | "task:remove-reminder-rule" => {
            edit_reminder_rule(db, channel, arg, source)
        }
        "task:bulk-change" => bulk_change(db, arg, source),
        "task:trash" => trash::list(db),
        "task:restore" => trash::restore(db, arg, source),
        "task:delete" => change_tree(db, arg, Operation::Delete, source),
        "task:skip" => skip(db, arg, source),
        "task:series" => series(db, arg),
        "task:complete" => change_tree(db, arg, Operation::Complete, source),
        "task:get-statuses" => config(db),
        "task:set-statuses" => {
            let mut result = json!({});
            for key in ["enabled", "order"] {
                let items = arg[key]
                    .as_array()
                    .ok_or_else(|| anyhow!("Expected status list."))?;
                for v in items {
                    choice(v, STATUSES)?;
                }
                result[key] = json!(items);
            }
            put_setting(db, "task_statuses", &result.to_string())?;
            Ok(result)
        }
        "task:get-tags" => {
            let mut counts = BTreeMap::new();
            for row in rows(db, "SELECT tags FROM tasks WHERE deleted_at IS NULL", [])? {
                for tag in tags(&row["tags"]) {
                    *counts.entry(tag).or_insert(0_u32) += 1;
                }
            }
            let mut counts: Vec<_> = counts.into_iter().collect();
            counts.sort_by(|(a, n), (b, m)| m.cmp(n).then(a.cmp(b)));
            Ok(json!(counts
                .into_iter()
                .map(|(tag, count)| json!({"tag":tag,"count":count}))
                .collect::<Vec<_>>()))
        }
        "task:reorder" => reorder(db, arg, source),
        "task:toggle-today" | "task:cancel" | "task:reopen" => {
            let task_id = if channel == "task:reopen" && arg.is_object() {
                &arg["id"]
            } else {
                arg
            };
            let task = get(db, identifier(task_id)?)?;
            let (action, mut patch) = match channel {
                "task:cancel" => ("cancel", json!({"status":"cancelled","cancelledAt":now()})),
                "task:reopen" => {
                    let conf = config(db)?;
                    let status = conf["enabled"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .find(|s| !matches!(*s, "inbox" | "done" | "cancelled"))
                        .unwrap_or("active");
                    (
                        "update",
                        json!({"status":status,"completedAt":null,"cancelledAt":null}),
                    )
                }
                _ => (
                    "update",
                    json!({"today":!task["today"].as_bool().unwrap_or(false)}),
                ),
            };
            let mut events = Vec::new();
            if channel == "task:reopen" {
                if !terminal(&task) {
                    return Ok(task);
                }
                let standalone = match arg.get("standalone") {
                    None => false,
                    Some(v) => v
                        .as_bool()
                        .ok_or_else(|| anyhow!("Expected boolean standalone."))?,
                };
                patch["skippedAt"] = Value::Null;
                if standalone {
                    for key in [
                        "recurrence",
                        "recurrenceSourceId",
                        "recurrenceZone",
                        "recurrencePreviousId",
                        "recurrenceSlot",
                    ] {
                        patch[key] = Value::Null;
                    }
                } else {
                    retract_successor(db, &task, source, &mut events)?;
                }
            }
            let (after, event) = change(db, &task, &patch, action, source)?;
            events.push(event);
            history::push(db, source, &events)?;
            Ok(after)
        }
        "task:undo-last-user-action" | "task:redo-last-user-action" => {
            history::user_history(db, channel)
        }
        "task:undo-last-ai-action" | "task:undo-event" if source == Source::Ai => {
            history::ai_history(db, arg, source)
        }
        _ => bail!("Unknown task command: {channel}"),
    }
}
