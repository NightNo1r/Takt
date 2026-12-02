mod apple;
mod backup;
mod chat;
mod cli;
mod desktop;
mod domain;
mod files;
#[path = "domain/migrations.rs"]
mod migrations;
mod profile;

use anyhow::{anyhow, bail, ensure, Context, Result};
use chrono::{SecondsFormat, Utc};
use profile::Profile;
use serde_json::Value;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

const UI_LANGUAGE: &str = "ui.language";

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("Expected text field {name}"))
}

fn tasks_changed(app: &AppHandle) {
    // A committed domain change wakes the two consumers and invalidates the renderer snapshot.
    let _ = app.emit_to("main", "task:data-changed", ());
    desktop::refresh_tray(app);
    apple::tasks_changed(app);
}

fn is_task_write(channel: &str) -> bool {
    matches!(
        channel,
        "task:create"
            | "task:update"
            | "task:add-reminder-rule"
            | "task:remove-reminder-rule"
            | "task:bulk-change"
            | "task:restore"
            | "task:delete"
            | "task:complete"
            | "task:skip"
            | "task:cancel"
            | "task:reopen"
            | "task:reorder"
            | "task:toggle-today"
            | "task:undo-last-user-action"
            | "task:redo-last-user-action"
            | "task:set-statuses"
    )
}
fn allowed(window: &str, channel: &str, args: &[Value]) -> bool {
    match window {
        "main" => !channel.starts_with("quick-add:") && !channel.starts_with("backup:cli-"),
        "quick-add" => {
            matches!(
                channel,
                "app:get-language"
                    | "task:create"
                    | "task:get-tags"
                    | "task:get-statuses"
                    | "quick-add:capture-load"
                    | "quick-add:capture-targets"
                    | "quick-add:capture-history"
                    | "quick-add:capture-forget"
                    | "quick-add:capture-save"
                    | "quick-add:capture-generate"
                    | "quick-add:capture-cancel"
                    | "quick-add:capture-apply"
                    | "quick-add:capture-source-only"
                    | "quick-add:resize"
                    | "quick-add:ready"
                    | "quick-add:hide"
                    | "quick-add:open-main"
                    | "quick-add:navigate-task"
            ) || (channel == "settings:get"
                && args.first().and_then(Value::as_str) == Some("theme"))
        }
        _ => false,
    }
}

// The renderer and CLI share the profile gate, transaction and post-commit notifications.
async fn run_domain(app: &AppHandle, channel: &str, args: &[Value]) -> Result<Value> {
    let profile = app.state::<Profile>();
    let _operation = profile.operations.read().await;
    ensure!(
        !profile.restoring.load(Ordering::Acquire),
        "Profile restoration in progress"
    );
    if channel == "settings:set"
        && args.first().and_then(Value::as_str).is_some_and(|k| {
            k == "review.weekly"
                || k.starts_with("backup.")
                || k.starts_with("reminders.")
                || k.starts_with("calendar.")
        })
    {
        bail!("Use the dedicated review, backup or Apple integration command");
    }
    // The native lifecycle also covers provider changes from onboarding.
    let model_key = match channel {
        "settings:set-ai-enabled" => Some("ai.enabled"),
        "settings:set" => args
            .first()
            .and_then(Value::as_str)
            .filter(|key| matches!(*key, "ai.enabled" | "ai_provider" | "ai_ollama_base_url")),
        _ => None,
    };
    let old = model_key.map(|key| profile.setting(key)).transpose()?;
    let value =
        domain::dispatch(&mut *profile.connection()?, channel, args).map_err(anyhow::Error::msg)?;
    if let Some(key) = model_key {
        if old.flatten() != profile.setting(key)? {
            chat::model_setting_changed(app, key)
                .await
                .map_err(anyhow::Error::msg)?;
        }
    }
    if is_task_write(channel) {
        tasks_changed(app);
    }
    if channel == "settings:set"
        && args
            .first()
            .and_then(Value::as_str)
            .is_some_and(|k| k.starts_with("notifications."))
    {
        apple::tasks_changed(app);
    }
    Ok(value)
}

