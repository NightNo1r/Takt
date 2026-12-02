//! Local chat history, provider streams and approval-scoped assistant tools.
mod actions;
mod board_review;
mod bonsai;
mod capture;
mod chips;
mod compatible;
mod keys;
mod note_edit;
mod ollama;
mod provider;
mod selection;
mod store;
#[cfg(test)]
mod tests;
mod turn;

use chrono::{SecondsFormat, Utc};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn field<'a>(r: &'a Value, key: &str) -> Result<&'a str> {
    r[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Missing {key}.").into())
}
fn with_db<T>(app: &AppHandle, op: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
    let profile = app.state::<crate::Profile>();
    let mut db = profile.db.lock().map_err(|_| "Database lock failed.")?;
    op(&mut db)
}
fn atomic<T>(db: &mut Connection, op: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
    // Domain mutations use nested savepoints, so the approval and event commit together.
    db.execute_batch("SAVEPOINT chat_operation")?;
    match op(db) {
        Ok(value) => {
            db.execute_batch("RELEASE chat_operation")?;
            Ok(value)
        }
        Err(e) => {
            db.execute_batch("ROLLBACK TO chat_operation; RELEASE chat_operation")?;
            Err(e)
        }
    }
}
pub(crate) fn initialize(db: &mut Connection) -> std::result::Result<(), String> {
    (|| -> Result<()> {
        store::sweep(db)?;
        if store::setting(db, "ai_runtime_pending_scope_guard", "true")? != "false" {
            let mut queue = actions::pending(db)?;
            let previous = queue.len();
            queue.retain(|a| {
                ["conversationId", "fingerprint", "expiresAt"]
                    .iter()
                    .all(|k| a[k].as_str().is_some_and(|s| !s.trim().is_empty()))
            });
            if previous != queue.len() {
                store::set(db, store::PENDING, &json!(queue).to_string())?;
            }
        }
        Ok(())
    })()
    .map_err(|e| e.to_string())
}
#[derive(Default)]
struct Runtime {
    model_change: tokio::sync::Mutex<()>,
    ollama_turns: Arc<tokio::sync::RwLock<()>>,
    capture: Mutex<capture::Attempts>,
    turns: Mutex<HashMap<String, (String, watch::Sender<bool>)>>,
    ollama: ollama::State,
    bonsai: bonsai::State,
}
impl Runtime {
    fn cancel(&self, thread: Option<&str>) {
        for (id, tx) in self.turns.lock().unwrap().values() {
            if thread.is_none_or(|t| t == id) {
                let _ = tx.send(true);
            }
        }
    }
}
fn runtime(app: &AppHandle) -> tauri::State<'_, Runtime> {
    if app.try_state::<Runtime>().is_none() {
        app.manage(Runtime::default());
    }
    app.state::<Runtime>()
}
#[derive(Clone, Copy, PartialEq)]
enum ModelLoad {
    Ensure,
    Reload,
    ProviderChanged,
}

enum LocalModel {
    Bonsai(String, bonsai::Settings),
    Ollama(String, String),
    None,
}

fn local_selection(db: &Connection) -> Result<LocalModel> {
    if store::setting(db, "ai.enabled", "true")? == "false" {
        return Ok(LocalModel::None);
    }
    let model = store::model(db, None)?;
    Ok(match store::provider(db)?.as_str() {
        "bonsai" => LocalModel::Bonsai(model, bonsai::Settings::load(db)?),
        "ollama" if !model.is_empty() => {
            let base = ollama::base_url(db)?;
            if ollama::is_local(&base) {
                LocalModel::Ollama(base, model)
            } else {
                LocalModel::None
            }
        }
        _ => LocalModel::None,
    })
}

async fn apply_local_model(app: &AppHandle, mode: ModelLoad) -> Result<()> {
    // Read the committed selection under the same gate used to start a chat turn.
    let state = runtime(app);
    let _changing = state.model_change.lock().await;
    let selected = with_db(app, |db| local_selection(db))?;
    let _turns = state.ollama_turns.write().await;
    match selected {
        LocalModel::Bonsai(id, settings) => {
            state.ollama.select(None, ModelLoad::Ensure).await?;
            let dir = bonsai::directory(app)?;
            let model = bonsai::find(&id).ok_or("Unknown Bonsai model.")?;
            // Keep a missing model selected so Settings can offer its download.
            if mode != ModelLoad::Reload && !model.installed(&dir) {
                state.bonsai.unload().await;
                return Ok(());
            }
            if mode == ModelLoad::Reload {
                state.bonsai.reload(&dir, &id, settings.depth()).await?;
            } else {
                state.bonsai.connect(&dir, &id, settings.depth()).await?;
            }
        }
        LocalModel::Ollama(base, id) => {
            state.bonsai.unload().await;
            // The provider picker resolves an installed Ollama tag before setting its model ID.
            if mode != ModelLoad::ProviderChanged {
                state.ollama.select(Some((base, id)), mode).await?;
            }
        }
        LocalModel::None => {
            state.bonsai.unload().await;
            state.ollama.select(None, ModelLoad::Ensure).await?;
            if mode == ModelLoad::Reload {
                return Err("Enable the assistant and select a local model first.".into());
            }
        }
    }
    Ok(())
}

pub(super) async fn model_setting_changed(
    app: &AppHandle,
    key: &str,
) -> std::result::Result<(), String> {
    let mode = if key == "ai_provider" {
        ModelLoad::ProviderChanged
    } else {
        ModelLoad::Ensure
    };
    apply_local_model(app, mode)
        .await
        .map_err(|e| e.to_string())
}

