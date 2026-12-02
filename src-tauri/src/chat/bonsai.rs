//! Run PrismML on demand and keep the OpenAI-compatible transport private to this user.
use super::{store, Result};
use reqwest::Client;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tempfile::TempDir;
use tokio::sync::{OwnedRwLockReadGuard, RwLock};

pub(super) struct Model {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    weights: &'static str,
    install_arg: &'static str,
    bytes: u64,
}

const SETTINGS_KEY: &str = "bonsai.9b.generation";
const MAX_DRAFT_TOKENS: u8 = 16;
const VOCAB_SIZE: u32 = 248_320;

// One persisted record keeps decoding controls consistent across a chat turn.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Settings {
    mtp: bool,
    draft_tokens: u8,
    top_k: u32,
    top_p: f64,
    temperature: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mtp: false,
            draft_tokens: 2,
            top_k: 20,
            top_p: 0.8,
            temperature: 0.7,
        }
    }
}

impl Settings {
    fn validate(self) -> Result<Self> {
        if !(1..=MAX_DRAFT_TOKENS).contains(&self.draft_tokens) {
            return Err(format!("Draft tokens must be between 1 and {MAX_DRAFT_TOKENS}.").into());
        }
        if self.top_k > VOCAB_SIZE {
            return Err(format!("Top K must be between 0 and {VOCAB_SIZE}.").into());
        }
        if !(0.0..=1.0).contains(&self.top_p) || !(0.0..=2.0).contains(&self.temperature) {
            return Err("Top P must be between 0 and 1 and temperature between 0 and 2.".into());
        }
        Ok(self)
    }

    pub(super) fn load(db: &Connection) -> Result<Self> {
        let saved = store::setting(db, SETTINGS_KEY, "")?;
        if saved.is_empty() {
            return Ok(Self::default());
        }
        serde_json::from_str::<Self>(&saved)?.validate()
    }

    pub(super) fn save(self, db: &Connection) -> Result<()> {
        store::set(db, SETTINGS_KEY, &serde_json::to_string(&self.validate()?)?)
    }

    pub(super) fn sampling(self, body: &mut serde_json::Value) {
        body["temperature"] = self.temperature.into();
        body["top_k"] = self.top_k.into();
        body["top_p"] = self.top_p.into();
    }

    pub(super) fn depth(self) -> u8 {
        if self.mtp {
            self.draft_tokens
        } else {
            0
        }
    }
}

// Keep the original PQ2 identifier so an existing selection survives this catalog change.
pub(super) const SMALL: Model = Model {
    id: "ternary-bonsai-2-9b",
    label: "Ternary Bonsai 2 9B PQ2_0",
    weights: "Ternary-Bonsai-2-9B-PQ2_0-MTP-Q8_0.gguf",
    install_arg: "9b",
    bytes: 2_675_410_720,
};
pub(super) const MODELS: &[Model] = &[
    SMALL,
    Model {
        id: "ternary-bonsai-2-9b-ptq1_0",
        label: "Ternary Bonsai 2 9B PTQ1_0",
        weights: "Ternary-Bonsai-2-9B-PTQ1_0.gguf",
        install_arg: "9b-ptq1_0",
        bytes: 1_997_486_976,
    },
];

pub(super) fn find(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.id == id)
}

pub(super) const BASE: &str = "http://localhost/v1";
const BINARY: &str = "prism-b12220-41c86f7/llama-server";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(120);

// Models belong to this installation, independent of the currently open task profile.
pub(super) fn directory(app: &AppHandle) -> Result<PathBuf> {
    Ok(app.path().app_data_dir()?.join("bonsai"))
}

