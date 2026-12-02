#[cfg(target_os = "macos")]
mod command_taps;

use crate::Profile;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use tauri::{
    menu::{Menu, MenuItem, Submenu},
    tray::TrayIconBuilder,
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewWindow,
};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

#[derive(Default)]
pub struct Desktop {
    shortcut_status: Mutex<Value>,
    #[cfg(target_os = "macos")]
    command_taps: Mutex<command_taps::CommandTaps>,
    quick_ready: Mutex<bool>,
    update: Mutex<Option<Value>>,
    bounds_save: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

const TRAY: &str = "takt";
const QUICK: &str = "quick-add";
const QUICK_WIDTH: f64 = 600.0;

pub fn open_file(path: &Path, reveal: bool) -> Result<()> {
    let mut command = Command::new("/usr/bin/open");
    if reveal {
        command.arg("-R");
    }
    if !command.arg("--").arg(path).status()?.success() {
        bail!("Finder could not open this file");
    }
    Ok(())
}

pub fn show(app: &AppHandle) -> Result<()> {
    let win = app
        .get_webview_window("main")
        .context("Main window unavailable")?;
    win.unminimize()?;
    win.show()?;
    win.set_focus()?;
    Ok(())
}

fn menu_action(app: &AppHandle, channel: &str) -> Result<()> {
    show(app)?;
    app.emit_to("main", channel, ())?;
    Ok(())
}

fn quick_payload(app: &AppHandle) -> Value {
    let configured = app.state::<Profile>().setting("theme").ok().flatten();
    let theme = configured
        .as_deref()
        .filter(|s| matches!(*s, "dark" | "light"))
        .unwrap_or_else(|| {
            if app.get_webview_window("main").and_then(|w| w.theme().ok())
                == Some(tauri::Theme::Light)
            {
                "light"
            } else {
                "dark"
            }
        });
    json!({"text":"","source":"empty","theme":theme})
}

#[derive(Clone, Copy)]
enum CaptureFocus {
    Open,
    Dismiss,
}

fn capture_focus(win: &WebviewWindow, action: CaptureFocus) -> Result<()> {
    // Update the AppKit window and its activation owner together on the main thread.
    #[cfg(target_os = "macos")]
    {
        let capture = win.clone();
        win.run_on_main_thread(move || {
            unsafe extern "C" {
                fn takt_focus_capture(window: *mut std::ffi::c_void);
                fn takt_dismiss_capture(window: *mut std::ffi::c_void);
            }
            if let Ok(window) = capture.ns_window() {
                unsafe {
                    match action {
                        CaptureFocus::Open => takt_focus_capture(window),
                        CaptureFocus::Dismiss => takt_dismiss_capture(window),
                    }
                }
            }
        })?;
    }
    #[cfg(not(target_os = "macos"))]
    match action {
        CaptureFocus::Open => {
            win.show()?;
            win.set_focus()?;
        }
        CaptureFocus::Dismiss => win.hide()?,
    }
    Ok(())
}

fn quick(app: &AppHandle) -> Result<()> {
    let win = app
        .get_webview_window(QUICK)
        .context("Quick Add unavailable")?;
    if win.is_visible()? && win.is_focused()? {
        return capture_focus(&win, CaptureFocus::Dismiss);
    }
    let cursor = app.cursor_position()?;
    if let Some(monitor) = app.monitor_from_point(cursor.x, cursor.y)? {
        let area = monitor.work_area();
        let size = win.outer_size()?;
        win.set_position(PhysicalPosition::new(
            area.position.x + (area.size.width.saturating_sub(size.width) / 2) as i32,
            area.position.y + (area.size.height / 5) as i32,
        ))?;
    }
    capture_focus(&win, CaptureFocus::Open)?;
    if *app.state::<Desktop>().quick_ready.lock().unwrap() {
        win.emit("quick-add:payload", quick_payload(app))?;
    }
    Ok(())
}

const DOUBLE_COMMAND: &str = "DoubleCommand";

#[cfg(target_os = "macos")]
fn command_monitor(app: &AppHandle, shortcut: &str) -> bool {
    use command_taps::Edge;
    use std::sync::OnceLock;
    static APP: OnceLock<AppHandle> = OnceLock::new();
    unsafe extern "C" {
        fn takt_command_monitor(callback: Option<extern "C" fn(i32, f64, u32)>) -> bool;
    }
    extern "C" fn observe(edge: i32, timestamp: f64, activity: u32) {
        let Some(app) = APP.get() else { return };
        let edge = match edge {
            1 => Edge::Press,
            0 => Edge::Release,
            _ => Edge::Cancel,
        };
        if app
            .state::<Desktop>()
            .command_taps
            .lock()
            .unwrap()
            .observe(edge, timestamp, activity)
        {
            // Let AppKit finish dispatching the modifier release before focusing Quick Add.
            tauri::async_runtime::spawn(async move {
                let _ = quick(app);
            });
        }
    }
    APP.get_or_init(|| app.clone());
    unsafe { takt_command_monitor((shortcut == DOUBLE_COMMAND).then_some(observe)) }
}

fn shortcuts(app: &AppHandle) -> Result<Value> {
    let profile = app.state::<Profile>();
    let service = app.global_shortcut();
    service.unregister_all()?;
    let mut result = json!({});
    for (key, fallback) in [
        ("shortcut.toggleWindow", "CommandOrControl+Shift+Space"),
        ("shortcut.quickAdd", DOUBLE_COMMAND),
    ] {
        let selected = profile
            .setting(key)?
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| fallback.into());
        #[cfg(target_os = "macos")]
        if key == "shortcut.quickAdd" {
            let registered = command_monitor(app, &selected);
            if selected == DOUBLE_COMMAND {
                result[key] = json!(registered);
                continue;
            }
        }
        let combo = selected
            .replace("CommandOrControl", "Super")
            .replace("CmdOrCtrl", "Super");
        let ok = service
            .on_shortcut(combo.as_str(), move |app, _, event| {
                if event.state != ShortcutState::Pressed {
                    return;
                }
                if key == "shortcut.quickAdd" {
                    let _ = quick(app);
                } else if let Some(w) = app.get_webview_window("main") {
                    if w.is_visible().unwrap_or(false) {
                        let _ = w.hide();
                    } else {
                        let _ = show(app);
                    }
                }
            })
            .is_ok();
        result[key] = json!(ok);
    }
    *app.state::<Desktop>().shortcut_status.lock().unwrap() = result.clone();
    Ok(json!({"status":result}))
}

