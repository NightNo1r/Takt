//! SQLite domain shared by the desktop commands and assistant tools.
pub(crate) mod capture_sources;
pub(crate) mod board_schedule;
mod companion;
pub(crate) use companion::{dispatch as dispatch_cli, UserActionGroup};
mod context;
mod history;
mod legacy_files;
use crate::migrations;
mod notes;
pub(crate) use notes::{markdown as block_markdown, title as note_title};
mod recurrence;
mod reminder_specs;
pub(crate) use reminder_specs::{reminder_specs, IntervalWindow, ReminderSpec};
mod search;
mod settings;
mod task_query;
mod tasks;
mod trash;
#[cfg(test)]
mod tests;

use anyhow::{anyhow, bail, ensure, Result};
use chrono::{SecondsFormat, Utc};
use rusqlite::{
    params, params_from_iter, types::ValueRef, Connection, OptionalExtension, Params, Row,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn id() -> String {
    Uuid::new_v4().to_string()
}

pub(crate) const DAILY_REMINDERS: &str = "notifications.daily_times";

// Task reminders and daily check-ins use the same local, minute-precision clock.
pub(crate) fn reminder_times(value: &Value) -> Result<Vec<&str>> {
    let items = value
        .as_array()
        .ok_or_else(|| anyhow!("Expected reminder times."))?;
    let mut times = Vec::with_capacity(items.len());
    for item in items {
        let time = string(item)?;
        ensure!(
            time.len() == 5
                && time.as_bytes()[2] == b':'
                && chrono::NaiveTime::parse_from_str(time, "%H:%M").is_ok()
                && time
                    .bytes()
                    .enumerate()
                    .all(|(i, b)| i == 2 || b.is_ascii_digit()),
            "Expected a reminder time in HH:MM format."
        );
        times.push(time);
    }
    times.sort_unstable();
    times.dedup();
    Ok(times)
}

fn string(value: &Value) -> Result<&str> {
    value.as_str().ok_or_else(|| anyhow!("Expected a string."))
}

fn identifier(value: &Value) -> Result<&str> {
    let value = string(value)?;
    ensure!(!value.is_empty(), "Expected a non-empty ID.");
    Ok(value)
}

fn limit(v: Option<&Value>, default: usize, max: usize) -> Result<usize> {
    match v {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .filter(|v| (1..=max as u64).contains(v))
            .map(|n| n as usize)
            .ok_or_else(|| anyhow!("Expected an integer between 1 and {max}.")),
    }
}

fn choice<'a>(v: &'a Value, choices: &[&str]) -> Result<&'a str> {
    let v = string(v)?;
    ensure!(choices.contains(&v), "Unsupported value: {v}");
    Ok(v)
}

// SQLite names stay compatible with Untask backups. The IPC shape uses camel case.
fn row_json(row: &Row<'_>) -> rusqlite::Result<Value> {
    let stmt = row.as_ref();
    let mut object = Map::new();
    for i in 0..stmt.column_count() {
        let name = stmt.column_name(i)?;
        let mut key = String::new();
        let mut uppercase = false;
        for c in name.chars() {
            if c == '_' {
                uppercase = true;
            } else if uppercase {
                key.push(c.to_ascii_uppercase());
                uppercase = false;
            } else {
                key.push(c);
            }
        }
        let value = match row.get_ref(i)? {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(n) if matches!(name, "today" | "is_pinned" | "is_auto_title") => {
                json!(n != 0)
            }
            ValueRef::Integer(n) => json!(n),
            ValueRef::Real(n) => json!(n),
            ValueRef::Text(s) if matches!(name, "reminder_times" | "reminder_rules" | "reminder_interval_window") => {
                serde_json::from_slice(s).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        i,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?
            }
            ValueRef::Text(s) => {
                json!(std::str::from_utf8(s).map_err(|e| rusqlite::Error::Utf8Error(i, e))?)
            }
            ValueRef::Blob(_) => {
                return Err(rusqlite::Error::InvalidColumnType(
                    i,
                    name.to_owned(),
                    rusqlite::types::Type::Blob,
                ))
            }
        };
        object.insert(key, value);
    }
    Ok(Value::Object(object))
}

fn rows(db: &Connection, sql: &str, values: impl Params) -> Result<Vec<Value>> {
    let mut stmt = db.prepare(sql)?;
    let collected = stmt
        .query_map(values, row_json)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(collected)
}

