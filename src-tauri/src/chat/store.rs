use super::{bonsai, now, uuid, Result};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};
use std::sync::OnceLock;

const RETENTION: &str = "chat_retention_mode";
const AUTONOMY: &str = "ai_autonomy_mode";
pub(super) const PENDING: &str = "ai_autonomy_pending_actions";
const NEW_THREAD: &str = "New Thread";
const CONVERSATION_FIELDS: &str = "c.id,c.title,c.is_auto_title,c.created_at,c.updated_at,c.archived_at,(SELECT count(*) FROM chat_messages WHERE conversation_id=c.id)";
const MESSAGE_FIELDS: &str = "id,conversation_id,role,content,tool_calls,chips,created_at";
static CATALOG: OnceLock<Vec<Value>> = OnceLock::new();

pub(super) fn catalog() -> &'static [Value] {
    CATALOG
        .get_or_init(|| serde_json::from_str(include_str!("catalog.json")).expect("model catalog"))
}
pub(super) fn setting(db: &Connection, key: &str, fallback: &str) -> Result<String> {
    Ok(db
        .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
            r.get::<_, Option<String>>(0)
        })
        .optional()?
        .flatten()
        .unwrap_or_else(|| fallback.to_owned()))
}
pub(super) fn set(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.execute("INSERT INTO settings (key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [key,value])?;
    Ok(())
}
pub(super) fn mode(db: &Connection) -> Result<String> {
    Ok(match setting(db, AUTONOMY, "auto")?.as_str() {
        "confirm" | "manual" | "safe" => "confirm",
        _ => "auto",
    }
    .to_owned())
}
pub(super) fn sweep(db: &Connection) -> Result<()> {
    crate::domain::prune_chat_history(db)?;
    Ok(())
}
pub(super) fn provider(db: &Connection) -> Result<String> {
    let value = setting(db, "ai_provider", "openrouter")?;
    Ok(match value.as_str() {
        "openrouter" | "openai" | "anthropic" | "inception" | "ollama" | "bonsai"
        | "compatible" => value,
        _ => "openrouter".into(),
    })
}
pub(super) fn model(db: &Connection, override_id: Option<&str>) -> Result<String> {
    let provider = provider(db)?;
    if provider == "compatible" {
        // Cloud catalog IDs and stale renderer overrides belong to a different provider.
        return setting(db, super::compatible::MODEL, "");
    }
    let saved = setting(db, "ai_selected_model", "")?;
    let id = override_id
        .filter(|x| !x.trim().is_empty())
        .unwrap_or(&saved)
        .trim();
    if provider == "bonsai" {
        // A stale renderer override must not displace a valid local profile selection.
        return Ok(bonsai::find(&saved).unwrap_or(&bonsai::SMALL).id.into());
    }
    if provider == "ollama" {
        return Ok(saved.trim().to_owned());
    }
    if catalog().iter().any(|m| m["id"] == id) {
        return Ok(id.to_owned());
    }
    Ok(match provider.as_str() {
        "openai" => "gpt-4o-mini",
        "anthropic" => "claude-sonnet-4-6",
        "inception" => "mercury-2",
        _ => "openai/gpt-5-mini",
    }
    .into())
}
fn conversation_row(r: &Row) -> rusqlite::Result<Value> {
    Ok(
        json!({"id":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?,"isAutoTitle":r.get::<_,Option<bool>>(2)?.unwrap_or(true),"createdAt":r.get::<_,Option<String>>(3)?,"updatedAt":r.get::<_,Option<String>>(4)?,"archivedAt":r.get::<_,Option<String>>(5)?,"messageCount":r.get::<_,i64>(6)?}),
    )
}
fn message_row(r: &Row) -> rusqlite::Result<Value> {
    Ok(
        json!({"id":r.get::<_,String>(0)?,"conversationId":r.get::<_,Option<String>>(1)?,"role":r.get::<_,String>(2)?,"content":r.get::<_,String>(3)?,"toolCalls":r.get::<_,Option<String>>(4)?,"chips":r.get::<_,Option<String>>(5)?,"createdAt":r.get::<_,Option<String>>(6)?}),
    )
}
fn create(db: &Connection, title: Option<&str>) -> Result<Value> {
    let id = uuid();
    let time = now();
    let title = title.map(str::trim).filter(|s| !s.is_empty());
    db.execute("INSERT INTO conversations (id,title,is_auto_title,created_at,updated_at) VALUES (?1,?2,?3,?4,?4)",params![id,title.unwrap_or(NEW_THREAD),title.is_none(),time])?;
    Ok(db.query_row(
        &format!("SELECT {CONVERSATION_FIELDS} FROM conversations c WHERE id=?1"),
        [id],
        conversation_row,
    )?)
}
pub(super) fn ensure(db: &Connection, id: Option<&str>) -> Result<String> {
    // Prefer the requested thread, then the most recently active thread.
    let found=db.query_row("SELECT id FROM conversations WHERE id=?1 OR archived_at IS NULL ORDER BY (id IS ?1) DESC,updated_at DESC,created_at DESC LIMIT 1",[id],|r|r.get(0)).optional()?;
    match found {
        Some(id) => Ok(id),
        None => Ok(create(db, None)?["id"].as_str().unwrap().into()),
    }
}
pub(super) fn history(db: &Connection, id: &str, limit: i64) -> Result<Vec<Value>> {
    let mut statement=db.prepare(&format!("SELECT {MESSAGE_FIELDS} FROM (SELECT {MESSAGE_FIELDS},rowid AS seq FROM chat_messages WHERE conversation_id=?1 ORDER BY created_at DESC,rowid DESC LIMIT ?2) ORDER BY created_at,seq"))?;
    let rows = statement
        .query_map(params![id, limit], message_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}
pub(super) fn save(
    db: &Connection,
    thread: &str,
    role: &str,
    content: &str,
    meta: &Value,
    chips: Option<&Value>,
) -> Result<Value> {
    let id = uuid();
    let time = now();
    if db.execute(
        "UPDATE conversations SET updated_at=?1,archived_at=NULL WHERE id=?2",
        [&time, thread],
    )? == 0
    {
        return Err("Conversation no longer exists.".into());
    }
    db.execute("INSERT INTO chat_messages (id,conversation_id,role,content,tool_calls,chips,created_at) VALUES (?1,?2,?3,?4,?5,?6,?7)",params![id,thread,role,content,meta.to_string(),chips.map(Value::to_string),time])?;
    Ok(db.query_row(
        &format!("SELECT {MESSAGE_FIELDS} FROM chat_messages WHERE id=?1"),
        [id],
        message_row,
    )?)
}
pub(super) fn auto_title(db: &Connection, thread: &str, title: &str) -> Result<()> {
    db.execute("UPDATE conversations SET title=?1,is_auto_title=0 WHERE id=?2 AND is_auto_title=1 AND archived_at IS NULL AND title=?3",params![title,thread,NEW_THREAD])?;
    Ok(())
}
pub(super) fn needs_title(db: &Connection, thread: &str) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM conversations WHERE id=?1 AND is_auto_title=1 AND archived_at IS NULL AND title=?2)",params![thread,NEW_THREAD],|r|r.get(0))?)
}
fn list(db: &Connection, r: &Value) -> Result<Value> {
    let search = r["search"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_lowercase()
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let filter="FROM conversations c WHERE (?1 OR c.archived_at IS NULL) AND lower(c.title) LIKE ?2 ESCAPE '\\' AND (?3 IS NULL OR c.id=?3)";
    let search = format!("%{search}%");
    let archived = r["includeArchived"].as_bool().unwrap_or(false);
    let limit = r["limit"].as_i64().unwrap_or(20).clamp(1, 100);
    let offset = r["offset"].as_i64().unwrap_or(0).clamp(0, 10000);
    let total: i64 = db.query_row(
        &format!("SELECT count(*) {filter}"),
        params![archived, search, r["conversationId"].as_str()],
        |r| r.get(0),
    )?;
    let mut s=db.prepare(&format!("SELECT {CONVERSATION_FIELDS} {filter} ORDER BY coalesce(c.updated_at,c.created_at) DESC,c.rowid DESC LIMIT ?4 OFFSET ?5"))?;
    let items = s
        .query_map(
            params![
                archived,
                search,
                r["conversationId"].as_str(),
                limit,
                offset
            ],
            conversation_row,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"conversations":items,"total":total}))
}
pub(super) fn routes(db: &mut Connection, channel: &str, r: &Value) -> Result<Value> {
    match channel {
        "chat:history" => {
            sweep(db)?;
            Ok(json!(history(
                db,
                &ensure(db, r["conversationId"].as_str())?,
                -1
            )?))
        }
        "chat:list-threads" => {
            sweep(db)?;
            list(db, r)
        }
        "chat:create-thread" => {
            if r["title"]
                .as_str()
                .is_some_and(|s| s.is_empty() || s.chars().count() > 120)
            {
                return Err("Invalid thread title.".into());
            }
            Ok(json!({"conversation":create(db,r["title"].as_str())?}))
        }
        "chat:archive-thread" | "chat:delete-thread" => {
            let id = super::field(r, "conversationId")?;
            if channel == "chat:delete-thread" {
                db.execute("DELETE FROM conversations WHERE id=?1", [id])?;
            } else {
                db.execute(
                    "UPDATE conversations SET archived_at=?1,updated_at=?1 WHERE id=?2",
                    [&now(), id],
                )?;
            }
            Ok(Value::Null)
        }
        "chat:clear" => {
            db.execute("DELETE FROM chat_messages", [])?;
            Ok(Value::Null)
        }
        "chat:get-models" => {
            let chosen = model(db, None)?;
            let provider = provider(db)?;
            if provider == "compatible" {
                let models = if chosen.is_empty() {
                    json!([])
                } else {
                    json!([{"id":chosen,"label":chosen,"inputCostPerMillion":null,"outputCostPerMillion":null,"defaultSelected":false,"selected":true}])
                };
                return Ok(models);
            }
            if provider == "bonsai" {
                return Ok(Value::Array(bonsai::MODELS.iter().map(|m| json!({
                    "id":m.id, "label":m.label, "inputCostPerMillion":0, "outputCostPerMillion":0,
                    "defaultSelected":m.id == bonsai::SMALL.id, "selected":m.id == chosen
                })).collect()));
            }
            Ok(Value::Array(catalog().iter().map(|m|json!({"id":m["id"],"label":m["label"],"inputCostPerMillion":m["inputCostPerMillion"],"outputCostPerMillion":m["outputCostPerMillion"],"defaultSelected":m["defaultSelected"],"selected":m["id"]==chosen})).collect()))
        }
        "chat:get-bonsai-settings" => Ok(json!(bonsai::Settings::load(db)?)),
        "chat:set-bonsai-settings" => {
            let settings: bonsai::Settings = serde_json::from_value(r.clone())?;
            settings.save(db)?;
            Ok(json!(settings))
        }
        "chat:get-selected-model" => Ok(json!({"modelId":model(db,None)?})),
        "chat:set-selected-model" => {
            let id = super::field(r, "modelId")?;
            let provider = provider(db)?;
            if provider == "compatible" {
                set(db, super::compatible::MODEL, id)?;
                return Ok(json!({"modelId":id}));
            }
            let allowed = match provider.as_str() {
                "ollama" => true,
                "bonsai" => bonsai::find(id).is_some(),
                _ => catalog().iter().any(|m| m["id"] == id),
            };
            if !allowed {
                return Err(format!("Invalid model selection: {id}").into());
            }
            set(db, "ai_selected_model", id)?;
            Ok(json!({"modelId":id}))
        }
        "chat:set-autonomy-mode" | "chat:set-retention-mode" => {
            let mode = super::field(r, "mode")?;
            let key = if channel == "chat:set-autonomy-mode" && ["auto", "confirm"].contains(&mode)
            {
                AUTONOMY
            } else if channel == "chat:set-retention-mode"
                && ["session", "30d", "forever"].contains(&mode)
            {
                RETENTION
            } else {
                return Err("Invalid mode.".into());
            };
            set(db, key, mode)?;
            Ok(json!({"mode":mode}))
        }
        "chat:get-autonomy-mode" => Ok(json!({"mode":mode(db)?})),
        "chat:get-retention-mode" => Ok(json!({"mode":setting(db,RETENTION,"30d")?})),
        _ => Err(format!("Unknown chat channel: {channel}").into()),
    }
}