// Read the live modifier monitor as well as ordinary hotkey registration.
pub(crate) fn shortcut_status(app: &AppHandle) -> Result<Value> {
    let mut status = app
        .state::<Desktop>()
        .shortcut_status
        .lock()
        .unwrap()
        .clone();
    #[cfg(target_os = "macos")]
    if app
        .state::<Profile>()
        .setting("shortcut.quickAdd")?
        .as_deref()
        .unwrap_or(DOUBLE_COMMAND)
        == DOUBLE_COMMAND
    {
        unsafe extern "C" {
            fn takt_command_status() -> i32;
        }
        let mode = unsafe { takt_command_status() };
        status["shortcut.quickAdd"] = json!(mode == 2);
        return Ok(json!({"status":status,"inputMonitoring":mode != 0}));
    }
    Ok(json!({"status":status}))
}

fn apply_dock(app: &AppHandle, mode: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    app.set_dock_visibility(mode != "menu-bar-only")?;
    if let Some(tray) = app.tray_by_id(TRAY) {
        tray.set_visible(mode != "dock-only")?;
    }
    Ok(())
}

fn scale(app: &AppHandle, mode: &str) -> Result<()> {
    let factor = match mode {
        "compact" => 0.9,
        "default" => 1.0,
        "comfortable" => 1.1,
        "large" => 1.2,
        _ => bail!("Invalid UI scale"),
    };
    for win in app.webview_windows().values() {
        win.set_zoom(factor)?;
    }
    Ok(())
}