// Keep profile ownership until the caller can acknowledge a successful restore.
async fn restore_profile(app: &AppHandle, channel: &str, args: &[Value]) -> Result<(Value, bool)> {
    let profile = app.state::<Profile>();
    let _exclusive = profile.operations.write().await;
    ensure!(
        !profile.restoring.load(Ordering::Acquire),
        "Profile restoration in progress"
    );
    if channel == "backup:cli-restore" {
        if let Some(result) = backup::prior_restore(&profile, args.first().unwrap_or(&Value::Null))?
        {
            return Ok((result, false));
        }
    }
    ensure!(
        !profile.restoring.swap(true, Ordering::AcqRel),
        "Profile restoration in progress"
    );
    let result = async {
        apple::suspend(app).await.map_err(anyhow::Error::msg)?;
        backup::dispatch(app, channel, args).await
    }
    .await;
    if result.is_err() {
        profile.restoring.store(false, Ordering::Release);
        apple::start(app);
    }
    result.map(|value| (value, true))
}

async fn route(window: &WebviewWindow, channel: &str, args: &[Value]) -> Result<Value> {
    ensure!(
        allowed(window.label(), channel, args),
        "Operation is unavailable in this window"
    );
    let app = window.app_handle();
    let profile = app.state::<Profile>();
    ensure!(
        !profile.restoring.load(Ordering::Acquire),
        "Profile restoration in progress"
    );
    if matches!(channel, "backup:import" | "backup:offsite-restore") {
        let (result, _) = restore_profile(app, channel, args).await?;
        profile.release_for_restart();
        app.request_restart();
        return Ok(result);
    }
    let group = channel.split(':').next().unwrap_or("");
    if matches!(group, "task" | "notes" | "search" | "settings") {
        return run_domain(app, channel, args).await;
    }
    let _operation = profile.operations.read().await;
    ensure!(
        !profile.restoring.load(Ordering::Acquire),
        "Profile restoration in progress"
    );
    if channel.starts_with("quick-add:capture-") {
        return chat::dispatch(app, channel, args)
            .await
            .map_err(anyhow::Error::msg);
    }
    match group {
        "review" => chat::review(app, channel, args, None).await,
        "chat" | "ollama" | "api-keys" => chat::dispatch(app, channel, args)
            .await
            .map_err(anyhow::Error::msg),
        "notifications" | "reminders" | "calendar" => apple::dispatch(app, channel, args)
            .await
            .map_err(anyhow::Error::msg),
        "attachment" => files::dispatch(&profile, channel, args).await,
        "backup" => backup::dispatch(app, channel, args).await,
        "app" | "shell" | "shortcut" | "quick-add" => {
            desktop::dispatch(window, channel, args).await
        }
        _ => bail!("Unknown Takt operation"),
    }
}

#[tauri::command]
async fn call(window: WebviewWindow, channel: String, args: Vec<Value>) -> Result<Value, String> {
    route(&window, &channel, &args)
        .await
        .map_err(|e| e.to_string())
}

