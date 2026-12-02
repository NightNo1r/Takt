//! Own the EventKit store and notification queue on one worker. UI threads do not wait on framework callbacks.
mod alarm;
mod calendar;
#[cfg(test)]
mod calendar_tests;
mod cli_sync;
mod dates;
mod notifications;
use notifications::plan as notification_plan;
mod sync;
#[cfg(test)]
mod tests;

use anyhow::{anyhow, bail, ensure, Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::ffi::{c_char, CStr, CString};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

const PUSH_DELAY: Duration = Duration::from_secs(2);
const PULL_DELAY: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_secs(120);
const SCAN: Duration = Duration::from_secs(60);

type Reply = oneshot::Sender<Result<Value, String>>;
enum Event {
    Resume,
    Suspend(Reply),
    Tasks,
    Language,
    Focus,
    Store,
    Click(Value, Option<mpsc::Sender<()>>),
    Command(String, Vec<Value>, Reply),
}
static GENERATION: AtomicU64 = AtomicU64::new(0);
static CALENDAR_GENERATION: AtomicU64 = AtomicU64::new(0);
static EVENTS: OnceLock<mpsc::Sender<Event>> = OnceLock::new();

fn signal(event: Event) {
    if let Some(tx) = EVENTS.get() {
        let _ = tx.send(event);
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn takt_apple_call(command: *const c_char, input: *const c_char) -> *mut c_char;
    fn takt_apple_free(output: *mut c_char);
    fn takt_apple_observe(changed: extern "C" fn(), clicked: extern "C" fn(*const c_char));
}

#[cfg(target_os = "macos")]
fn native(command: &str, data: Value) -> Result<Value> {
    let op = CString::new(command)?;
    let input = CString::new(serde_json::to_string(&data)?)?;
    // The Swift bridge returns one owned NUL-terminated JSON string per request.
    let response = unsafe { takt_apple_call(op.as_ptr(), input.as_ptr()) };
    ensure!(!response.is_null(), "Apple framework returned no response");
    let result = unsafe { serde_json::from_slice::<Value>(CStr::from_ptr(response).to_bytes()) };
    unsafe { takt_apple_free(response) };
    let value = result?;
    if let Some(error) = value["error"].as_str() {
        bail!("{error}");
    }
    Ok(value)
}

#[cfg(not(target_os = "macos"))]
fn native(command: &str, _: Value) -> Result<Value> {
    match command {
        "access" | "calendar-access" => Ok(json!({"authorized":false})),
        "notifications-probe" | "notifications-test" | "notifications-request" => {
            Ok(json!({"status":"denied"}))
        }
        "request" | "calendar-request" => Ok(json!({"granted":false})),
        "notifications-delivered" => Ok(json!([])),
        "notifications-diagnostics" => Ok(json!({"permission":"unavailable","pending":[]})),
        "notifications-reconcile" | "unwatch" => Ok(Value::Null),
        _ => bail!("Apple Reminders requires macOS"),
    }
}

fn lock_db(db: &Mutex<Connection>) -> Result<MutexGuard<'_, Connection>> {
    db.lock().map_err(|_| anyhow!("Task database lock failed"))
}

fn setting(db: &Connection, key: &str, fallback: &str) -> Result<String> {
    Ok(db
        .query_row("SELECT value FROM settings WHERE key=?", [key], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or_else(|| fallback.to_string()))
}

fn write_setting(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.execute("INSERT INTO settings(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
               [key,value])?;
    Ok(())
}

// A cloud item without a Takt URL gets the same UUID on different Macs, so its mirror can match it.
fn cloud_task_id(kind: &str, marker: Option<&str>, external: Option<&str>) -> Option<String> {
    if let Some(id) = marker.and_then(|s| uuid::Uuid::parse_str(s).ok()) {
        return Some(id.to_string());
    }
    let external = external.filter(|s| !s.is_empty())?;
    let digest = ring::digest::digest(
        &ring::digest::SHA256,
        format!("dev.takt.desktop/{kind}/{external}").as_bytes(),
    );
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest.as_ref()[..16]);
    Some(
        uuid::Builder::from_custom_bytes(bytes)
            .into_uuid()
            .to_string(),
    )
}

// The domain dispatcher uses a nested savepoint. Pair every incoming task change with its mapping.
fn local_edit(db: &mut Connection, f: impl FnOnce(&mut Connection) -> Result<()>) -> Result<()> {
    db.execute_batch("SAVEPOINT apple_sync_edit")?;
    match f(db) {
        Ok(()) => {
            db.execute_batch("RELEASE apple_sync_edit")?;
            Ok(())
        }
        Err(error) => {
            db.execute_batch("ROLLBACK TO apple_sync_edit; RELEASE apple_sync_edit")?;
            Err(error)
        }
    }
}

fn notification_scope(root: &std::path::Path) -> String {
    // All profile generations under one root share cleanup. Alternate roots own separate OS requests.
    let bytes = ring::digest::digest(&ring::digest::SHA256, root.as_os_str().as_encoded_bytes());
    bytes.as_ref()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// Board queries use the scheduler's effective next slot, including observed and snoozed signals.
pub(crate) fn next_reminder_tasks(db: &Connection, now: i64) -> Result<Vec<String>> {
    let plan = notification_plan(db, now)?;
    Ok(plan["next"]
        .as_object()
        .context("Missing next reminders")?
        .keys()
        .cloned()
        .collect())
}

fn read_deliveries(profile: &crate::Profile, scope: &str, epoch: &str) -> Result<Value> {
    let delivered = native(
        "notifications-delivered",
        json!({"scope":scope, "epoch":epoch}),
    )?;
    let observed: Vec<_> = delivered
        .as_array()
        .context("Expected delivered notifications")?
        .iter()
        .filter(|row| row["epoch"] == epoch && row["generation"].is_string())
        .collect();
    notifications::observe(&*lock_db(&profile.db)?, &json!(observed))?;
    Ok(delivered)
}

fn refresh(app: &AppHandle) -> Result<()> {
    let profile = app.state::<crate::Profile>();
    let scope = notification_scope(&profile.root.canonicalize()?);
    let epoch = profile.id.to_string();
    let delivered = read_deliveries(&profile, &scope, &epoch)?;
    let mut plan = notification_plan(&*lock_db(&profile.db)?, chrono::Utc::now().timestamp())?;
    plan["scope"] = json!(scope);
    plan["epoch"] = json!(epoch);
    plan["delivered"] = delivered;
    native("notifications-reconcile", plan)?;
    Ok(())
}

fn scan(app: &AppHandle) {
    if let Err(error) = refresh(app) {
        eprintln!("Task notifications: {error}");
    }
}

fn enabled(app: &AppHandle) -> Result<bool> {
    let profile = app.state::<crate::Profile>();
    let db = lock_db(&profile.db)?;
    Ok(setting(&db, sync::ENABLED, "false")? == "true")
}

fn cycle(app: &AppHandle, mode: sync::Mode) -> Result<()> {
    let profile = app.state::<crate::Profile>();
    let generation = GENERATION.load(Ordering::Acquire);
    let interrupted = || {
        GENERATION.load(Ordering::Acquire) != generation
            || profile.restoring.load(Ordering::Acquire)
    };
    let mut changed = false;
    let _ = app.emit("reminders:sync-status", json!({"status":"syncing"}));
    let result =
        sync::select_list(&profile.db, sync::ListAction::Resume, &native).and_then(|list| {
            sync::reconcile(
                &profile.db,
                &list,
                mode,
                &native,
                &mut changed,
                &interrupted,
            )
        });
    if changed {
        let _ = app.emit_to("main", "task:data-changed", ());
        crate::desktop::refresh_tray(app);
        if mode == sync::Mode::Pull {
            scan(app);
        } else {
            signal(Event::Tasks);
        }
    }
    {
        let db = lock_db(&profile.db)?;
        let at = chrono::Utc::now().to_rfc3339();
        write_setting(&db, "reminders.last_attempt", &at)?;
        write_setting(
            &db,
            "reminders.last_error",
            &result
                .as_ref()
                .err()
                .map(ToString::to_string)
                .unwrap_or_default(),
        )?;
        if result.is_ok() {
            write_setting(&db, "reminders.last_success", &at)?;
        }
    }
    let status = match &result {
        Ok(()) => json!({"status":"idle"}),
        Err(error) => json!({"status":"error","message":error.to_string()}),
    };
    let _ = app.emit("reminders:sync-status", status);
    result
}

fn status(app: &AppHandle) -> Result<Value> {
    let authorized = native("access", json!({}))?["authorized"] == true;
    let profile = app.state::<crate::Profile>();
    let db = lock_db(&profile.db)?;
    let (count, last): (i64, Option<String>) = db.query_row(
        "SELECT count(*),max(last_synced_at) FROM reminders_mapping",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let source = setting(&db, sync::SOURCE_ID, "")?;
    let title = setting(&db, sync::SOURCE_TITLE, "")?;
    Ok(
        json!({"sourceId":(!source.is_empty()).then_some(source),"sourceTitle":(!title.is_empty()).then_some(title),
        "hasLinkedList":!setting(&db,sync::LIST_ID,"")?.is_empty(),"enabled":setting(&db,sync::ENABLED,"false")?=="true","authorized":authorized,
        "syncFilter":setting(&db,sync::FILTER,"due_date_only")?,"importEnabled":setting(&db,sync::IMPORT,"true")?=="true",
        "lastSyncAt":Some(setting(&db,"reminders.last_success","")?).filter(|s| !s.is_empty()).or(last),
        "lastError":Some(setting(&db,"reminders.last_error","")?).filter(|s| !s.is_empty()),
        "lastAttemptAt":Some(setting(&db,"reminders.last_attempt","")?).filter(|s| !s.is_empty()),"syncedCount":count}),
    )
}

// A service failure can affect unrelated tasks. Attribute only errors from a specific task.
fn task_sync_error(db: &Connection, service: &str, id: &str, message: Option<&str>) -> Result<()> {
    if let Some(message) = message {
        db.execute("INSERT INTO apple_task_sync_errors(service,task_id,message)
            SELECT ?1,id,?3 FROM tasks WHERE id=?2 ON CONFLICT(service,task_id) DO UPDATE SET message=excluded.message",
            [service, id, message])?;
    } else {
        db.execute(
            "DELETE FROM apple_task_sync_errors WHERE service=? AND task_id=?",
            [service, id],
        )?;
    }
    Ok(())
}

fn task_sync_status(db: &Connection, service: &str, id: &str) -> Result<Value> {
    ensure!(
        db.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?)", [id], |r| r
            .get::<_, bool>(0))?,
        "Task not found: {id}"
    );
    let mut link = match service {
        "reminders" => sync::task_link(db, id)?,
        "calendar" => calendar::task_link(db, id)?,
        _ => bail!("Unknown sync service"),
    };
    let error = db
        .query_row(
            "SELECT message FROM apple_task_sync_errors WHERE service=? AND task_id=?",
            [service, id],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    link["lastError"] = json!(error);
    link["taskId"] = json!(id);
    Ok(link)
}

fn handle(app: &AppHandle, channel: &str, args: &[Value]) -> Result<Value> {
    let profile = app.state::<crate::Profile>();
    let arg = args.first().unwrap_or(&Value::Null);
    if matches!(channel, "cli:sync-on" | "cli:sync-off" | "cli:sync-sources") {
        return cli_sync::configure(channel, arg, |operation, params| {
            handle(app, operation, params)
        });
    }
    if channel == "cli:sync-status" {
        let selected = arg
            .get("service")
            .map(|v| v.as_str().context("Expected service"))
            .transpose()?;
        ensure!(
            matches!(selected, None | Some("calendar" | "reminders")),
            "Unknown sync service"
        );
        let task = arg
            .get("taskId")
            .map(|v| v.as_str().context("Expected task ID"))
            .transpose()?;
        let mut result = json!({});
        for service in ["calendar", "reminders"] {
            if selected.is_some_and(|s| s != service) {
                continue;
            }
            let mut info = if service == "calendar" {
                calendar::handle(&profile.db, "calendar:get-status", &[], &native)
            } else {
                status(app)
            }
            .unwrap_or_else(|e| json!({"error":e.to_string()}));
            if let Some(id) = task {
                info["task"] = task_sync_status(&*lock_db(&profile.db)?, service, id)?;
            }
            result[service] = info;
        }
        return Ok(result);
    }
    if channel.starts_with("calendar:") {
        if channel == "calendar:sync" {
            calendar_cycle(app, calendar::Mode::RetryPending)?;
            return Ok(Value::Null);
        }
        let result = calendar::handle(&profile.db, channel, args, &native)?;
        if (channel == "calendar:toggle" && arg == true) || channel == "calendar:resume" {
            calendar_cycle(app, calendar::Mode::Automatic)?;
        }
        return Ok(result);
    }
    match channel {
        "notifications:coverage" => {
            let scope = notification_scope(&profile.root.canonicalize()?);
            // Inspect the current queue without scheduling or requesting permission.
            let system = native(
                "notifications-diagnostics",
                json!({"scope":scope, "epoch":profile.id.to_string()}),
            )
            .unwrap_or_else(|_| json!({"permission":"unknown"}));
            let db = lock_db(&profile.db)?;
            let plan = notification_plan(&db, chrono::Utc::now().timestamp())?;
            return notifications::report(&db, &plan["next"], &system);
        }
        "notifications:diagnostics" => {
            let scope = notification_scope(&profile.root.canonicalize()?);
            // Reconcile and read back the real system queue; a plan alone cannot confirm registration.
            let error = refresh(app).err().map(|e| e.to_string());
            let delivered = native(
                "notifications-delivered",
                json!({"scope":scope, "epoch":profile.id.to_string()}),
            )
            .unwrap_or(Value::Null);
            let mut snapshot = native(
                "notifications-diagnostics",
                json!({"scope":scope,"epoch":profile.id.to_string()}),
            )
            .unwrap_or_else(|_| json!({"permission":"unknown","pending":[]}));
            let db = lock_db(&profile.db)?;
            let now = chrono::Utc::now().timestamp();
            let plan = notification_plan(&db, now)?;
            snapshot["delivered"] = json!(delivered
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| row["epoch"] == profile.id.to_string())
                .collect::<Vec<_>>());
            snapshot["coverage"] = notifications::report(&db, &plan["next"], &snapshot)?;
            snapshot["planned"] = plan["rows"].clone();
            snapshot["next"] = plan["next"].clone();
            snapshot["enabled"] = json!(setting(&db, "notifications.enabled", "true")? != "false");
            snapshot["lastError"] = json!(error);
            snapshot["history"] = notifications::history(&db, now)?;
            snapshot["lastObserved"] = notifications::last_observed(&db)?;
            return Ok(snapshot);
        }
        "notifications:snooze" => {
            let applied = notifications::snooze(
                &mut *lock_db(&profile.db)?,
                arg,
                chrono::Utc::now().timestamp(),
            )?;
            if applied {
                refresh(app)?;
            }
            return Ok(json!({"applied":applied}));
        }
        "notifications:occurrences" => {
            // Read native observations once per listing without rebuilding the notification queue for every page.
            if arg["cursor"].is_null() {
                let scope = notification_scope(&profile.root.canonicalize()?);
                read_deliveries(&profile, &scope, &profile.id.to_string())?;
            }
            return notifications::occurrences(
                &*lock_db(&profile.db)?,
                arg,
                chrono::Utc::now().timestamp(),
            );
        }
        "notifications:history" => {
            scan(app);
            return notifications::history(&*lock_db(&profile.db)?, chrono::Utc::now().timestamp());
        }
        "notifications:probe-permission" => return native("notifications-probe", json!({})),
        "notifications:fire-test" | "notifications:request-permission" => {
            let op = if channel == "notifications:fire-test" {
                "notifications-test"
            } else {
                if setting(&*lock_db(&profile.db)?, "notifications.enabled", "true")? == "false" {
                    return Ok(json!({"status":"denied"}));
                }
                "notifications-request"
            };
            let response = native(op, json!({"language":profile.setting(crate::UI_LANGUAGE)?}))?;
            refresh(app)?;
            return Ok(response);
        }
        "notifications:open-settings" => {
            native("notifications-settings", json!({}))?;
        }
        "reminders:list-sources" => return native("reminder-sources", json!({})),
        "reminders:request-access" => return native("request", json!({})),
        "reminders:get-status" => return status(app),
        "reminders:toggle" | "reminders:resume" => {
            let resume = channel == "reminders:resume";
            let on = resume || arg.as_bool().context("Expected sync switch")?;
            if resume {
                sync::select_list(&profile.db, sync::ListAction::Resume, &native)?;
            } else if on {
                let source = args
                    .get(1)
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        v.as_str()
                            .filter(|s| !s.is_empty())
                            .context("Expected Reminders account identifier")
                    })
                    .transpose()?;
                if enabled(app)? {
                    let current = setting(&*lock_db(&profile.db)?, sync::SOURCE_ID, "")?;
                    ensure!(
                        source.is_none_or(|s| s == current),
                        "Disable Reminders sync before switching accounts"
                    );
                }
                sync::select_list(&profile.db, sync::ListAction::Connect(source), &native)?;
            }
            write_setting(
                &*lock_db(&profile.db)?,
                sync::ENABLED,
                if on { "true" } else { "false" },
            )?;
            if on {
                cycle(app, sync::Mode::Sync)?;
            } else {
                native("unwatch", json!({}))?;
            }
        }
        "reminders:set-filter" => {
            let value = arg.as_str().context("Expected reminders filter")?;
            ensure!(
                matches!(value, "all" | "today" | "due_date_only"),
                "Invalid reminders filter"
            );
            write_setting(&*lock_db(&profile.db)?, sync::FILTER, value)?;
            if enabled(app)? {
                cycle(app, sync::Mode::Filter)?;
            }
        }
        "reminders:set-import" => {
            let on = arg.as_bool().context("Expected import switch")?;
            write_setting(
                &*lock_db(&profile.db)?,
                sync::IMPORT,
                if on { "true" } else { "false" },
            )?;
        }
        "reminders:force-sync" | "reminders:pull-only" => {
            ensure!(enabled(app)?, "Reminders sync is not active");
            cycle(
                app,
                if channel.ends_with("pull-only") {
                    sync::Mode::Pull
                } else {
                    sync::Mode::Force
                },
            )?;
        }
        _ => bail!("Unknown Apple command: {channel}"),
    }
    Ok(Value::Null)
}