impl Model {
    pub(super) fn installed(&self, dir: &Path) -> bool {
        dir.join(BINARY).is_file()
            && dir
                .join(self.weights)
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() == self.bytes)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Launch {
    id: &'static str,
    depth: u8,
}

impl Launch {
    fn new(model: &Model, depth: u8) -> Self {
        // Only PQ2 ships an MTP head. Keep the saved depth for the next PQ2 launch.
        Self {
            id: model.id,
            depth: if model.id == SMALL.id { depth } else { 0 },
        }
    }
}

struct Server {
    launch: Launch,
    child: Child,
    client: Client,
    _socket_dir: TempDir,
}

impl Server {
    fn start(dir: &Path, model: &Model, launch: Launch) -> Result<Self> {
        let binary = dir.join(BINARY);
        let weights = dir.join(model.weights);
        if !model.installed(dir) {
            return Err(format!(
                "Install {} in Settings → Assistant → Model first.",
                model.label
            )
            .into());
        }

        // A short, owner-only directory fits Darwin's Unix socket path limit.
        let socket_dir = tempfile::Builder::new()
            .prefix("takt-bonsai-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        let socket = socket_dir.path().join("model.sock");
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .read_timeout(Duration::from_secs(120))
            .unix_socket(socket.clone())
            .build()?;
        let mut command = Command::new(binary);
        if launch.depth == 0 {
            command.args(["--spec-type", "none"]);
        } else {
            command
                .args(["--spec-type", "draft-mtp", "--spec-draft-n-max"])
                .arg(launch.depth.to_string());
        }
        let child = command
            .arg("-m")
            .arg(weights)
            .arg("--host")
            .arg(socket)
            .args([
                "--alias",
                model.id,
                "--offline",
                "--no-webui",
                "--log-disable",
            ])
            .args(["-ngl", "99", "-fa", "on", "-c", "16384", "-np", "1"])
            .args(["--spec-draft-n-min", "0", "--sleep-idle-seconds", "300"])
            .args([
                "--spec-draft-p-min",
                "0",
                "--reasoning",
                "off",
                "--chat-template-kwargs",
                r#"{"enable_thinking":false}"#,
                "--min-p",
                "0",
                "--presence-penalty",
                "1.5",
                "--repeat-penalty",
                "1.0",
                "--repeat-last-n",
                "64",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            launch,
            child,
            client,
            _socket_dir: socket_dir,
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
pub(super) struct State {
    installer: tokio::sync::Mutex<()>,
    server: Mutex<Option<Server>>,
    leases: Arc<RwLock<()>>,
    stopping: AtomicBool,
}

impl State {
    pub(super) fn installation(&self, dir: &Path, model: &Model) -> serde_json::Value {
        serde_json::json!({
            "modelId": model.id,
            "modelPath": dir.join(model.weights),
            "runtimePath": dir.join(BINARY),
            "installed": model.installed(dir),
            "installing": self.installer.try_lock().is_err(),
        })
    }

    pub(super) async fn install(&self, app: &AppHandle, model: &'static Model) -> Result<()> {
        // The two models share one runtime and the packaged, checksum-pinned installer.
        let _install = self
            .installer
            .try_lock()
            .map_err(|_| "A Bonsai installation is already running.")?;
        let script = app.path().resource_dir()?.join("install-bonsai.sh");
        let dir = directory(app)?;
        let result = tauri::async_runtime::spawn_blocking(move || {
            Command::new("/bin/bash")
                .arg(script)
                .arg(model.install_arg)
                .arg(dir)
                .stdin(Stdio::null())
                .output()
        })
        .await??;
        if !result.status.success() {
            let error = String::from_utf8_lossy(&result.stderr);
            return Err(format!(
                "Bonsai installation failed ({}). {}",
                result.status,
                error.trim()
            )
            .into());
        }
        Ok(())
    }

    fn running(&self, desired: Launch) -> Result<Option<(u32, Client)>> {
        let mut slot = self.server.lock().unwrap();
        let Some(server) = slot.as_mut() else {
            return Ok(None);
        };
        if server.launch != desired || server.child.try_wait()?.is_some() {
            return Ok(None);
        }
        Ok(Some((server.child.id(), server.client.clone())))
    }

    fn replace(&self, dir: &Path, model: &Model, launch: Launch) -> Result<(u32, Client)> {
        let mut slot = self.server.lock().unwrap();
        // Reap the previous Metal process before allocating another model.
        slot.take();
        if self.stopping.load(Ordering::Acquire) {
            return Err("Bonsai stopped.".into());
        }
        let next = Server::start(dir, model, launch)?;
        let connection = (next.child.id(), next.client.clone());
        *slot = Some(next);
        Ok(connection)
    }

    async fn ready(&self, pid: u32, client: &Client) -> Result<()> {
        let deadline = Instant::now() + STARTUP_TIMEOUT;
        loop {
            let health = client
                .get("http://localhost/health")
                .timeout(Duration::from_secs(2))
                .send()
                .await;
            if health.is_ok_and(|r| r.status().is_success()) {
                return Ok(());
            }
            {
                let mut slot = self.server.lock().unwrap();
                let server = slot
                    .as_mut()
                    .filter(|s| s.child.id() == pid)
                    .ok_or("Bonsai stopped.")?;
                if let Some(status) = server.child.try_wait()? {
                    slot.take();
                    return Err(format!("Bonsai exited during startup ({status}).").into());
                }
                if Instant::now() >= deadline {
                    slot.take();
                    return Err("Bonsai did not become ready in two minutes.".into());
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    pub(super) async fn connect(
        &self,
        dir: &Path,
        id: &str,
        depth: u8,
    ) -> Result<(Client, OwnedRwLockReadGuard<()>)> {
        let model = find(id).ok_or("Unknown Bonsai model.")?;
        let launch = Launch::new(model, depth);
        let lease = self.leases.clone().read_owned().await;
        let ((pid, client), lease) = if let Some(connection) = self.running(launch)? {
            (connection, lease)
        } else {
            drop(lease);
            let exclusive = self.leases.clone().write_owned().await;
            // Another caller may have already started this exact configuration.
            let connection = match self.running(launch)? {
                Some(running) => running,
                None => self.replace(dir, model, launch)?,
            };
            (connection, exclusive.downgrade())
        };
        self.ready(pid, &client).await?;
        Ok((client, lease))
    }

    pub(super) async fn reload(&self, dir: &Path, id: &str, depth: u8) -> Result<()> {
        let model = find(id).ok_or("Unknown Bonsai model.")?;
        let _exclusive = self.leases.write().await;
        let (pid, client) = self.replace(dir, model, Launch::new(model, depth))?;
        self.ready(pid, &client).await
    }

    pub(super) async fn unload(&self) {
        let _exclusive = self.leases.write().await;
        self.server.lock().unwrap().take();
    }

    pub(super) fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
        self.server.lock().unwrap().take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn only_pq2_has_draft_tokens() {
        let ptq = &MODELS[1];
        assert_eq!(Launch::new(ptq, 3).depth, 0);
        assert_eq!(Launch::new(&SMALL, 3).depth, 3);
    }

    #[tokio::test]
    async fn changes_wait_for_all_turns() {
        let state = State::default();
        let first = state.leases.read().await;
        let second = state.leases.read().await;
        let dir = tempfile::tempdir().unwrap();
        let mut reload = Box::pin(state.reload(dir.path(), SMALL.id, 0));
        let mut unload = Box::pin(state.unload());

        // Both lifecycle operations must wait until the last turn releases its lease.
        assert!(reload.as_mut().now_or_never().is_none());
        assert!(unload.as_mut().now_or_never().is_none());
        drop(first);
        assert!(reload.as_mut().now_or_never().is_none());
        drop(second);
        assert!(reload
            .await
            .unwrap_err()
            .to_string()
            .contains("Settings → Assistant"));
        unload.await;
    }
}