const BOUNDS_KEY: &str = "window.bounds";
const MIN_OVERLAP: f64 = 100.0;

#[derive(Serialize, Deserialize)]
struct Bounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

fn restore_bounds(app: &AppHandle) -> Result<()> {
    let win = app
        .get_webview_window("main")
        .context("Main window unavailable")?;
    let Some(bounds) = app
        .state::<Profile>()
        .setting(BOUNDS_KEY)?
        .and_then(|v| serde_json::from_str::<Bounds>(&v).ok())
    else {
        return Ok(());
    };
    for monitor in win.available_monitors()? {
        let factor = monitor.scale_factor();
        let area = monitor.work_area();
        let origin = area.position.to_logical::<f64>(factor);
        let size = area.size.to_logical::<f64>(factor);
        let overlap_x =
            (bounds.x + bounds.width).min(origin.x + size.width) - bounds.x.max(origin.x);
        let overlap_y =
            (bounds.y + bounds.height).min(origin.y + size.height) - bounds.y.max(origin.y);
        if overlap_x >= MIN_OVERLAP && overlap_y >= MIN_OVERLAP {
            win.set_position(
                tauri::LogicalPosition::new(bounds.x, bounds.y).to_physical::<i32>(factor),
            )?;
            win.set_size(LogicalSize::new(
                bounds.width.min(size.width),
                bounds.height.min(size.height),
            ))?;
            break;
        }
    }
    Ok(())
}

pub(crate) fn queue_bounds_save(win: &tauri::Window) {
    let Some(state) = win.try_state::<Desktop>() else {
        return;
    };
    let mut pending = state.bounds_save.lock().unwrap();
    if let Some(last) = pending.take() {
        last.abort();
    }
    let win = win.clone();
    *pending = Some(tauri::async_runtime::spawn(async move {
        // Coalesce drag/resize events and persist device-independent coordinates.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let (Ok(factor), Ok(pos), Ok(size)) =
            (win.scale_factor(), win.outer_position(), win.inner_size())
        else {
            return;
        };
        let pos = pos.to_logical::<f64>(factor);
        let size = size.to_logical::<f64>(factor);
        let bounds = Bounds {
            x: pos.x,
            y: pos.y,
            width: size.width,
            height: size.height,
        };
        if let Ok(value) = serde_json::to_string(&bounds) {
            let _ = win.state::<Profile>().set(BOUNDS_KEY, &value);
        }
    }));
}

// Keep the menu handles so switching languages preserves shortcuts and click handlers.
struct LocalizedMenus {
    items: Vec<(MenuItem<tauri::Wry>, &'static str, &'static str)>,
    tasks: Submenu<tauri::Wry>,
}

fn language(profile: &Profile) -> Result<&'static str> {
    Ok(
        if profile.setting(crate::UI_LANGUAGE)?.as_deref() == Some("ru") {
            "ru"
        } else {
            "en"
        },
    )
}

fn localize_menus(app: &AppHandle, selected: &str) -> Result<()> {
    let menus = app.state::<LocalizedMenus>();
    for (item, english, russian) in &menus.items {
        item.set_text(if selected == "ru" { *russian } else { *english })?;
    }
    menus.tasks.set_text(if selected == "ru" {
        "Задачи"
    } else {
        "Tasks"
    })?;
    if let Some(win) = app.get_webview_window(QUICK) {
        win.set_title(if selected == "ru" {
            "Takt · Быстрое добавление"
        } else {
            "Takt · Quick Add"
        })?;
    }
    refresh_tray(app);
    Ok(())
}