fn calendar_cycle(app: &AppHandle, mode: calendar::Mode) -> Result<()> {
    let profile = app.state::<crate::Profile>();
    let generation = CALENDAR_GENERATION.load(Ordering::Acquire);
    let interrupted = || {
        CALENDAR_GENERATION.load(Ordering::Acquire) != generation
            || profile.restoring.load(Ordering::Acquire)
    };
    let mut changed = false;
    let _ = app.emit("calendar:sync-status", json!({"status":"syncing"}));
    let result = calendar::reconcile(
        &profile.db,
        &native,
        &interrupted,
        &mut changed,
        chrono::Utc::now(),
        mode,
    );
    let error = result.as_ref().err().map(|e| e.to_string());
    calendar::record_error(&*lock_db(&profile.db)?, error.as_deref())?;
    if changed {
        crate::tasks_changed(app);
    }
    let _ = app.emit(
        "calendar:sync-status",
        match error {
            Some(message) => json!({"status":"error","message":message}),
            None => json!({"status":"idle"}),
        },
    );
    result
}

fn background_sync(app: &AppHandle) {
    let profile = app.state::<crate::Profile>();
    if lock_db(&profile.db)
        .and_then(|db| calendar::enabled(&db))
        .unwrap_or(false)
    {
        if let Err(error) = calendar_cycle(app, calendar::Mode::Automatic) {
            eprintln!("Calendar sync: {error}");
        }
    }
    // Calendar may clear deadlines before Reminders reconciles its due-date filter.
    if enabled(app).unwrap_or(false) {
        if let Err(error) = cycle(app, sync::Mode::Sync) {
            eprintln!("Reminders sync: {error}");
        }
    }
}

