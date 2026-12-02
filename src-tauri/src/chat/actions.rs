use super::{atomic, field, now, store, uuid, Result};
use crate::domain;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::sync::OnceLock;

const SLIM: &[&str] = &[
    "get_current_time",
    "create_task",
    "list_tasks",
    "list_notes",
    "update_task",
    "complete_task",
    "emit_chips",
];
static REGISTRY: OnceLock<Vec<Value>> = OnceLock::new();
fn registry() -> &'static [Value] {
    REGISTRY.get_or_init(|| serde_json::from_str(include_str!("tools.json")).expect("tool schemas"))
}
pub(super) fn definitions(local: bool) -> Vec<Value> {
    registry()
        .iter()
        .filter(|t| !local || SLIM.contains(&t["name"].as_str().unwrap_or("")))
        .cloned()
        .collect()
}
pub(super) fn mutation(name: &str) -> bool {
    !matches!(
        name,
        "get_current_time"
            | "list_tasks"
            | "list_notes"
            | "read_note"
            | "emit_chips"
            | "undo_last_action"
    )
}
pub(super) fn pending(db: &Connection) -> Result<Vec<Value>> {
    let raw = store::setting(db, store::PENDING, "[]")?;
    let mut list = serde_json::from_str::<Vec<Value>>(&raw).unwrap_or_default();
    list.retain(|a| {
        a["actionId"].is_string()
            && a["toolName"].is_string()
            && a["input"].is_object()
            && a["lifecycle"] == "pending"
    });
    Ok(list)
}
fn validate(schema: &Value, v: &Value) -> Result<()> {
    if let Some(choices) = schema["enum"].as_array() {
        if !choices.contains(v) {
            return Err("Unsupported tool argument value.".into());
        }
    }
    let valid = |ty: &str| match ty {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        "number" => v.is_number(),
        "integer" => v.as_i64().is_some(),
        _ => false,
    };
    if schema["type"].as_str().is_some_and(|s| !valid(s))
        || schema["type"]
            .as_array()
            .is_some_and(|a| !a.iter().any(|t| t.as_str().is_some_and(valid)))
    {
        return Err("Invalid tool argument type.".into());
    }
    if let Some(obj) = v.as_object() {
        let properties = &schema["properties"];
        if let Some(required) = schema["required"].as_array() {
            for key in required.iter().filter_map(Value::as_str) {
                if !obj.contains_key(key) {
                    return Err(format!("Missing tool argument: {key}").into());
                }
            }
        }
        for (k, item) in obj {
            let rule = properties
                .get(k)
                .ok_or_else(|| format!("Unknown tool argument: {k}"))?;
            validate(rule, item)?;
        }
    }
    if let Some(items) = v.as_array() {
        if items.len() < schema["minItems"].as_u64().unwrap_or(0) as usize
            || items.len() > schema["maxItems"].as_u64().unwrap_or(u64::MAX) as usize
        {
            return Err("Invalid number of tool arguments.".into());
        }
        for item in items {
            validate(&schema["items"], item)?;
        }
    }
    if let Some(s) = v.as_str() {
        let len = s.chars().count() as u64;
        if len < schema["minLength"].as_u64().unwrap_or(0)
            || len > schema["maxLength"].as_u64().unwrap_or(u64::MAX)
        {
            return Err("Invalid tool argument length.".into());
        }
    }
    if let Some(n) = v.as_i64() {
        if n < schema["minimum"].as_i64().unwrap_or(i64::MIN)
            || n > schema["maximum"].as_i64().unwrap_or(i64::MAX)
        {
            return Err("Tool argument outside range.".into());
        }
    }
    Ok(())
}
fn card(name: &str, status: &str, title: &str, detail: &str) -> Value {
    json!({"id":uuid(),"toolName":name,"status":status,"title":title,"detail":detail,"createdAt":now(),"undoable":false})
}
fn ok(message: impl Into<String>, data: Value) -> Value {
    json!({"status":"success","message":message.into(),"data":data})
}
fn dom(db: &mut Connection, channel: &str, args: &[Value]) -> Result<Value> {
    Ok(domain::dispatch_ai(db, channel, args)?)
}
pub(super) fn undo(db: &mut Connection, r: &Value) -> Result<Value> {
    Ok(undo_response(domain::undo_ai(
        db,
        r["taskEventId"].as_str(),
    )?))
}
pub(super) fn undo_response(mut res: Value) -> Value {
    res["ok"] = true.into();
    res["message"] = if res["undone"] == true {
        json!("Undid AI action successfully.")
    } else {
        json!(res["reason"]
            .as_str()
            .unwrap_or("No AI action available to undo."))
    };
    res
}
fn task(db: &mut Connection, id: &str) -> Result<Value> {
    dom(db, "task:get", &[json!(id)])
}
fn list_tasks(db: &mut Connection, r: &Value) -> Result<Value> {
    let tasks = if let Some(id) = r["id"].as_str() {
        let mut t = task(db, id)?;
        t["childCount"] = db
            .query_row(
                "SELECT count(*) FROM tasks WHERE parent_id=?1 AND deleted_at IS NULL",
                [id],
                |row| row.get::<_, i64>(0),
            )?
            .into();
        let mut q =
            db.prepare("SELECT id,original_name,mime_type,size FROM attachments WHERE task_id=?1")?;
        t["attachments"]=json!(q.query_map([id],|row|Ok(json!({"id":row.get::<_,String>(0)?,"originalName":row.get::<_,String>(1)?,"mimeType":row.get::<_,Option<String>>(2)?,"size":row.get::<_,i64>(3)?})))?.collect::<rusqlite::Result<Vec<_>>>()?);
        vec![t]
    } else {
        let mut filter = r.clone();
        if filter.get("limit").is_none() {
            filter["limit"] = 20.into();
        }
        let rows = dom(db, "task:list", &[filter])?;
        let rows = rows.as_array().ok_or("Invalid task list.")?;
        let ids: Vec<_> = rows.iter().filter_map(|t| t["id"].as_str()).collect();
        let mut counts = db.prepare("SELECT task_id,count(*) FROM attachments WHERE task_id IN (SELECT value FROM json_each(?)) GROUP BY task_id")?;
        let counts = counts
            .query_map([json!(ids).to_string()], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()?;
        let mut tasks = Vec::with_capacity(rows.len());
        for t in rows {
            if r["includeTerminal"] != true
                && r["status"].is_null()
                && matches!(t["status"].as_str(), Some("done" | "cancelled"))
            {
                continue;
            }
            let mut item = json!({});
            for key in [
                "id",
                "title",
                "status",
                "priority",
                "tags",
                "dueDate",
                "plannedDate",
                "today",
                "parentId",
            ] {
                item[key] = t[key].clone();
            }
            item["attachmentCount"] = counts.get(field(t, "id")?).copied().unwrap_or(0).into();
            tasks.push(item);
        }
        tasks
    };
    Ok(ok(
        format!("Found {} task(s).", tasks.len()),
        json!({"tasks":tasks}),
    ))
}
fn task_action(db: &mut Connection, name: &str, r: &Value) -> Result<Value> {
    let mut input = r.clone();
    let before = if name == "create_task" {
        Value::Null
    } else {
        task(db, field(r, "id")?)?
    };
    if let Some(flag) = match name {
        "complete_task" => Some("completeChildren"),
        "delete_task" => Some("cascade"),
        _ => None,
    } {
        if input[flag] != true {
            let count:i64=db.query_row("SELECT count(*) FROM tasks WHERE parent_id=? AND deleted_at IS NULL AND coalesce(status,'inbox') NOT IN ('done','cancelled')",[field(r,"id")?],|r|r.get(0))?;
            if count > 0 {
                let detail=format!("This task has {count} active subtask(s). Confirm before retrying with {flag}=true.");
                return Ok(
                    json!({"status":"confirmation_required","message":detail,"actionCard":card(name,"confirmation_required","Confirmation required",&detail)}),
                );
            }
        }
    }
    if name == "update_task" && (r.get("add_tags").is_some() || r.get("remove_tags").is_some()) {
        let mut tags = input["tags"]
            .as_array()
            .or_else(|| before["tags"].as_array())
            .cloned()
            .unwrap_or_default();
        let normalize = |s: &str| s.trim().trim_start_matches('#').to_lowercase();
        for action in ["add_tags", "remove_tags"] {
            if let Some(values) = input
                .as_object_mut()
                .unwrap()
                .remove(action)
                .and_then(|v| v.as_array().cloned())
            {
                for value in values.iter().filter_map(Value::as_str) {
                    let tag = normalize(value);
                    if tag.is_empty() {
                        continue;
                    }
                    if action == "remove_tags" {
                        tags.retain(|t| t.as_str().is_none_or(|s| normalize(s) != tag));
                    } else if !tags
                        .iter()
                        .any(|t| t.as_str().is_some_and(|s| normalize(s) == tag))
                    {
                        tags.push(tag.into());
                    }
                }
            }
        }
        input["tags"] = tags.into();
    }
    let (channel, title) = match name {
        "create_task" => ("task:create", "Task created"),
        "update_task" => ("task:update", "Task updated"),
        "complete_task" => ("task:complete", "Task completed"),
        "delete_task" => ("task:delete", "Task deleted"),
        _ => return Err("Unknown task tool.".into()),
    };
    let changed = dom(db, channel, &[input])?;
    let item = if name == "delete_task" {
        &before
    } else {
        &changed
    };
    let id = field(item, "id")?;
    let title_text = field(item, "title")?;
    let mut card = card(name, "success", title, title_text);
    card["taskId"] = id.into();
    let event:Option<String>=db.query_row("SELECT id FROM task_events WHERE task_id=?1 AND source='ai' ORDER BY rowid DESC LIMIT 1",[id],|r|r.get(0)).optional()?;
    if name != "delete_task" {
        card["undoable"] = event.is_some().into();
        card["taskEventId"] = json!(event);
        card["viewIntent"] = if item["today"] == true {
            "today"
        } else if item["status"] == "inbox" {
            "inbox"
        } else {
            "tasks"
        }
        .into();
    }
    let mut res = ok(
        format!("{title}: {title_text}."),
        if name == "delete_task" {
            json!({"taskId":id})
        } else {
            json!({"task":item})
        },
    );
    res["actionCard"] = card;
    Ok(res)
}
fn note_id(db: &mut Connection, input: &Value, attached: &Value) -> Result<String> {
    if let Some(id) = input["noteId"]
        .as_str()
        .or_else(|| attached["noteId"].as_str())
    {
        return Ok(id.into());
    }
    dom(db, "notes:list", &[])?["active"][0]["id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "No active notes found.".into())
}
fn notes(db: &mut Connection, name: &str, input: &Value, attached: &Value) -> Result<Value> {
    if name == "list_notes" {
        let mut lists = dom(db, "notes:list", &[])?;
        for group in ["active", "archived"] {
            if let Some(items) = lists[group].as_array_mut() {
                for item in items {
                    *item = json!({"id":item["id"],"title":domain::note_title(item),"updatedAt":item["updatedAt"]});
                }
            }
        }
        return Ok(ok("Loaded note titles.", lists));
    }
    let id = note_id(db, input, attached)?;
    let mut note = dom(db, "notes:read-markdown", &[json!(id)])?;
    if note.is_null() {
        if name == "read_note"
            && attached["noteId"] == id
            && attached["markdown"].as_str().is_some()
        {
            return Ok(ok(
                "Using the attached note snapshot.",
                json!({"note":{"id":id,"title":attached["title"],"content":attached["markdown"],"fromAttachedContext":true}}),
            ));
        }
        return Err("The note no longer exists.".into());
    }
    let markdown = note["markdown"].as_str().unwrap_or_default().to_owned();
    if name == "read_note" {
        note["content"] = markdown.clone().into();
        return Ok(ok(
            format!("Loaded note {}", note["title"]),
            json!({"note":note}),
        ));
    }
    let raw = note["content"].as_str().unwrap_or_default();
    let content = super::note_edit::edit(raw, &markdown, input)?;
    let saved = dom(db, "notes:save", &[json!(id), json!(content)])?;
    let detail = format!("Updated {}", note["title"].as_str().unwrap_or("note"));
    let mut card = card(name, "success", "Note edited", &detail);
    card["viewIntent"] = "notes".into();
    let mut res = ok(
        detail,
        json!({"before":markdown,"after":content,"note":saved}),
    );
    res["actionCard"] = card;
    Ok(res)
}
fn clock_result(now: jiff::Zoned, r: &Value) -> Result<Value> {
    // Calendar days retain wall time across DST; elapsed minutes use the resulting instant.
    let days = r["days"].as_i64().unwrap_or(0);
    let minutes = r["minutes"].as_i64().unwrap_or(0);
    let target = now
        .checked_add(jiff::Span::new().try_days(days)?)?
        .checked_add(jiff::Span::new().try_minutes(minutes)?)?;
    let iso = "%Y-%m-%dT%H:%M:%S%:z";
    Ok(ok(
        "Read local time.",
        json!({
            "now":now.strftime(iso).to_string(), "timezone":now.time_zone().iana_name(),
            "targetDate":target.date().to_string(), "targetDateTime":target.strftime(iso).to_string(),
        }),
    ))
}

fn apply(db: &mut Connection, name: &str, r: &Value, attached: &Value) -> Result<Value> {
    match name {
        "get_current_time" => clock_result(jiff::Zoned::now(), r),
        "list_tasks" => list_tasks(db, r),
        "create_task" | "update_task" | "complete_task" | "delete_task" => task_action(db, name, r),
        "list_notes" | "read_note" | "edit_note" => notes(db, name, r, attached),
        "update_memory" => {
            field(r, "section")?;
            field(r, "content")?;
            let data = dom(db, "memory:update-section", std::slice::from_ref(r))?;
            Ok(ok("Updated memory section.", data))
        }
        "undo_last_action" => {
            let data = undo(db, r)?;
            let msg = data["message"].as_str().unwrap_or("").to_owned();
            let mut result = ok(&msg, data);
            result["actionCard"] = card(name, "success", "Undo", &msg);
            Ok(result)
        }
        "emit_chips" => {
            let chips:Vec<_>=r["chips"].as_array().ok_or("Missing chips.")?.iter().map(|c|json!({"label":c["label"],"type":"response","responseText":c["responseText"].as_str().filter(|s|!s.trim().is_empty()).unwrap_or(c["label"].as_str().unwrap_or(""))})).collect();
            Ok(ok(
                format!("{} chips attached.", chips.len()),
                json!({"chips":chips}),
            ))
        }
        _ => Err(format!("Unknown tool: {name}").into()),
    }
}
pub(super) struct Scope<'a> {
    pub thread: &'a str,
    pub request: &'a str,
    pub attached: &'a Value,
}
pub(super) fn execute(
    db: &mut Connection,
    name: &str,
    mut input: Value,
    scope: &Scope,
) -> Result<Value> {
    let def = registry()
        .iter()
        .find(|t| t["name"] == name)
        .ok_or_else(|| format!("Unknown tool: {name}"))?;
    validate(&def["parameters"], &input)?;
    if !mutation(name) {
        return apply(db, name, &input, scope.attached);
    }
    // Freeze an implicit note target before requesting approval.
    if name == "edit_note" && input["noteId"].is_null() {
        input["noteId"] = note_id(db, &input, scope.attached)?.into();
    }
    let mode = store::mode(db)?;
    let risk = match name {
        "delete_task" => "critical",
        "edit_note" if input["action"] == "rewrite" => "high",
        _ => "low",
    };
    if mode == "auto" && risk == "low" {
        return apply(db, name, &input, scope.attached);
    }
    let rationale = match name {
        "create_task" => format!("Create task “{}”.", field(&input, "title")?),
        "update_task" | "delete_task" | "complete_task" => format!(
            "{} “{}”.",
            name.split('_').next().unwrap(),
            task(db, field(&input, "id")?)?["title"]
                .as_str()
                .unwrap_or("task")
        ),
        "edit_note" => format!("{} note content.", field(&input, "action")?),
        _ => format!("Execute {name}."),
    };
    let id = uuid();
    let fingerprint = format!("{name}:{input}");
    let action = json!({"actionId":id,"toolName":name,"input":input,"riskLevel":risk,"rationale":rationale,"requiresHardConfirmation":risk!="low","createdAt":now(),"conversationId":scope.thread,"requestId":scope.request,"createdByRequestId":scope.request,"fingerprint":fingerprint,"expiresAt":(Utc::now()+Duration::minutes(30)).to_rfc3339_opts(SecondsFormat::Millis,true),"modeAtCreation":mode,"lifecycle":"pending"});
    let mut queue = pending(db)?;
    queue.push(action);
    store::set(db, store::PENDING, &json!(queue).to_string())?;
    let mut card = card(
        name,
        "confirmation_required",
        "Approval required",
        &rationale,
    );
    card["actionId"] = id.into();
    card["riskLevel"] = risk.into();
    card["lifecycle"] = "pending".into();
    card["rationale"] = rationale.clone().into();
    Ok(json!({"status":"confirmation_required","message":rationale,"actionCard":card}))
}
pub(super) fn resolve(db: &mut Connection, r: &Value) -> Result<Value> {
    let id = field(r, "actionId")?;
    let decision = field(r, "decision")?;
    if !matches!(decision, "approve" | "reject") {
        return Err("Invalid approval decision.".into());
    }
    let response = |ok, lifecycle, message: &str| json!({"ok":ok,"actionId":id,"lifecycle":lifecycle,"message":message});
    let mut queue = pending(db)?;
    let Some(index) = queue.iter().position(|a| a["actionId"] == id) else {
        return Ok(response(false, "rejected", "Pending action not found."));
    };
    let action = queue.remove(index);
    let remaining = json!(queue).to_string();
    if store::setting(db, "ai_runtime_pending_scope_guard", "true")? != "false" {
        if action["expiresAt"]
            .as_str()
            .is_some_and(|s| DateTime::parse_from_rfc3339(s).map_or(true, |t| t <= Utc::now()))
        {
            store::set(db, store::PENDING, &remaining)?;
            return Ok(response(false, "rejected", "This approval expired."));
        }
        for (request_key, key) in [
            ("conversationId", "conversationId"),
            ("expectedFingerprint", "fingerprint"),
        ] {
            if !r[request_key].is_null() && !action[key].is_null() && r[request_key] != action[key]
            {
                return Ok(response(
                    false,
                    "pending",
                    "Approval context changed. Use the original card.",
                ));
            }
        }
    }
    if decision == "reject" {
        store::set(db, store::PENDING, &remaining)?;
        return Ok(response(
            true,
            "rejected",
            "Action rejected. No changes were made.",
        ));
    }
    // Resolve exactly once; a failed action remains available for retry.
    let result = atomic(db, |db| {
        let result = apply(
            db,
            field(&action, "toolName")?,
            &action["input"],
            &Value::Null,
        )?;
        if result["status"] != "success" {
            return Err(result["message"]
                .as_str()
                .unwrap_or("Action requires further approval.")
                .to_owned()
                .into());
        }
        store::set(db, store::PENDING, &remaining)?;
        Ok(result)
    });
    match result {
        Ok(result) => {
            let mut res = response(
                true,
                "executed",
                result["message"].as_str().unwrap_or("Action executed."),
            );
            res["actionCard"] = result["actionCard"].clone();
            res["taskEventId"] = result["actionCard"]["taskEventId"].clone();
            Ok(res)
        }
        Err(e) => Ok(response(false, "pending", &e.to_string())),
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;
    #[test]
    fn relative_days_and_minutes() {
        let start: jiff::Zoned = "2026-03-07T23:45-05:00[America/New_York]".parse().unwrap();
        let data = |r| clock_result(start.clone(), &r).unwrap()["data"].clone();
        assert_eq!(
            data(json!({}))["targetDateTime"],
            "2026-03-07T23:45:00-05:00"
        );
        assert_eq!(
            data(json!({"minutes":30}))["targetDateTime"],
            "2026-03-08T00:15:00-05:00"
        );
        assert_eq!(
            data(json!({"days":1}))["targetDateTime"],
            "2026-03-08T23:45:00-04:00"
        );
        assert_eq!(
            data(json!({"minutes":1440}))["targetDateTime"],
            "2026-03-09T00:45:00-04:00"
        );
    }
}
