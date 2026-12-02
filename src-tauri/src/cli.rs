//! Same-user companion commands. The desktop process remains the sole owner of its profile.
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

pub(super) const BACKGROUND: &str = "--cli-background";
const MAX_REQUEST: u64 = 1024 * 1024;
const UPLOAD_FRAME: u64 = crate::files::MAX_BYTES.div_ceil(3) * 4 + MAX_REQUEST;
const IO_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    channel: String,
    args: Vec<Value>,
    #[serde(default, rename = "requestId")]
    request_id: Option<String>,
}

fn allowed(channel: &str) -> bool {
    matches!(
        channel,
        "task:create"
            | "task:update"
            | "task:add-reminder-rule"
            | "task:remove-reminder-rule"
            | "task:bulk-change"
            | "task:list"
            | "task:get"
            | "task:complete"
            | "task:delete"
            | "task:restore"
            | "task:trash"
            | "task:reopen"
            | "task:skip"
            | "task:series"
            | "search:query"
            | "task:undo-last-user-action"
            | "task:redo-last-user-action"
            | "cli:capture-save"
            | "cli:capture-forget"
            | "cli:capture-get"
            | "cli:capture-list"
            | "cli:capture-apply"
            | "cli:capture-link"
            | "review:submit"
            | "review:apply"
            | "review:dismiss"
            | "review:get"
            | "review:list"
            | "review:snapshot"
            | "review:schedule"
            | "review:run"
            | "cli:anchor"
            | "cli:batch"
            | "cli:batch-preview"
            | "cli:history"
            | "cli:history-head"
            | "cli:profile"
            | "cli:doctor"
            | "cli:sync-status"
            | "cli:sync-on"
            | "cli:sync-off"
            | "cli:sync-sources"
            | "cli:board-schedule"
            | "cli:set-board-schedule"
            | "reminders:force-sync"
            | "calendar:sync"
            | "cli:attachment-add"
            | "cli:attachment-remove-task"
            | "cli:attachment-list-note"
            | "cli:attachment-remove-note"
            | "attachment:list-by-task"
            | "attachment:read"
            | "notes:append-text"
            | "notes:replace-text"
            | "notes:edit-block"
            | "notes:archive"
            | "notes:restore"
            | "notifications:history"
            | "notifications:occurrences"
            | "notifications:coverage"
            | "notifications:snooze"
            | "backup:cli-list"
            | "backup:create"
            | "backup:offsite-create"
            | "backup:cli-verify"
            | "backup:cli-restore"
            | "notes:list"
            | "notes:create"
            | "notes:read-markdown"
            | "notes:blocks"
    )
}

async fn read_request(stream: &mut UnixStream) -> Result<Request> {
    // Limit both size and time before dispatch, including clients that never end their line.
    let mut line = Vec::new();
    tokio::time::timeout(
        IO_TIMEOUT,
        BufReader::new(stream)
            .take(UPLOAD_FRAME + 1)
            .read_until(b'\n', &mut line),
    )
    .await??;
    ensure!(
        line.len() as u64 <= UPLOAD_FRAME && line.last() == Some(&b'\n'),
        "Invalid or oversized CLI request"
    );
    let request: Request = serde_json::from_slice(&line)?;
    ensure!(
        allowed(&request.channel),
        "Command unavailable through Takt CLI"
    );
    ensure!(
        request.channel == "cli:attachment-add" || line.len() as u64 <= MAX_REQUEST,
        "Command exceeds 1 MiB"
    );
    if request.request_id.is_some() {
        ensure!(
            crate::is_task_write(&request.channel)
                || matches!(
                    request.channel.as_str(),
                    "review:submit"
                        | "review:apply"
                        | "review:dismiss"
                        | "cli:batch"
                        | "cli:capture-save"
                        | "cli:capture-apply"
                        | "cli:capture-link"
                        | "cli:capture-forget"
                        | "backup:cli-restore"
                        | "notes:create"
                        | "notes:append-text"
                        | "notes:replace-text"
                        | "notes:edit-block"
                        | "notes:archive"
                        | "notes:restore"
                        | "cli:attachment-add"
                        | "cli:attachment-remove-task"
                        | "cli:attachment-remove-note"
                ),
            "Request ID unsupported for this command"
        );
    }
    Ok(request)
}