fn navigate(app: &AppHandle, target: &Value) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.set_focus();
    }
    let _ = app.emit_to("main", "task:navigate", target);
}

fn worker(app: AppHandle, events: mpsc::Receiver<Event>) {
    let mut suspended = false;
    let mut navigation_ready = false;
    let mut early_click: Option<Value> = None;
    let mut push = None;
    let mut pull = None;
    let startup = Instant::now();
    let mut poll = startup + PUSH_DELAY;
    let mut rescan = startup + PULL_DELAY;
    loop {
        // Drain callbacks first; a cold-start action must not wait behind an EventKit sync.
        let next = [Some(poll), Some(rescan), push, pull]
            .into_iter()
            .flatten()
            .min()
            .unwrap();
        let event = match events.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let now = Instant::now();
                if rescan <= now {
                    if !suspended {
                        scan(&app);
                    }
                    rescan = now + SCAN;
                } else {
                    if !suspended {
                        background_sync(&app);
                    }
                    push = None;
                    pull = None;
                    poll = now + POLL;
                }
                continue;
            }
        };
        match event {
            Event::Resume => {
                suspended = false;
                poll = Instant::now();
                rescan = poll;
            }
            Event::Suspend(reply) => {
                suspended = true;
                let _ = native("unwatch", json!({}));
                let _ = native("calendar-unwatch", json!({}));
                let _ = reply.send(Ok(Value::Null));
            }
            Event::Command(channel, _, reply) if channel == "notifications:navigation-ready" => {
                navigation_ready = true;
                if let Some(id) = early_click.take() {
                    navigate(&app, &id);
                }
                let _ = reply.send(Ok(Value::Null));
            }
            Event::Command(channel, args, reply) => {
                let result = if suspended {
                    Err(anyhow!("Profile restore in progress"))
                } else {
                    handle(&app, &channel, &args)
                };
                let _ = reply.send(result.map_err(|e| e.to_string()));
            }
            Event::Language if !suspended => rescan = Instant::now(),
            Event::Tasks if !suspended => {
                rescan = Instant::now();
                push = Some(rescan + PUSH_DELAY);
            }
            Event::Focus if !suspended => {
                rescan = Instant::now();
                pull = Some(rescan + PULL_DELAY);
            }
            Event::Store if !suspended => {
                pull = Some(Instant::now() + PULL_DELAY);
            }
            Event::Click(payload, _completion) if !suspended => {
                let profile = app.state::<crate::Profile>();
                let Ok(root) = profile.root.canonicalize() else {
                    continue;
                };
                if payload["scope"] != notification_scope(&root) {
                    continue;
                }
                if payload["epoch"] != profile.id.to_string() {
                    continue;
                }
                let mut message = None;
                // Handle cold-start actions against the open generation before the UI is ready.
                if payload["action"].is_string() {
                    if profile.restoring.load(Ordering::Acquire) {
                        continue;
                    }
                    match lock_db(&profile.db).and_then(|mut db| {
                        notifications::act(&mut db, &payload, chrono::Utc::now().timestamp())
                    }) {
                        Ok(true) => {
                            crate::tasks_changed(&app);
                            continue;
                        }
                        Ok(false) => continue,
                        // A parent with active children needs the ordinary task completion UI.
                        Err(error) => message = Some(error.to_string()),
                    }
                } else if payload["generation"].is_string() {
                    let _ = lock_db(&profile.db)
                        .and_then(|db| notifications::observe(&db, &json!([payload])));
                }
                if payload["observed"] == true {
                    continue;
                }
                let target = if let Some(task) = payload["id"].as_str() {
                    json!({"taskId":task, "message":message})
                } else if payload["view"] == "today" {
                    json!({"view":"today"})
                } else {
                    continue;
                };
                if navigation_ready {
                    navigate(&app, &target);
                } else {
                    early_click = Some(target);
                }
            }
            _ => {}
        }
    }
}