fn setting(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db
        .query_row("SELECT value FROM settings WHERE key=?", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

// Opening a search result and reading thread history honor the same retention window.
pub(crate) fn prune_chat_history(db: &Connection) -> Result<()> {
    static SESSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let session = SESSION.get_or_init(now);
    let cutoff = match setting(db, "chat_retention_mode")?.as_deref() {
        Some("session") => session.clone(),
        Some("forever") => return Ok(()),
        _ => (Utc::now() - chrono::Duration::days(30)).to_rfc3339_opts(SecondsFormat::Millis, true),
    };
    db.execute("DELETE FROM chat_messages WHERE created_at < ?1", [cutoff])?;
    Ok(())
}

fn put_setting(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.execute("INSERT INTO settings(key,value) VALUES (?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [key,value])?;
    Ok(())
}

pub(crate) fn initialize(db: &mut Connection) -> Result<(), String> {
    init(db).map_err(|e| e.to_string())
}

fn init(db: &mut Connection) -> Result<()> {
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
    // The historical table rebuild in migration 0001 needs foreign keys disabled.
    let migrated = (|| -> Result<()> {
        let tx = db.transaction()?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS __drizzle_migrations(id INTEGER PRIMARY KEY AUTOINCREMENT,hash text NOT NULL,created_at numeric);")?;
        let latest: i64 = tx.query_row(
            "SELECT coalesce(max(created_at),0) FROM __drizzle_migrations",
            [],
            |r| r.get(0),
        )?;
        ensure!(
            latest <= migrations::MIGRATIONS.last().unwrap().0,
            "Database requires a newer version of Takt."
        );
        for &(stamp, hash, sql) in migrations::MIGRATIONS {
            if stamp > latest {
                tx.execute_batch(sql)?;
                tx.execute(
                    "INSERT INTO __drizzle_migrations(hash,created_at) VALUES (?,?)",
                    params![hash, stamp],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    })();
    db.execute_batch("PRAGMA foreign_keys=ON;")?;
    migrated?;

    let tx = db.transaction()?;
    search::initialize(&tx)?;
    legacy_files::migrate(&tx)?;
    tasks::initialize(&tx)?;
    notes::initialize(&tx)?;
    settings::initialize(&tx)?;
    tx.commit()?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    User,
    Apple,
    Ai,
    Undo,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::User | Self::Apple => "user",
            Self::Ai => "ai",
            Self::Undo => "undo",
        }
    }
}

// Apple workers commit imported tasks and their EventKit mappings in the same outer transaction.
pub(crate) fn import_apple_task(
    db: &Connection,
    input: &Value,
    marker: Option<&str>,
) -> Result<Value> {
    tasks::import_apple(db, input, marker)
}

pub(crate) fn dispatch(
    db: &mut Connection,
    channel: &str,
    args: &[Value],
) -> Result<Value, String> {
    run(db, channel, args, Source::User).map_err(|e| e.to_string())
}

pub(crate) fn dispatch_ai(
    db: &mut Connection,
    channel: &str,
    args: &[Value],
) -> Result<Value, String> {
    run(db, channel, args, Source::Ai).map_err(|e| e.to_string())
}

// Mirrored edits retain user undo history and preserve the incoming schedule.
pub(crate) fn dispatch_apple(db: &mut Connection, channel: &str, arg: Value) -> Result<Value> {
    run(db, channel, &[arg], Source::Apple)
}

pub(crate) fn undo_ai(db: &mut Connection, event_id: Option<&str>) -> Result<Value, String> {
    dispatch_ai(
        db,
        "task:undo-last-ai-action",
        &[json!({"eventId": event_id})],
    )
}

pub(crate) fn undo_ai_from_ui(
    db: &mut Connection,
    event_id: Option<&str>,
) -> Result<Value, String> {
    (|| -> Result<Value> {
        let tx = db.savepoint()?;
        let result = history::ai_history(&tx, &json!({"eventId":event_id}), Source::User)?;
        tx.commit()?;
        Ok(result)
    })()
    .map_err(|e| e.to_string())
}

fn run(db: &mut Connection, channel: &str, args: &[Value], source: Source) -> Result<Value> {
    // The event log, snapshots, index updates and affected children commit together.
    let tx = db.savepoint()?;
    let arg = args.first().unwrap_or(&Value::Null);
    let result = match channel.split_once(':').map(|(ns, _)| ns) {
        Some("task") => tasks::command(&tx, channel, arg, source)?,
        Some("notes") => notes::command(&tx, channel, args)?,
        Some("search") => search::command(&tx, channel, arg, source)?,
        Some("settings") => settings::command(&tx, channel, args, source)?,
        Some("journal" | "memory") if source == Source::Ai => {
            settings::command(&tx, channel, args, source)?
        }
        _ => bail!("Unknown domain command: {channel}"),
    };
    tx.commit()?;
    Ok(result)
}