async fn dispatch(app: &AppHandle, request: Request) -> Result<Value> {
    let channel = request.channel.as_str();
    let args = &request.args;
    let profile = app.state::<crate::Profile>();
    let _operation = profile.operations.read().await;
    ensure!(
        !profile.restoring.load(std::sync::atomic::Ordering::Acquire),
        "Profile restoration in progress"
    );
    if channel.starts_with("review:") {
        return crate::chat::review(app, channel, args, request.request_id.as_deref()).await;
    }
    if matches!(channel, "cli:profile" | "cli:doctor") {
        let mut info = json!({"version":env!("CARGO_PKG_VERSION"),"profileId":profile.id,"root":profile.root,"generation":profile.dir});
        if channel == "cli:doctor" {
            info["shortcuts"] = crate::desktop::shortcut_status(app)
                .unwrap_or_else(|error| json!({"error":error.to_string()}));
            // Keep each subsystem's diagnosis even when another service is unavailable.
            for (name, operation) in [
                ("notifications", "notifications:diagnostics"),
                ("reminders", "reminders:get-status"),
                ("calendar", "calendar:get-status"),
            ] {
                info[name] = crate::apple::dispatch(app, operation, &[])
                    .await
                    .unwrap_or_else(|error| json!({"error":error}));
            }
        }
        return Ok(info);
    }
    if channel.starts_with("notifications:")
        || matches!(
            channel,
            "cli:sync-status"
                | "cli:sync-on"
                | "cli:sync-off"
                | "cli:sync-sources"
                | "calendar:sync"
                | "reminders:force-sync"
        )
    {
        return crate::apple::dispatch(app, channel, args)
            .await
            .map_err(anyhow::Error::msg);
    }
    if channel.starts_with("backup:") {
        return crate::backup::dispatch(app, channel, args).await;
    }
    if channel.starts_with("attachment:") {
        return crate::files::dispatch(&profile, channel, args).await;
    }
    let value = crate::domain::dispatch_cli(
        &mut *profile.connection()?,
        &profile.dir,
        channel,
        args,
        request.request_id.as_deref(),
    )?;
    if channel == "cli:set-board-schedule" {
        crate::apple::tasks_changed(app);
    }
    if crate::is_task_write(channel)
        || matches!(
            channel,
            "cli:batch" | "cli:capture-apply" | "cli:attachment-add" | "cli:attachment-remove-task"
        )
    {
        crate::tasks_changed(app);
    }
    if matches!(
        channel,
        "notes:create"
            | "notes:replace-text"
            | "notes:edit-block"
            | "notes:append-text"
            | "notes:archive"
            | "notes:restore"
            | "cli:attachment-add"
            | "cli:attachment-remove-note"
    ) {
        let _ = app.emit_to("main", "notes:data-changed", ());
    }
    Ok(value)
}

async fn serve(app: &AppHandle, mut stream: UnixStream) -> Result<()> {
    let mut restart = false;
    let result = async {
        let mut request = read_request(&mut stream).await?;
        if request.channel == "backup:cli-restore" {
            let req = request
                .args
                .first_mut()
                .and_then(Value::as_object_mut)
                .context("Expected restore options")?;
            req.remove("requestId");
            if let Some(key) = request.request_id {
                req.insert("requestId".into(), json!(key));
            }
            let (value, needs_restart) =
                crate::restore_profile(app, &request.channel, &request.args).await?;
            restart = needs_restart;
            return Ok(value);
        }
        let value = dispatch(app, request).await?;
        Ok::<_, anyhow::Error>(value)
    }
    .await;
    let reply = match result {
        Ok(value) => json!({"result":value}),
        Err(error) => json!({"error":error.to_string()}),
    };
    let mut bytes = serde_json::to_vec(&reply)?;
    bytes.push(b'\n');
    let written = tokio::time::timeout(IO_TIMEOUT, stream.write_all(&bytes)).await;
    if restart {
        app.state::<crate::Profile>().release_for_restart();
        app.request_restart();
    }
    written??;
    Ok(())
}

struct SocketDir(std::sync::Mutex<Option<tempfile::TempDir>>);

pub(super) fn start(app: &AppHandle) -> Result<()> {
    // A private short path fits Darwin's sockaddr_un even with a long profile path.
    let dir = tempfile::Builder::new()
        .prefix("takt-cli-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let path = dir.path().join("cli.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;

    // Only the profile lock owner can publish; a restore successor atomically replaces this pointer.
    let root = &app.state::<crate::Profile>().root;
    let mut endpoint = tempfile::NamedTempFile::new_in(root)?;
    writeln!(endpoint, "{}", path.display())?;
    endpoint
        .persist(root.join("cli-endpoint"))
        .context("Publish Takt CLI endpoint")?;
    app.manage(SocketDir(std::sync::Mutex::new(Some(dir))));
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = listen(app, listener).await {
            eprintln!("Takt CLI listener: {error}");
        }
    });
    Ok(())
}

async fn listen(app: AppHandle, listener: std::os::unix::net::UnixListener) -> std::io::Result<()> {
    let listener = UnixListener::from_std(listener)?;
    loop {
        let (stream, _) = listener.accept().await?;
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            let _ = serve(&handle, stream).await;
        });
    }
}

pub(super) fn stop(app: &AppHandle) {
    if let Some(dir) = app.try_state::<SocketDir>() {
        dir.0.lock().unwrap().take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn validates_before_dispatch() {
        for (frame, accepted) in [
            (r#"{"channel":"task:list","args":[]}"#, true),
            (r#"{"channel":"api-keys:get","args":[]}"#, false),
            (r#"{"channel":"settings:set","args":[]}"#, false),
            (r#"{"channel":"chat:send","args":[]}"#, false),
        ] {
            let (mut client, mut server) = UnixStream::pair().unwrap();
            client
                .write_all(format!("{frame}\n").as_bytes())
                .await
                .unwrap();
            assert_eq!(read_request(&mut server).await.is_ok(), accepted);
        }
    }
}