pub fn start(app: &AppHandle) {
    let (tx, rx) = mpsc::channel();
    if EVENTS.set(tx).is_err() {
        signal(Event::Resume);
        return;
    }
    #[cfg(target_os = "macos")]
    {
        extern "C" fn change() {
            signal(Event::Store);
        }
        extern "C" fn click(id: *const c_char) {
            if id.is_null() {
                return;
            }
            let Ok(payload) =
                (unsafe { serde_json::from_slice::<Value>(CStr::from_ptr(id).to_bytes()) })
            else {
                return;
            };
            if payload["action"].is_string() {
                let (completion, finished) = mpsc::channel();
                signal(Event::Click(payload, Some(completion)));
                // Dropping the sender on every worker exit path releases the Swift completion handler.
                let _ = finished.recv_timeout(Duration::from_secs(8));
            } else {
                signal(Event::Click(payload, None));
            }
        }
        // Register early so macOS can forward notification clicks at launch.
        unsafe { takt_apple_observe(change, click) };
    }
    let app = app.clone();
    std::thread::spawn(move || worker(app, rx));
}

pub(super) fn language_changed() {
    signal(Event::Language);
}

pub fn tasks_changed(_: &AppHandle) {
    signal(Event::Tasks);
}
pub fn focused(_: &AppHandle) {
    signal(Event::Focus);
}