pub(crate) fn warm_on_start(app: &AppHandle) {
    // The first chat can join this warmup, while the desktop window opens immediately.
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = apply_local_model(&app, ModelLoad::Ensure).await {
            eprintln!("Local model startup: {error}");
        }
    });
}
pub(crate) fn stop_local_model(app: &AppHandle) {
    if let Some(state) = app.try_state::<Runtime>() {
        state.bonsai.stop();
    }
}
fn emit(app: &AppHandle, id: &str, mut event: Value) {
    event["requestId"] = id.into();
    let _ = app.emit_to("main", "chat:stream-event", event);
}

pub(crate) fn start_board_review(app: &AppHandle) {
    board_review::start(app);
}

pub(crate) async fn review(
    app: &AppHandle,
    channel: &str,
    args: &[Value],
    key: Option<&str>,
) -> anyhow::Result<Value> {
    board_review::route(app, channel, args.first().unwrap_or(&Value::Null), key)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))
}

pub(crate) async fn dispatch(
    app: &AppHandle,
    channel: &str,
    args: &[Value],
) -> std::result::Result<Value, String> {
    route(app, channel, args.first().unwrap_or(&Value::Null))
        .await
        .map_err(|e| e.to_string())
}
async fn route(app: &AppHandle, channel: &str, r: &Value) -> Result<Value> {
    let runtime = runtime(app);
    if channel.starts_with("quick-add:capture-") {
        return capture::route(app, channel, r).await;
    }
    if channel.starts_with("api-keys:") {
        let path = app.state::<crate::Profile>().dir.clone();
        return keys::route(&path, channel, r).await;
    }
    if channel.starts_with("ollama:") {
        let base = with_db(app, |db| ollama::base_url(db))?;
        return ollama::route(app, &runtime.ollama, &base, channel, r).await;
    }
    match channel {
        "chat:get-compatible-config"
        | "chat:save-compatible-config"
        | "chat:discover-models"
        | "chat:probe-capture" => compatible::route(app, channel, r).await,
        "chat:get-bonsai-installation" | "chat:install-bonsai" => {
            let model = bonsai::find(field(r, "modelId")?).ok_or("Unknown Bonsai model.")?;
            let dir = bonsai::directory(app)?;
            if channel == "chat:install-bonsai" {
                let selected = with_db(app, |db| {
                    Ok(store::provider(db)? == "bonsai" && store::model(db, None)? == model.id)
                })?;
                if !selected {
                    return Err("Select this Bonsai model before installing it.".into());
                }
                runtime.bonsai.install(app, model).await?;
                if matches!(with_db(app, |db| local_selection(db))?, LocalModel::Bonsai(id, _) if id == model.id)
                {
                    apply_local_model(app, ModelLoad::Ensure).await?;
                }
            }
            Ok(runtime.bonsai.installation(&dir, model))
        }
        "chat:reload-local-model" => {
            apply_local_model(app, ModelLoad::Reload).await?;
            Ok(Value::Null)
        }
        "chat:set-selected-model" | "chat:set-bonsai-settings" => {
            let (value, changed, local) = with_db(app, |db| {
                let read = if channel == "chat:set-selected-model" {
                    "chat:get-selected-model"
                } else {
                    "chat:get-bonsai-settings"
                };
                let previous = store::routes(db, read, &Value::Null)?;
                let saved = store::routes(db, channel, r)?;
                let local = local_selection(db)?;
                Ok((saved.clone(), previous != saved, local))
            })?;
            match (channel, local) {
                ("chat:set-bonsai-settings", LocalModel::Bonsai(..)) if changed => {
                    apply_local_model(app, ModelLoad::Reload).await?;
                }
                ("chat:set-selected-model", LocalModel::Bonsai(..) | LocalModel::Ollama(..)) => {
                    apply_local_model(app, ModelLoad::Ensure).await?;
                }
                _ => {}
            }
            Ok(value)
        }
        "chat:send" => turn::start(app, r),
        "chat:cancel" => {
            runtime.cancel(None);
            Ok(Value::Null)
        }
        "chat:delete-thread" => {
            let thread = field(r, "conversationId")?;
            runtime.cancel(Some(thread));
            with_db(app, |db| {
                atomic(db, |db| {
                    let queue: Vec<_> = actions::pending(db)?
                        .into_iter()
                        .filter(|action| action["conversationId"] != thread)
                        .collect();
                    store::set(db, store::PENDING, &json!(queue).to_string())?;
                    store::routes(db, channel, r)
                })
            })
        }
        "chat:clear" => {
            runtime.cancel(None);
            with_db(app, |db| store::routes(db, channel, r))
        }
        "chat:get-kernel-status" => Ok(json!({"ready":true,"diagnostics":[]})),
        "chat:orchestrate-with-kernel" => with_db(app, |db| {
            Ok(
                json!({"ok":true,"kernelStatus":{"ready":true,"diagnostics":[]},"context":crate::domain::dispatch(db,"settings:get-identity-context-snapshot",std::slice::from_ref(r))?}),
            )
        }),
        "chat:list-pending-actions" => {
            with_db(app, |db| Ok(json!({"actions":actions::pending(db)?})))
        }
        "chat:resolve-pending-action" => {
            let res = with_db(app, |db| actions::resolve(db, r))?;
            if res["lifecycle"] == "executed" {
                crate::tasks_changed(app);
            }
            Ok(res)
        }
        "chat:undo-last-action" => {
            let res = with_db(app, |db| {
                Ok(actions::undo_response(crate::domain::undo_ai_from_ui(
                    db,
                    r["taskEventId"].as_str(),
                )?))
            })?;
            if res["undone"] == true {
                crate::tasks_changed(app);
            }
            Ok(res)
        }
        _ => with_db(app, |db| store::routes(db, channel, r)),
    }
}