struct DeferredWarm(std::sync::atomic::AtomicBool);

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|arg| arg == cli::BACKGROUND) {
                let _ = desktop::show(app);
            }
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .plugin(
            tauri::plugin::Builder::<tauri::Wry>::new("local-pages")
                .on_navigation(|_, url| {
                    matches!(
                        (url.scheme(), url.host_str()),
                        ("tauri", Some("localhost"))
                            | ("http", Some("tauri.localhost"))
                            | ("https", Some("tauri.localhost"))
                    ) || (cfg!(debug_assertions)
                        && url.scheme() == "http"
                        && url.host_str() == Some("127.0.0.1")
                        && url.port() == Some(1420))
                })
                .build(),
        )
        .register_uri_scheme_protocol("untask-file", |context, request| {
            let load = || -> Result<(String, Vec<u8>)> {
                ensure!(
                    context.webview_label() == "main",
                    "Attachment unavailable in this window"
                );
                let profile = context
                    .app_handle()
                    .try_state::<Profile>()
                    .context("No active profile")?;
                let name = request.uri().host().context("Missing attachment")?;
                let path = files::file_path(&profile.dir, name)?;
                Ok((
                    mime_guess::from_path(&path)
                        .first_or_octet_stream()
                        .to_string(),
                    files::read_bounded(&path, files::MAX_BYTES)?,
                ))
            };
            let (status, mime, body) = match load() {
                Ok((mime, data)) => (200, mime, data),
                Err(_) => (404, "text/plain".into(), Vec::new()),
            };
            tauri::http::Response::builder()
                .status(status)
                .header("Content-Type", mime)
                .header("Content-Security-Policy", "default-src 'none'; sandbox")
                .header("X-Content-Type-Options", "nosniff")
                .body(body)
                .unwrap()
        })
        .invoke_handler(tauri::generate_handler![call])
        .setup(|app| {
            let root = std::env::var_os("TAKT_PROFILE_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or(app.path().app_data_dir()?);
            let profile = Profile::open(root)?;
            let web_profile = *profile.id.as_bytes();
            app.manage(profile);
            let background = std::env::args_os().any(|arg| arg == cli::BACKGROUND);
            app.manage(DeferredWarm(background.into()));
            // Give each database generation its own WebKit drafts and bootstrap state.
            for mut config in app.config().app.windows.clone() {
                if background {
                    config.visible = false;
                    config.focus = false;
                }
                config.profile_identifier = Some(web_profile);
                tauri::WebviewWindowBuilder::from_config(app, &config)?.build()?;
            }
            desktop::start(app.handle())?;
            if !background {
                chat::warm_on_start(app.handle());
            }
            apple::start(app.handle());
            backup::start(app.handle());
            chat::start_board_review(app.handle());
            cli::start(app.handle())?;
            let handle = app.handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                if let Err(e) = files::cleanup(&handle.state::<Profile>()) {
                    eprintln!("Takt attachment cleanup: {e}");
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_)
                if window.label() == "main" =>
            {
                desktop::queue_bounds_save(window)
            }
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                let _ = window.hide();
            }
            tauri::WindowEvent::Focused(false) if window.label() == "quick-add" => {
                let _ = window.hide();
            }
            tauri::WindowEvent::Focused(true)
                if window.label() == "main" && window.try_state::<Profile>().is_some() =>
            {
                // Opening a CLI-started desktop for the first time enables normal model preload.
                if window
                    .state::<DeferredWarm>()
                    .0
                    .swap(false, Ordering::AcqRel)
                {
                    chat::warm_on_start(window.app_handle());
                }
                apple::focused(window.app_handle())
            }
            tauri::WindowEvent::Focused(false) if window.label() == "main" => {
                let hide = window
                    .try_state::<Profile>()
                    .and_then(|p| p.setting("app.dockMode").ok().flatten())
                    .as_deref()
                    == Some("menu-bar-only");
                if hide {
                    let _ = window.hide();
                }
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("Takt failed to initialize")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                cli::stop(app);
                chat::stop_local_model(app);
            }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } = event
            {
                let _ = desktop::show(app);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quick_add_only_reaches_capture_commands() {
        assert!(allowed("quick-add", "task:create", &[]));
        assert!(allowed("quick-add", "app:get-language", &[]));
        assert!(!allowed("quick-add", "app:set-language", &[]));
        for operation in [
            "load",
            "save",
            "generate",
            "cancel",
            "apply",
            "source-only",
            "targets",
            "history",
            "forget",
        ] {
            let channel = format!("quick-add:capture-{operation}");
            assert!(allowed("quick-add", &channel, &[]));
            assert!(!allowed("main", &channel, &[]));
        }
        for channel in [
            "backup:offsite-restore",
            "api-keys:set",
            "chat:send",
            "settings:set",
            "reminders:toggle",
            "calendar:toggle",
            "calendar:sync",
            "task:delete",
            "attachment:read",
            "shell:open-external",
        ] {
            assert!(!allowed("quick-add", channel, &[]));
        }
        assert!(!allowed("unknown", "task:create", &[]));
    }
}