pub fn refresh_tray(app: &AppHandle) {
    let profile = app.state::<Profile>();
    let counts = profile.connection().and_then(|mut db| {
        let tasks =
            crate::domain::dispatch(&mut db, "task:list", &[serde_json::json!({"view":"today"})])
                .map_err(anyhow::Error::msg)?;
        let rows = tasks
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Expected Today tasks."))?;
        let done = rows
            .iter()
            .filter(|row| matches!(row["status"].as_str(), Some("done" | "cancelled")))
            .count();
        Ok((rows.len(), done))
    });
    if let (Ok((total, done)), Some(tray)) = (counts, app.tray_by_id(TRAY)) {
        let remaining = total - done;
        let _ = tray.set_title(Some(if remaining > 0 {
            remaining.to_string()
        } else {
            String::new()
        }));
        if let Some(menu) = app.try_state::<MenuItem<tauri::Wry>>() {
            let ru = language(&profile).ok() == Some("ru");
            let status = if ru && total == 0 {
                "Сегодня: задач нет".into()
            } else if ru && remaining == 0 {
                "Сегодня: всё выполнено".into()
            } else if ru {
                format!("Сегодня: выполнено {done} из {total}")
            } else if total == 0 {
                "Today: No tasks".into()
            } else if remaining == 0 {
                "Today: All done!".into()
            } else {
                format!("Today: {done} of {total} done")
            };
            let _ = menu.set_text(status);
        }
    }
}

pub fn start(app: &AppHandle) -> Result<()> {
    app.manage(Desktop::default());
    let mut items = Vec::new();
    let mut item = |id: &str,
                    english: &'static str,
                    russian: &'static str,
                    shortcut: Option<&str>|
     -> Result<_> {
        let handle = MenuItem::with_id(app, id, english, true, shortcut)?;
        items.push((handle.clone(), english, russian));
        Ok(handle)
    };
    let open = item("takt-open", "Open Takt", "Открыть Takt", None)?;
    let quick_item = item("takt-quick", "Quick Add", "Быстрое добавление", None)?;
    let settings = item(
        "takt-settings",
        "Settings…",
        "Настройки…",
        Some("CmdOrCtrl+,"),
    )?;
    let quit = item("takt-quit", "Quit Takt", "Завершить Takt", None)?;
    let today = MenuItem::with_id(app, "takt-today", "Today", false, None::<&str>)?;
    let tray_menu = Menu::with_items(app, &[&today, &quick_item, &open, &settings])?;
    if option_env!("TAKT_RELEASES_API").is_some() {
        let check = item(
            "takt-update",
            "Check for Updates…",
            "Проверить обновления…",
            None,
        )?;
        tray_menu.append(&check)?;
    }
    tray_menu.append(&quit)?;
    app.manage(today);
    TrayIconBuilder::with_id(TRAY)
        .icon_templated(tauri::image::Image::from_bytes(include_bytes!(
            "../icons/tray.png"
        ))?)
        .tooltip("Takt")
        .menu(&tray_menu)
        .build(app)?;
    let task = item("takt-task", "New Task", "Новая задача", Some("CmdOrCtrl+N"))?;
    let note = item(
        "takt-note",
        "New Note",
        "Новая заметка",
        Some("CmdOrCtrl+Shift+N"),
    )?;
    let file = Submenu::with_items(app, "Tasks", true, &[&task, &note, &settings])?;
    let menu = Menu::default(app)?;
    menu.insert(&file, 1)?;
    app.set_menu(menu)?;
    app.manage(LocalizedMenus { items, tasks: file });
    app.on_menu_event(|app, event| {
        let result = match event.id().as_ref() {
            "takt-update" => {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Some(win) = handle.get_webview_window("main") {
                        let message = match dispatch(&win, "app:check-for-updates", &[]).await {
                            Ok(info) if info["hasUpdate"] == true => {
                                let _ = show(&handle);
                                return;
                            }
                            Ok(_) if language(&handle.state::<Profile>()).ok() == Some("ru") => {
                                "Установлена актуальная версия Takt.".into()
                            }
                            Ok(_) => "Takt is up to date.".into(),
                            Err(e) => e.to_string(),
                        };
                        rfd::AsyncMessageDialog::new()
                            .set_title("Takt")
                            .set_description(message)
                            .show()
                            .await;
                    }
                });
                Ok(())
            }
            "takt-open" => show(app),
            "takt-quick" => quick(app),
            "takt-settings" => menu_action(app, "app:menu-settings"),
            "takt-task" => menu_action(app, "app:menu-new-task"),
            "takt-note" => menu_action(app, "app:menu-new-note"),
            "takt-quit" => {
                app.exit(0);
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(e) = result {
            eprintln!("Takt window action failed: {e}");
        }
    });
    restore_bounds(app)?;
    shortcuts(app)?;
    let profile = app.state::<Profile>();
    apply_dock(
        app,
        profile
            .setting("app.dockMode")?
            .as_deref()
            .unwrap_or("normal"),
    )?;
    scale(
        app,
        profile.setting("ui.scale")?.as_deref().unwrap_or("default"),
    )?;
    localize_menus(app, language(&profile)?)
}

