use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::digest::{digest, SHA256};
use std::{collections::HashMap, path::Path};

#[path = "board_review.rs"]
mod board_review;

const UNDO_STATE: &str = "tasks.undo_state";

fn anchor(db: &Connection, key: &str) -> Result<String> {
    ensure!(
        !key.trim().is_empty() && key.len() <= 256,
        "Invalid request ID"
    );
    db.execute(
        "INSERT OR IGNORE INTO cli_receipts(request_id,anchor) VALUES (?,?)",
        params![key, now()],
    )?;
    Ok(db.query_row(
        "SELECT anchor FROM cli_receipts WHERE request_id=?",
        [key],
        |r| r.get(0),
    )?)
}

fn request_clock(db: &Connection, arg: &Value) -> Result<Value> {
    let key = identifier(if arg.is_string() { arg } else { &arg["id"] })?;
    let mut stamp = anchor(db, key)?;
    if arg.is_string() {
        // Older clients expect an RFC 3339 instant even for a key opened by a newer client.
        return Ok(json!(stamp.split('[').next()));
    }
    let zone = identifier(&arg["zone"])?;
    ensure!(
        zone.len() <= 255 && !zone.contains(['[', ']']),
        "Invalid time zone"
    );
    if !stamp.contains('[') {
        // Uncommitted keys can adopt their first caller's zone. Committed legacy keys retain their format.
        let zoned = format!("{stamp}[{zone}]");
        if db.execute(
            "UPDATE cli_receipts SET anchor=? WHERE request_id=? AND digest IS NULL",
            params![zoned, key],
        )? == 1
        {
            stamp = zoned;
        }
    }
    let (instant, original_zone) = stamp
        .trim_end_matches(']')
        .split_once('[')
        .unwrap_or((&stamp, zone));
    Ok(json!({"instant":instant, "zone":original_zone, "legacy": !stamp.contains('[')}))
}

// The caller's transaction owns both task events and the history checkpoint.
pub(crate) struct UserActionGroup {
    history: Option<String>,
    last_row: i64,
}

impl UserActionGroup {
    pub(crate) fn start(db: &Connection) -> Result<Self> {
        ensure!(!db.is_autocommit(), "Task groups require a transaction");
        Ok(Self {
            history: setting(db, UNDO_STATE)?,
            last_row: db.query_row("SELECT coalesce(max(rowid),0) FROM task_events", [], |r| {
                r.get(0)
            })?,
        })
    }

