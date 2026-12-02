use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const STATE_KEY: &str = "tasks.undo_state";
const MAX_ACTIONS: usize = 20;

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct History {
    stack: Vec<String>,
    redo_stack: Vec<String>,
    cascade_groups: BTreeMap<String, Vec<String>>,
    cascade_redo_groups: BTreeMap<String, Vec<String>>,
}

fn load(db: &Connection) -> Result<History> {
    Ok(setting(db, STATE_KEY)?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default())
}

pub(super) fn heads(db: &Connection) -> Result<Value> {
    let state = load(db)?;
    Ok(json!({"undo":state.stack.first(), "redo":state.redo_stack.first()}))
}

pub(super) fn log(
    db: &Connection,
    action: &str,
    source: Source,
    before: &Value,
    after: &Value,
) -> Result<String> {
    let event = id();
    let task = before["id"]
        .as_str()
        .or_else(|| after["id"].as_str())
        .ok_or_else(|| anyhow!("Missing task ID."))?;
    let encode = |v: &Value| {
        if v.is_null() {
            None
        } else {
            // Untask's audit table stores task snapshots with JSON-encoded tags.
            let mut snapshot = v.clone();
            snapshot["tags"] = json!(json!(tasks::tags(&v["tags"])).to_string());
            Some(snapshot.to_string())
        }
    };
    db.execute("INSERT INTO task_events(id,task_id,action,before,after,source,created_at) VALUES (?,?,?,?,?,?,?)",
        params![event,task,action,encode(before),encode(after),source.name(),now()])?;
    Ok(event)
}

pub(super) fn push(db: &Connection, source: Source, events: &[String]) -> Result<()> {
    if source == Source::Ai && events.len() > 1 {
        db.execute(
            "UPDATE task_events SET action_group=?1 WHERE id IN (SELECT value FROM json_each(?2))",
            params![events[0], serde_json::to_string(events)?],
        )?;
    }
    if !matches!(source, Source::User | Source::Apple) || events.is_empty() {
        return Ok(());
    }
    let mut state = load(db)?;
    let parent = events.last().unwrap().clone();
    if events.len() > 1 {
        // The audit result names the same group as the user-visible undo head.
        db.execute(
            "UPDATE task_events SET action_group=?1 WHERE id IN (SELECT value FROM json_each(?2))",
            params![parent, serde_json::to_string(events)?],
        )?;
        state.cascade_groups.insert(
            parent.clone(),
            events[..events.len() - 1].iter().rev().cloned().collect(),
        );
    }
    state.stack.insert(0, parent);
    for evicted in state.stack.drain(MAX_ACTIONS.min(state.stack.len())..) {
        state.cascade_groups.remove(&evicted);
    }
    state.redo_stack.clear();
    state.cascade_redo_groups.clear();
    put_setting(db, STATE_KEY, &serde_json::to_string(&state)?)
}

#[derive(Clone, Copy, PartialEq)]
enum Direction {
    Undo,
    Redo,
}

fn apply(db: &Connection, event_id: &str, dir: Direction, source: Source) -> Result<Value> {
    let event = db
        .query_row("SELECT * FROM task_events WHERE id=?", [event_id], row_json)
        .optional()?
        .ok_or_else(|| anyhow!("Task event not found: {event_id}"))?;
    let task_id = identifier(&event["taskId"])?;
    let action = string(&event["action"])?;
    let current = db
        .query_row("SELECT * FROM tasks WHERE id=?", [task_id], row_json)
        .optional()?
        .unwrap_or_default();
    let mut response = json!({"undone":true,"targetTaskId":task_id,"originalEventId":event_id,"originalAction":action});
    let reverse = dir == Direction::Undo;
    let (applied, restored) = match (action, dir) {
        ("create", Direction::Undo) | ("delete" | "retract", Direction::Redo) => {
            if current.is_null() || !current["deletedAt"].is_null() {
                response["undone"] = json!(false);
                response["reason"] = json!("Task no longer exists.");
                return Ok(response);
            }
            if action == "create" && current["recurrencePreviousId"].is_string() {
                tasks::check_successor(db, task_id)?;
            }
            // Keep attachments and child references available to the inverse operation.
            db.execute(
                "UPDATE tasks SET deleted_at=? WHERE id=?",
                params![now(), task_id],
            )?;
            if action == "delete" {
                trash::mark(db, task_id)?;
            }
            ("delete", Value::Null)
        }
        _ => {
            let snapshot = if reverse {
                &event["before"]
            } else {
                &event["after"]
            };
            let mut snapshot: Value = serde_json::from_str(
                snapshot
                    .as_str()
                    .ok_or_else(|| anyhow!("Missing snapshot for event {event_id}."))?,
            )?;
            let restoring = matches!(
                (action, dir),
                ("delete" | "retract", Direction::Undo) | ("create" | "restore", Direction::Redo)
            );
            // Selective restore may have detached a child. Undo restores its original parent and retention window.
            if action == "restore" && reverse {
                snapshot["deletedAt"] = json!(now());
            }
            let restored = if restoring && action != "restore" && !current.is_null() {
                db.execute("UPDATE tasks SET deleted_at=NULL WHERE id=?", [task_id])?;
                tasks::get(db, task_id)?
            } else {
                tasks::store(db, &snapshot)?
            };
            if action == "restore" && reverse {
                trash::mark(db, task_id)?;
                ("delete", Value::Null)
            } else {
                (if restoring { "create" } else { "update" }, restored)
            }
        }
    };
    let event = log(db, applied, source, &current, &restored)?;
    response["undoEventId"] = json!(event);
    Ok(response)
}