pub async fn suspend(_: &AppHandle) -> Result<(), String> {
    GENERATION.fetch_add(1, Ordering::AcqRel);
    CALENDAR_GENERATION.fetch_add(1, Ordering::AcqRel);
    let (tx, rx) = oneshot::channel();
    EVENTS
        .get()
        .ok_or("Apple worker not initialized")?
        .send(Event::Suspend(tx))
        .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())??;
    Ok(())
}

pub async fn dispatch(_: &AppHandle, channel: &str, args: &[Value]) -> Result<Value, String> {
    // Interrupt only the disabled service, including when a CLI request is queued behind a sync.
    let disabling = if channel == "cli:sync-off" {
        args.first().and_then(|v| v["service"].as_str())
    } else if args.first().and_then(Value::as_bool) == Some(false) {
        channel.strip_suffix(":toggle")
    } else {
        None
    };
    match disabling {
        Some("reminders") => {
            GENERATION.fetch_add(1, Ordering::AcqRel);
        }
        Some("calendar") => {
            CALENDAR_GENERATION.fetch_add(1, Ordering::AcqRel);
        }
        _ => {}
    }
    let (tx, rx) = oneshot::channel();
    EVENTS
        .get()
        .ok_or("Apple worker not initialized")?
        .send(Event::Command(channel.to_string(), args.to_vec(), tx))
        .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())?
}