    pub(crate) fn finish(self, db: &Connection) -> Result<()> {
        // Individual commands already wrote their snapshots. Replace their Undo entries with one group.
        if let Some(state) = self.history {
            put_setting(db, UNDO_STATE, &state)?;
        } else {
            db.execute("DELETE FROM settings WHERE key=?", [UNDO_STATE])?;
        }
        let mut statement = db
            .prepare("SELECT id FROM task_events WHERE rowid>? AND source='user' ORDER BY rowid")?;
        let events = statement
            .query_map([self.last_row], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        history::push(db, Source::User, &events)
    }
}

fn revision(db: &Connection, task: &Value) -> Result<String> {
    // The event distinguishes Undo/Redo cycles. The snapshot also covers unaudited legacy and maintenance edits.
    let mut statement = db
        .prepare_cached("SELECT id FROM task_events WHERE task_id=? ORDER BY rowid DESC LIMIT 1")?;
    let event: Option<String> = statement
        .query_row([identifier(&task["id"])?], |row| row.get(0))
        .optional()?;
    Ok(STANDARD.encode(digest(&SHA256, &serde_json::to_vec(&(event, task))?).as_ref()))
}

fn tree_revision(db: &Connection, task_id: &str) -> Result<String> {
    // Cascades affect descendants even when only their parent appears on the command line.
    let mut statement = db.prepare("WITH RECURSIVE tree(id) AS (
        SELECT ?1 UNION SELECT t.id FROM tasks t JOIN tree ON t.parent_id=tree.id WHERE t.deleted_at IS NULL
    ) SELECT id FROM tree ORDER BY id")?;
    let ids = statement.query_map([task_id], |r| r.get::<_, String>(0))?;
    let mut versions = Vec::new();
    for id in ids {
        versions.push(revision(db, &tasks::get(db, &id?)?)?);
    }
    Ok(STANDARD.encode(digest(&SHA256, &serde_json::to_vec(&versions)?).as_ref()))
}

fn check_version(db: &Connection, id: &str, expected: &Value) -> Result<()> {
    ensure!(
        revision(db, &tasks::get(db, id)?)? == identifier(expected)?,
        "Task revision changed; read the task again"
    );
    Ok(())
}

fn guard_task(db: &Connection, arg: &Value) -> Result<()> {
    if let Some(expected) = arg.get("ifRevision") {
        let id = identifier(&arg["id"])?;
        if arg["cascade"] == true || arg["completeChildren"] == true {
            ensure!(
                tree_revision(db, id)? == identifier(expected)?,
                "Cascade revision changed; read task get and use treeRevision"
            );
        } else {
            check_version(db, id, expected)?;
        }
    }
    if let Some(expected) = arg.get("ifRevisions") {
        let ids = arg["ids"]
            .as_array()
            .ok_or_else(|| anyhow!("Expected task IDs."))?;
        let versions = expected
            .as_object()
            .ok_or_else(|| anyhow!("Expected revisions by task ID."))?;
        ensure!(
            versions.len() == ids.len(),
            "Supply one revision for every selected task."
        );
        for id in ids {
            let id = identifier(id)?;
            check_version(
                db,
                id,
                versions
                    .get(id)
                    .ok_or_else(|| anyhow!("Missing revision for {id}"))?,
            )?;
        }
    }
    Ok(())
}

fn cli_task(db: &Connection, channel: &str, arg: &Value) -> Result<Value> {
    // Guards run under the same savepoint as the write, after any idempotent replay.
    if matches!(
        channel,
        "task:update"
            | "task:delete"
            | "task:bulk-change"
            | "task:complete"
            | "task:add-reminder-rule"
            | "task:remove-reminder-rule"
    ) {
        guard_task(db, arg)?;
    }
    if matches!(
        channel,
        "task:undo-last-user-action" | "task:redo-last-user-action"
    ) {
        if let Some(expected) = arg.get("ifAction") {
            let key = if channel == "task:undo-last-user-action" {
                "undo"
            } else {
                "redo"
            };
            ensure!(
                history::heads(db)?[key].as_str() == Some(identifier(expected)?),
                "History head changed; read the current history head"
            );
        }
    }
    let mut value = tasks::command(db, channel, arg, Source::User)?;
    let records = match channel {
        "task:list" => value.as_array_mut().map(Vec::as_mut_slice),
        "task:series" => value
            .get_mut("items")
            .and_then(Value::as_array_mut)
            .map(Vec::as_mut_slice),
        "task:get" | "task:create" | "task:update" | "task:complete" | "task:reopen"
        | "task:skip" | "task:add-reminder-rule" | "task:remove-reminder-rule"
            if value.is_object() =>
        {
            Some(std::slice::from_mut(&mut value))
        }
        _ => None,
    };
    for record in records.into_iter().flatten() {
        record["revision"] = json!(revision(db, record)?);
    }
    if channel == "task:get" {
        value["treeRevision"] = json!(tree_revision(db, identifier(&value["id"])?)?);
    }
    Ok(value)
}

fn batch(db: &Connection, items: &Value) -> Result<Value> {
    let items = items
        .as_array()
        .ok_or_else(|| anyhow!("Expected an array of task operations"))?;
    ensure!(
        !items.is_empty() && items.len() <= 500,
        "Expected 1 to 500 task operations"
    );
    let group = UserActionGroup::start(db)?;
    let mut refs: HashMap<String, Value> = HashMap::new();
    let mut result = Vec::new();
    for item in items {
        let mut fields = item
            .as_object()
            .cloned()
            .ok_or_else(|| anyhow!("Expected a task object"))?;
        let op = fields.remove("op").ok_or_else(|| anyhow!("Expected op"))?;
        let reference = fields.remove("ref");
        if let Some(reference) = reference.as_ref() {
            ensure!(op == "add", "Only new tasks may declare a batch ref");
            let name = identifier(reference)?;
            ensure!(!refs.contains_key(name), "Duplicate batch ref: {name}");
        }
        if op == "move" {
            ensure!(fields.keys().all(|key| matches!(key.as_str(), "id" | "status" | "ifRevision")),
                "Batch move accepts id, status and ifRevision");
            let id = identifier(&item["id"])?;
            guard_task(db, item)?;
            cli_task(db, "task:bulk-change", &json!({"ids":[id], "status":item["status"]}))?;
            result.push(cli_task(db, "task:get", &item["id"])?);
            continue;
        }
        if let Some(reference) = fields.remove("parentRef") {
            ensure!(
                !fields.contains_key("parentId"),
                "Specify either parentId or parentRef"
            );
            let name = identifier(&reference)?;
            let id = refs
                .get(name)
                .ok_or_else(|| anyhow!("Unknown parentRef: {name}; declare the parent first"))?;
            fields.insert("parentId".into(), id.clone());
        }
        let command = match string(&op)? {
            "add" => {
                ensure!(
                    !fields.contains_key("id"),
                    "Cannot supply an ID on creation"
                );
                ensure!(
                    !fields.contains_key("ifRevision"),
                    "Only updates may require a revision"
                );
                "task:create"
            }
            "update" => {
                ensure!(
                    !fields.contains_key("status"),
                    "Use task move to change status"
                );
                "task:update"
            }
            _ => bail!("Unknown batch operation"),
        };
        ensure!(
            fields.keys().all(|k| matches!(
                k.as_str(),
                "id" | "title"
                    | "ifRevision"
                    | "body"
                    | "today"
                    | "status"
                    | "tags"
                    | "priority"
                    | "dueDate"
                    | "plannedDate"
                    | "parentId"
                    | "recurrence"
                    | "recurrenceZone"
                    | "reminderOffset"
                    | "reminderRules"
                    | "reminderTimes"
                    | "reminderIntervalMinutes"
                    | "reminderIntervalWindow"
                    | "reminderPausedUntil"
            )),
            "Unknown batch task field"
        );
        let record = cli_task(db, command, &Value::Object(fields))?;
        if let Some(reference) = reference {
            refs.insert(identifier(&reference)?.to_owned(), record["id"].clone());
        }
        result.push(record);
    }
    group.finish(db)?;
    Ok(json!(result))
}

pub(crate) fn dispatch(
    db: &mut Connection,
    dir: &Path,
    channel: &str,
    args: &[Value],
    key: Option<&str>,
) -> Result<Value> {
    let arg = args.first().unwrap_or(&Value::Null);
    let tx = db.savepoint()?;
    if channel == "cli:batch-preview" {
        // Use the real validation, triggers and revision checks, then discard the whole savepoint.
        let tasks = batch(&tx, arg)?;
        tx.finish()?;
        return Ok(json!({"committed":false,"tasks":tasks}));
    }
    if channel == "cli:anchor" {
        let clock = request_clock(&tx, arg)?;
        tx.commit()?;
        return Ok(clock);
    }
    // Canonical JSON binds a retry to precisely one operation, including uploaded contents.
    let fingerprint = if let Some(key) = key {
        anchor(&tx, key)?;
        let fingerprint =
            STANDARD.encode(digest(&SHA256, &serde_json::to_vec(&(channel, args))?).as_ref());
        let stored: (Option<String>, Option<String>) = tx.query_row(
            "SELECT digest,result FROM cli_receipts WHERE request_id=?",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if let Some(prior) = stored.0 {
            ensure!(
                prior == fingerprint,
                "Request ID already used for a different operation"
            );
            return Ok(serde_json::from_str(
                &stored.1.ok_or_else(|| anyhow!("This operation was discarded by a profile restore; inspect the current record before issuing a new request"))?,
            )?);
        }
        Some(fingerprint)
    } else {
        None
    };
    let mut created = Vec::new();
    let result = (|| -> Result<Value> {
        let value = match channel {
            ch if ch.starts_with("review:") => board_review::command(&tx,ch,arg)?,
            "cli:batch" => batch(&tx,arg)?,
            "cli:capture-save" => capture_sources::save(&tx,string(&arg["text"])?)?,
            "cli:capture-list" => capture_sources::list(&tx,arg["cursor"].as_i64())?,
            "cli:capture-forget" => json!({"removed":capture_sources::forget(&tx,identifier(&arg["id"])?)?}),
            "cli:capture-get" => capture_sources::get(&tx,identifier(&arg["id"])?)?,
            "cli:capture-apply" | "cli:capture-link" => {
                let source = identifier(&arg["id"])?;
                let ids: Vec<String> = if channel == "cli:capture-apply" {
                    // A second agent must see the first result before applying another batch to the same source.
                    ensure!(capture_sources::get(&tx,source)?["tasks"] == json!([]), "Source already has linked tasks");
                    let result = batch(&tx,&arg["operations"])?;
                    result.as_array().unwrap().iter().map(|t| string(&t["id"]).map(str::to_owned)).collect::<Result<_>>()?
                } else {
                    let ids: Vec<String> = serde_json::from_value(arg["taskIds"].clone())?;
                    ensure!(!ids.is_empty(), "Select at least one task");
                    ids
                };
                capture_sources::link(&tx,source,&ids)?;
                json!({"id":source,"taskIds":ids})
            }
            "cli:board-schedule" => json!(board_schedule::read(&tx)?),
            "cli:set-board-schedule" => board_schedule::update(&tx,arg)?,
            "cli:history-head" => history::heads(&tx)?,
            "cli:history" => json!(rows(&tx,"SELECT id,task_id,action,source,created_at,action_group FROM task_events WHERE (?1 IS NULL OR task_id=?1) ORDER BY rowid DESC LIMIT ?2",params![arg["id"].as_str(),limit(arg.get("limit"),50,500)? as i64])?),
            "cli:attachment-add" => {
                let task = arg["taskId"].as_str();
                let note = arg["noteId"].as_str();
                ensure!(task.is_some() != note.is_some(),"Specify one task or note");
                let stored = crate::files::save_cli_upload(&tx,dir,arg,task,&mut created)?;
                if let Some(note) = note { notes::attach(&tx,note,arg,&stored)? } else { stored }
            }
            "cli:attachment-list-note" | "cli:attachment-remove-note" => notes::note_files(&tx,channel,arg)?,
            "cli:attachment-remove-task" => {
                let deleted = tx.execute("DELETE FROM attachments WHERE id=?", [identifier(&arg["id"])?])?;
                ensure!(deleted == 1, "Attachment not found");
                json!({"removed":true})
            }
            c if c.starts_with("task:") => cli_task(&tx,c,arg)?,
            c if c.starts_with("notes:") => {
                let value = notes::command(&tx,c,args)?;
                ensure!(!value.is_null(), "Note not found");
                value
            }
            "search:query" => search::command(&tx, channel, arg, Source::User)?,
            _ => bail!("Unsupported CLI operation"),
        };
        if let (Some(key), Some(fingerprint)) = (key, fingerprint) {
            tx.execute(
                "UPDATE cli_receipts SET digest=?,result=? WHERE request_id=?",
                params![fingerprint, serde_json::to_string(&value)?, key],
            )?;
        }
        tx.commit()?;
        Ok(value)
    })();
    if result.is_err() {
        for path in created {
            let _ = std::fs::remove_file(path);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn rule_edits_merge_and_guard_replays() {
        let temp = tempdir().unwrap();
        let profile = crate::Profile::open(temp.path().to_path_buf()).unwrap();
        let mut db = profile.connection().unwrap();
        let mut call = |op: &str, arg: Value, key: Option<&str>| {
            dispatch(&mut db, &profile.dir, op, &[arg], key)
        };
        let weekly = json!({"kind":"weekly","weekdays":[1,5],"time":"09:00"});
        let equivalent = json!({"kind":"weekly","weekdays":[5,1,1],"time":"09:00"});
        let task = call(
            "task:create",
            json!({"title":"call","reminderIntervalMinutes":40,
            "reminderRules":[weekly],"plannedDate":"2030-01-10T09:30"}),
            None,
        )
        .unwrap();
        let input =
            json!({"id":task["id"],"ifRevision":task["revision"],"rule":{"kind":"planned"}});
        let added = call("task:add-reminder-rule", input.clone(), Some("add")).unwrap();
        assert_eq!(added["reminderRules"], json!([{"kind":"planned"},weekly]));
        assert_eq!(added["reminderIntervalMinutes"], 40);
        assert_ne!(added["revision"], task["revision"]);
        assert_eq!(
            call("task:add-reminder-rule", input.clone(), Some("add")).unwrap(),
            added
        );
        assert!(call("task:add-reminder-rule", input, None).is_err());
        let again = json!({"id":task["id"],"rule":equivalent});
        assert_eq!(
            call("task:add-reminder-rule", again.clone(), None).unwrap(),
            added
        );
        let removed = call("task:remove-reminder-rule", again.clone(), None).unwrap();
        assert_eq!(removed["reminderRules"], json!([{"kind":"planned"}]));
        assert_eq!(removed["reminderIntervalMinutes"], 40);
        assert_eq!(
            call("task:remove-reminder-rule", again, None).unwrap(),
            removed
        );
        call(
            "task:update",
            json!({"id":task["id"],"plannedDate":null}),
            None,
        )
        .unwrap();
        let other = json!({"id":task["id"],"rule":{"kind":"daily","time":"19:30"}});
        let dormant = call("task:add-reminder-rule", other, None).unwrap();
        assert_eq!(
            dormant["reminderRules"],
            json!([{"kind":"planned"},{"kind":"daily","time":"19:30"}])
        );
        let unplanned = call("task:create", json!({"title":"no plan"}), None).unwrap();
        assert!(call(
            "task:add-reminder-rule",
            json!({"id":unplanned["id"],"rule":{"kind":"planned"}}),
            None
        )
        .is_err());
    }

    #[test]
    fn board_schedule_preserves_legacy_and_partial_edits() {
        let temp = tempdir().unwrap();
        let profile = crate::Profile::open(temp.path().to_path_buf()).unwrap();
        let mut db = profile.connection().unwrap();
        super::super::dispatch(
            &mut db,
            "settings:set",
            &[json!(DAILY_REMINDERS), json!(r#"["14:00","09:00"]"#)],
        )
        .unwrap();
        let mut call = |op: &str, patch| dispatch(&mut db, &profile.dir, op, &[patch], None);
        assert_eq!(
            call("cli:board-schedule", Value::Null).unwrap(),
            json!({"weekdays":[1,2,3,4,5,6,7],"times":["09:00","14:00"]})
        );
        let set = call("cli:set-board-schedule", json!({"weekdays":[5,1,5]})).unwrap();
        assert_eq!(set, json!({"weekdays":[1,5],"times":["09:00","14:00"]}));
        assert!(call(
            "cli:set-board-schedule",
            json!({"weekdays":[4],"times":["29:30"]})
        )
        .is_err());
        assert!(call("cli:set-board-schedule", json!({"weekdays":[0]})).is_err());
        assert_eq!(call("cli:board-schedule", Value::Null).unwrap(), set);
        assert_eq!(
            call("cli:set-board-schedule", json!({"times":[]})).unwrap(),
            json!({"weekdays":[1,5],"times":[]})
        );
    }

    #[test]
    fn atomic_batch_retries_and_history() {
        let temp = tempdir().unwrap();
        let profile = crate::Profile::open(temp.path().to_path_buf()).unwrap();
        let mut db = profile.connection().unwrap();
        let mut call = |channel: &str, arg: Value, key: Option<&str>| {
            dispatch(&mut db, &profile.dir, channel, &[arg], key)
        };
        let anchor = call("cli:anchor", json!("group"), None).unwrap();
        assert_eq!(call("cli:anchor", json!("group"), None).unwrap(), anchor);
        let group = json!([{"op":"add","title":"A"},{"op":"add","title":"B"}]);
        let preview = call("cli:batch-preview", group.clone(), None).unwrap();
        assert_eq!(preview["tasks"].as_array().unwrap().len(), 2);
        assert_eq!(call("task:list", json!({}), None).unwrap(), json!([]));
        assert_eq!(
            call("cli:history-head", json!({}), None).unwrap()["undo"],
            Value::Null
        );
        let result = call("cli:batch", group.clone(), Some("group")).unwrap();
        assert_eq!(call("cli:batch", group, Some("group")).unwrap(), result);
        let move_task = json!([{"op":"move","id":result[0]["id"],"status":"waiting","ifRevision":result[0]["revision"]}]);
        let moved = call("cli:batch-preview", move_task, None).unwrap();
        assert_eq!(moved["tasks"][0]["status"], "waiting");
        assert_eq!(call("task:get", result[0]["id"].clone(), None).unwrap()["revision"], result[0]["revision"]);

        assert!(call(
            "cli:batch",
            json!([{"op":"add","title":"different"}]),
            Some("group")
        )
        .is_err());
        let rollback = json!([{"op":"add","title":"C"},{"op":"update","id":"missing","title":"D"}]);
        assert!(call("cli:batch", rollback, Some("failed")).is_err());
        assert_eq!(
            call("cli:history", json!({}), None)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        call("task:undo-last-user-action", Value::Null, Some("undo")).unwrap();
        assert_eq!(call("task:list", json!({}), None).unwrap(), json!([]));
        call("task:redo-last-user-action", Value::Null, None).unwrap();
        assert_eq!(
            call("task:list", json!({}), None)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn replay_keeps_original_zone() {
        let temp = tempdir().unwrap();
        let profile = crate::Profile::open(temp.path().to_path_buf()).unwrap();
        let mut db = profile.connection().unwrap();
        let mut call =
            |c: &str, a: Value, k: Option<&str>| dispatch(&mut db, &profile.dir, c, &[a], k);
        let first = call(
            "cli:anchor",
            json!({"id":"trip","zone":"America/New_York"}),
            None,
        )
        .unwrap();
        let retry = call(
            "cli:anchor",
            json!({"id":"trip","zone":"Europe/Moscow"}),
            None,
        )
        .unwrap();
        assert_eq!(retry, first);
        assert_eq!(first["legacy"], false);
        assert_eq!(
            call("cli:anchor", json!("trip"), None).unwrap(),
            first["instant"]
        );
        let previous = call("cli:anchor", json!("old"), None).unwrap();
        call(
            "task:create",
            json!({"title":"Old CLI","dueDate":"2042-06-07T10:00"}),
            Some("old"),
        )
        .unwrap();
        let retry = call(
            "cli:anchor",
            json!({"id":"old","zone":"Europe/Moscow"}),
            None,
        )
        .unwrap();
        assert_eq!(retry["instant"], previous);
        assert_eq!(retry["legacy"], true);
    }

    #[test]
    fn guarded_task_edits_and_replay() {
        let temp = tempdir().unwrap();
        let profile = crate::Profile::open(temp.path().to_path_buf()).unwrap();
        let mut db = profile.connection().unwrap();
        let created = dispatch(
            &mut db,
            &profile.dir,
            "task:create",
            &[json!({"title":"Review"})],
            None,
        )
        .unwrap();
        let id = created["id"].clone();
        let listed = dispatch(&mut db, &profile.dir, "task:list", &[], None).unwrap();
        assert_eq!(listed[0]["revision"], created["revision"]);
        let edit = json!({"id":id,"ifRevision":created["revision"],"body":"One"});
        let saved = dispatch(
            &mut db,
            &profile.dir,
            "task:update",
            std::slice::from_ref(&edit),
            Some("accepted"),
        )
        .unwrap();
        assert_ne!(saved["revision"], created["revision"]);
        // A GUI change happens between the original request and the transport retry.
        super::super::dispatch(&mut db, "task:update", &[json!({"id":id,"body":"Two"})]).unwrap();
        assert_eq!(
            saved,
            dispatch(
                &mut db,
                &profile.dir,
                "task:update",
                std::slice::from_ref(&edit),
                Some("accepted")
            )
            .unwrap()
        );
        assert!(dispatch(&mut db, &profile.dir, "task:update", &[edit], Some("stale")).is_err());
        let latest = dispatch(
            &mut db,
            &profile.dir,
            "task:get",
            std::slice::from_ref(&id),
            None,
        )
        .unwrap();
        assert_eq!(latest["body"], "Two");
        assert_ne!(latest["revision"], saved["revision"]);
        // Older profile rows and startup maintenance can change without audit events.
        db.execute(
            "UPDATE tasks SET today=1 WHERE id=?",
            [id.as_str().unwrap()],
        )
        .unwrap();
        assert!(dispatch(
            &mut db,
            &profile.dir,
            "task:update",
            &[json!({"id":id,"ifRevision":latest["revision"],"today":false})],
            None
        )
        .is_err());
    }

    #[test]
    fn batch_refs_and_undo_guard() {
        let temp = tempdir().unwrap();
        let profile = crate::Profile::open(temp.path().to_path_buf()).unwrap();
        let mut db = profile.connection().unwrap();
        let mut call =
            |c: &str, a: Value, k: Option<&str>| dispatch(&mut db, &profile.dir, c, &[a], k);
        assert!(call("cli:history-head", Value::Null, None).unwrap()["undo"].is_null());
        for rows in [
            json!([{"op":"add","ref":"p","title":"A"},{"op":"add","ref":"p","title":"B"}]),
            json!([{"op":"add","parentRef":"p","title":"B"},{"op":"add","ref":"p","title":"A"}]),
            json!([{"op":"add","ref":"p","title":"A"},{"op":"add","parentRef":"p","parentId":"x","title":"B"}]),
        ] {
            assert!(call("cli:batch", rows, None).is_err());
        }
        assert_eq!(call("task:list", Value::Null, None).unwrap(), json!([]));
        let project =
            json!([{"op":"add","ref":"p","title":"A"},{"op":"add","parentRef":"p","title":"B"}]);
        let result = call("cli:batch", project.clone(), Some("project")).unwrap();
        assert_eq!(result, call("cli:batch", project, Some("project")).unwrap());
        assert_eq!(result[0]["id"], result[1]["parentId"]);
        let head = call("cli:history-head", Value::Null, None).unwrap()["undo"].clone();
        let events = call("cli:history", json!({}), None).unwrap();
        assert!(events
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["actionGroup"] == head));
        let child = result[1]["id"].clone();
        let edit = json!([{"op":"add","title":"Rollback"},{"op":"update","id":child,"ifRevision":"stale","title":"Failed"}]);
        assert!(call("cli:batch", edit, None).is_err());
        assert_eq!(
            call("task:list", Value::Null, None)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let edit = json!([{"op":"update","id":child,"ifRevision":result[1]["revision"],"title":"Changed"}]);
        call("cli:batch", edit, None).unwrap();
        assert!(call("task:undo-last-user-action", json!({"ifAction":head}), None).is_err());
        call("task:undo-last-user-action", Value::Null, None).unwrap();
        let undo = json!({"ifAction":head});
        let response = call(
            "task:undo-last-user-action",
            undo.clone(),
            Some("undo-project"),
        )
        .unwrap();
        assert_eq!(
            call("task:undo-last-user-action", undo, Some("undo-project")).unwrap(),
            response
        );
        assert_eq!(call("task:list", Value::Null, None).unwrap(), json!([]));
        assert_eq!(
            call("cli:history-head", Value::Null, None).unwrap()["redo"],
            head
        );
        call("task:redo-last-user-action", json!({"ifAction":head}), None).unwrap();
        assert_eq!(
            call("task:get", child, None).unwrap()["parentId"],
            result[0]["id"]
        );
    }

    #[test]
    fn note_attachment_and_literal_append() {
        let temp = tempdir().unwrap();
        let profile = crate::Profile::open(temp.path().to_path_buf()).unwrap();
        let mut db = profile.connection().unwrap();
        let mut call =
            |c: &str, a: Vec<Value>, k: Option<&str>| dispatch(&mut db, &profile.dir, c, &a, k);
        let note = call("notes:create", vec![json!("Heading")], None).unwrap()["id"].clone();
        let upload = json!({"filename":"report.txt","data":"YWJj","noteId":note});
        let file = call("cli:attachment-add", vec![upload.clone()], Some("file")).unwrap();
        assert_eq!(
            file,
            call("cli:attachment-add", vec![upload], Some("file")).unwrap()
        );
        call(
            "notes:append-text",
            vec![note.clone(), json!("literal []")],
            None,
        )
        .unwrap();
        let text = call("notes:read-markdown", vec![note.clone()], None).unwrap();
        assert!(text["markdown"]
            .as_str()
            .unwrap()
            .contains("[report.txt](untask-file://"));
        assert!(text["markdown"].as_str().unwrap().ends_with("literal []"));
        let files = call(
            "cli:attachment-list-note",
            vec![json!({"noteId":note})],
            None,
        )
        .unwrap();
        assert_eq!(files, json!([file]));
        call(
            "cli:attachment-remove-note",
            vec![json!({"noteId":note,"id":file["id"]})],
            None,
        )
        .unwrap();
        let text = call("notes:read-markdown", vec![note], None).unwrap();
        assert_eq!(text["markdown"], "Heading\nliteral []");
    }
}