pub async fn dispatch(win: &WebviewWindow, channel: &str, args: &[Value]) -> Result<Value> {
    let app = win.app_handle();
    let profile = app.state::<Profile>();
    if channel == "app:get-language" {
        return Ok(json!(language(&profile)?));
    }
    let state = app.state::<Desktop>();
    let first = args.first().unwrap_or(&Value::Null);
    match channel {
        "app:request-hide" | "app:escape-layer-exit" => win.hide()?,
        "quick-add:hide" => capture_focus(win, CaptureFocus::Dismiss)?,
        "quick-add:ready" => {
            *state.quick_ready.lock().unwrap() = true;
            if win.is_visible()? {
                win.emit("quick-add:payload", quick_payload(app))?;
            }
        }
        "quick-add:resize" => {
            let h = first
                .as_f64()
                .filter(|n| n.is_finite())
                .context("Invalid height")?;
            win.set_size(LogicalSize::new(QUICK_WIDTH, h.clamp(48.0, 720.0)))?;
        }
        "quick-add:open-main" => {
            show(app)?;
            win.hide()?;
        }
        "quick-add:navigate-task" => {
            win.hide()?;
            show(app)?;
            app.emit_to(
                "main",
                "task:navigate",
                json!({"taskId":first.as_str().context("Missing task ID")?}),
            )?;
        }
        "app:set-language" => {
            let selected = first
                .as_str()
                .filter(|s| matches!(*s, "en" | "ru"))
                .context("Unsupported language")?;
            profile.set(crate::UI_LANGUAGE, selected)?;
            app.emit("app:language-changed", selected)?;
            crate::apple::language_changed();
            localize_menus(app, selected)?;
            return Ok(json!(selected));
        }
        "app:confirm-backup" => {
            // WKWebView delegates modal confirmation to its native host.
            let name = Path::new(
                args.get(1)
                    .and_then(Value::as_str)
                    .context("Missing backup file")?,
            )
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid backup file")?;
            let ru = language(&profile)? == "ru";
            let message=match first.as_str() {
                Some("restore") if ru => format!("Восстановить {name}? Takt сохранит копию текущего профиля и перезапустится с восстановленными данными."),
                Some("restore-database") if ru => format!("Импортировать {name}? Takt сохранит текущий профиль и откроет импортированную базу. Уже имеющиеся файлы будут доступны в соответствующих вложениях."),
                Some("delete") if ru => format!("Удалить {name} без возможности восстановления?"),
                Some("restore")=>format!("Restore {name}? Takt will save a copy of the current profile, then restart with the restored data."),
                Some("restore-database")=>format!("Import {name}? Takt will save the current profile and start with the imported database. Files already in the current profile will be available to matching attachments."),
                Some("delete")=>format!("Permanently delete {name}?"),
                _=>bail!("Unknown backup action"),
            };
            let answer = rfd::AsyncMessageDialog::new()
                .set_title("Takt")
                .set_description(message)
                .set_parent(win)
                .set_buttons(rfd::MessageButtons::OkCancel)
                .show()
                .await;
            return Ok(json!(answer == rfd::MessageDialogResult::Ok));
        }
        "app:get-version" => return Ok(json!(app.package_info().version.to_string())),
        "app:get-dock-mode" => {
            return Ok(
                json!({"mode":profile.setting("app.dockMode")?.unwrap_or_else(||"normal".into())}),
            )
        }
        "app:set-dock-mode" => {
            let mode = first.as_str().context("Missing dock mode")?;
            if !matches!(mode, "normal" | "dock-only" | "menu-bar-only") {
                bail!("Invalid dock mode");
            }
            apply_dock(app, mode)?;
            profile.set("app.dockMode", mode)?;
            return Ok(json!({"mode":mode}));
        }
        "app:get-ui-scale" => {
            return Ok(
                json!({"scale":profile.setting("ui.scale")?.unwrap_or_else(||"default".into())}),
            )
        }
        "app:set-ui-scale" => {
            let s = first.as_str().context("Invalid scale")?;
            scale(app, s)?;
            profile.set("ui.scale", s)?;
            return Ok(json!({"scale":s}));
        }
        "app:get-launch-at-login" => {
            return Ok(json!({"enabled":app.autolaunch().is_enabled()?,"applied":true}))
        }
        "app:set-launch-at-login" => {
            let enabled = first.as_bool().context("Invalid login setting")?;
            if enabled {
                app.autolaunch().enable()?;
            } else {
                app.autolaunch().disable()?;
            }
            profile.set("app.launchAtLogin", if enabled { "true" } else { "false" })?;
            return Ok(json!({"enabled":app.autolaunch().is_enabled()?,"applied":true}));
        }
        "shortcut:update" => {
            shortcuts(app)?;
        }
        #[cfg(target_os = "macos")]
        "shortcut:request-command-access" => {
            unsafe extern "C" {
                fn takt_request_command_access();
            }
            unsafe { takt_request_command_access() };
        }
        "shortcut:get-registration-status" => return shortcut_status(app),
        "shell:open-external" => {
            let url = tauri::Url::parse(first.as_str().context("Missing URL")?)?;
            if !matches!(url.scheme(), "http" | "https" | "x-apple.systempreferences") {
                bail!("Unsupported URL scheme");
            }
            if !Command::new("/usr/bin/open")
                .args(["--", url.as_str()])
                .status()?
                .success()
            {
                bail!("Cannot open external URL");
            }
        }
        "app:get-update-info" => {
            return Ok(state.update.lock().unwrap().clone().unwrap_or(Value::Null))
        }
        "app:check-for-updates" => {
            // A private build must never offer the upstream Electron binary as its update.
            let api = option_env!("TAKT_RELEASES_API")
                .context("No release channel is configured for this local Takt build")?;
            let release: Value = reqwest::Client::builder()
                .user_agent("Takt")
                .timeout(std::time::Duration::from_secs(10))
                .build()?
                .get(api)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            let latest = release["tag_name"]
                .as_str()
                .context("Missing release version")?
                .trim_start_matches('v')
                .parse::<semver::Version>()?;
            let info = json!({"hasUpdate":latest>app.package_info().version,"currentVersion":app.package_info().version.to_string(),"latestVersion":latest.to_string(),"releaseUrl":release["html_url"],"releaseNotes":release["body"],"installMethod":"direct"});
            *state.update.lock().unwrap() = Some(info.clone());
            app.emit_to("main", "app:update-available", &info)?;
            return Ok(info);
        }
        _ => bail!("Unknown desktop operation"),
    }
    Ok(Value::Null)
}