pub(super) fn user_history(db: &Connection, channel: &str) -> Result<Value> {
    let mut state = load(db)?;
    let dir = if channel == "task:undo-last-user-action" {
        Direction::Undo
    } else {
        Direction::Redo
    };
    let (from, to, groups, new_groups) = if dir == Direction::Undo {
        (
            &mut state.stack,
            &mut state.redo_stack,
            &mut state.cascade_groups,
            &mut state.cascade_redo_groups,
        )
    } else {
        (
            &mut state.redo_stack,
            &mut state.stack,
            &mut state.cascade_redo_groups,
            &mut state.cascade_groups,
        )
    };
    let verb = if dir == Direction::Undo {
        "undo"
    } else {
        "redo"
    };
    if from.is_empty() {
        return Ok(
            json!({"ok":true,"undone":false,"message":format!("No user action available to {verb}.")}),
        );
    }
    let event = from.remove(0);
    let children = groups.remove(&event).unwrap_or_default();
    // Undo restores parent first, redo reapplies the original child-first order.
    if dir == Direction::Redo {
        for child in children.iter().rev() {
            apply(db, child, dir, Source::Undo)?;
        }
    }
    let mut result = apply(db, &event, dir, Source::Undo)?;
    if dir == Direction::Undo {
        for child in &children {
            apply(db, child, dir, Source::Undo)?;
        }
    }
    if !children.is_empty() {
        new_groups.insert(event.clone(), children);
    }
    to.insert(0, event);
    put_setting(db, STATE_KEY, &serde_json::to_string(&state)?)?;
    result["ok"] = json!(true);
    result["message"] = if result["undone"] == true {
        json!(if dir == Direction::Undo {
            "Undid action successfully."
        } else {
            "Redid action successfully."
        })
    } else {
        result["reason"].clone()
    };
    if let Some(obj) = result.as_object_mut() {
        obj.remove("reason");
        obj.remove("undoEventId");
    }
    Ok(result)
}

pub(super) fn ai_history(db: &Connection, arg: &Value, source: Source) -> Result<Value> {
    let selected=match arg["eventId"].as_str(){
        Some(id)=>Some(id.to_owned()),
        None=>db.query_row("SELECT id FROM task_events WHERE source='ai' ORDER BY created_at DESC,rowid DESC LIMIT 1",[],|r|r.get(0)).optional()?,
    };
    let Some(event) = selected else {
        return Ok(json!({"undone":false,"reason":"No AI action available to undo."}));
    };
    let mut statement = db.prepare("SELECT id FROM task_events WHERE source='ai' AND
        (id=?1 OR action_group=(SELECT action_group FROM task_events WHERE id=?1)) ORDER BY rowid DESC")?;
    let members = statement
        .query_map([&event], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    ensure!(!members.is_empty(), "AI task event not found.");
    let mut result = Value::Null;
    let mut compensation = Vec::new();
    for member in members {
        let response = apply(db, &member, Direction::Undo, source)?;
        if let Some(id) = response["undoEventId"].as_str() {
            compensation.push(id.to_owned());
        }
        if member == event {
            result = response;
        }
    }
    push(db, source, &compensation)?;
    Ok(result)
}
