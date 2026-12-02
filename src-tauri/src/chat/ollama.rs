use super::{
    field,
    provider::{checked, client, lines},
    store, Result,
};
use futures_util::future::join_all;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter};
use tokio::sync::watch;

pub(super) fn base_url(db: &Connection) -> Result<String> {
    let saved = store::setting(db, "ai_ollama_base_url", "")?;
    let env = std::env::var("OLLAMA_HOST").unwrap_or_default();
    let raw = [saved.as_str(), env.as_str(), "http://localhost:11434"]
        .into_iter()
        .map(str::trim)
        .find(|u| !u.is_empty())
        .unwrap();
    let url = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("http://{raw}")
    };
    let checked = reqwest::Url::parse(&url)?;
    if !matches!(checked.scheme(), "https" | "http") {
        return Err("Ollama requires an HTTP URL.".into());
    }
    Ok(url.trim_end_matches('/').into())
}
#[derive(Default)]
pub(super) struct State {
    selected: tokio::sync::Mutex<Option<(String, String)>>,
    pull: Mutex<Option<(String, watch::Sender<bool>)>>,
    warm: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Option<Instant>>>>>,
}
// Automatic lifecycle requests are limited to an Ollama daemon on this Mac.
pub(super) fn is_local(base: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(base) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    host.trim_end_matches('.').eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

async fn residency(base: &str, model: &str, keep_alive: Value) -> Result<()> {
    checked(
        client()?
            .post(format!("{base}/api/chat"))
            .json(&json!({"model":model,"messages":[],"keep_alive":keep_alive,"stream":false}))
            .timeout(Duration::from_secs(120))
            .send()
            .await?,
    )
    .await?;
    Ok(())
}

impl State {
    // Change residency only for the selected local model. Other Ollama clients share the daemon.
    pub(super) async fn select(
        &self,
        desired: Option<(String, String)>,
        mode: super::ModelLoad,
    ) -> Result<()> {
        let mut current = self.selected.lock().await;
        if *current == desired && mode != super::ModelLoad::Reload {
            return Ok(());
        }
        if let Some((base, model)) = current.as_ref() {
            if *current != desired {
                if let Err(error) = residency(base, model, json!(0)).await {
                    eprintln!("Unload previous Ollama model: {error}");
                }
                *current = None;
            }
        }
        if let Some((base, model)) = desired.as_ref() {
            if mode == super::ModelLoad::Reload {
                residency(base, model, json!(0)).await?;
                *current = None;
            }
            residency(base, model, json!("30m")).await?;
        }
        *current = desired;
        Ok(())
    }
}

async fn detect(base: &str) -> Result<Value> {
    let client = client()?;
    let mut result = json!({"status":"ready","baseUrl":base,"models":[],"defaultModelName":null});
    let tags = async {
        checked(
            client
                .get(format!("{base}/api/tags"))
                .timeout(Duration::from_secs(5))
                .send()
                .await?,
        )
        .await?
        .json::<Value>()
        .await
        .map_err(Into::into)
    };
    let tags: Result<Value> = tags.await;
    let Ok(tags) = tags else {
        let installed = [
            "/Applications/Ollama.app",
            "/opt/homebrew/bin/ollama",
            "/usr/local/bin/ollama",
            "/usr/bin/ollama",
        ]
        .iter()
        .any(|p| Path::new(p).exists());
        result["status"] = if installed {
            "not_running"
        } else {
            "not_installed"
        }
        .into();
        return Ok(result);
    };
    let entries = tags["models"].as_array().cloned().unwrap_or_default();
    let jobs=entries.iter().filter_map(|m|{
        let name=m["name"].as_str()?;let http=&client;
        Some(async move{
            let show=http.post(format!("{base}/api/show")).json(&json!({"name":name})).timeout(Duration::from_secs(3)).send().await;
            let data=match show{Ok(r)=>r.json::<Value>().await.unwrap_or_default(),Err(_)=>Value::Null};
            json!({"name":name,"size":m["size"].as_u64().unwrap_or(0),"parameterSize":m["details"]["parameter_size"].as_str().unwrap_or(""),"family":m["details"]["family"].as_str().unwrap_or(""),"quantization":m["details"]["quantization_level"].as_str().unwrap_or(""),"supportsTools":data["capabilities"].as_array().is_some_and(|c|c.contains(&json!("tools")))})
        })
    });
    let models = join_all(jobs).await;
    result["defaultModelName"] = models
        .first()
        .map(|m| m["name"].clone())
        .unwrap_or_default();
    result["models"] = models.into();
    Ok(result)
}
async fn pull(base: &str, model: &str, emit: impl Fn(Value)) -> Result<()> {
    emit(json!({"model":model,"status":"pulling manifest"}));
    let r = checked(
        client()?
            .post(format!("{base}/api/pull"))
            .json(&json!({"name":model,"stream":true}))
            .send()
            .await?,
    )
    .await?;
    let mut done = false;
    lines(r, |line| {
        if line.trim().is_empty() {
            return Ok(());
        }
        let mut v: Value = serde_json::from_str(line)?;
        if let Some(e) = v["error"].as_str() {
            return Err(e.to_owned().into());
        }
        if let (Some(total), Some(completed)) = (v["total"].as_f64(), v["completed"].as_f64()) {
            if total > 0. {
                v["percent"] = json!((completed / total * 100.).round() as i64);
            }
        }
        v["model"] = model.into();
        done |= v["status"] == "success";
        emit(v);
        Ok(())
    })
    .await?;
    if !done {
        return Err("Ollama pull ended before completion.".into());
    }
    Ok(())
}
pub(super) async fn route(
    app: &AppHandle,
    state: &State,
    base: &str,
    channel: &str,
    r: &Value,
) -> Result<Value> {
    match channel {
        "ollama:status" => detect(base).await,
        "ollama:warmup" => {
            let model = field(r, "modelId")?;
            let url = r["baseUrl"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(base)
                .trim_end_matches('/');
            let gate = state
                .warm
                .lock()
                .unwrap()
                .entry(format!("{url}/{model}"))
                .or_default()
                .clone();
            let mut last = gate.lock().await;
            if last.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
                return Ok(json!({"ok":true}));
            }
            let result = residency(url, model, json!("30m")).await;
            match result {
                Ok(()) => {
                    *last = Some(Instant::now());
                    Ok(json!({"ok":true}))
                }
                Err(e) => Ok(json!({"ok":false,"error":e.to_string()})),
            }
        }
        "ollama:pull-cancel" => {
            if let Some((_, tx)) = state.pull.lock().unwrap().as_ref() {
                let _ = tx.send(true);
            }
            Ok(Value::Null)
        }
        "ollama:pull" => {
            let model = field(r, "model")?;
            let (tx, mut cancel) = watch::channel(false);
            {
                let mut active = state.pull.lock().unwrap();
                if let Some((name, _)) = active.as_ref() {
                    return Ok(
                        json!({"ok":false,"model":model,"error":format!("Already pulling {name}. Cancel it first.")}),
                    );
                }
                *active = Some((model.to_owned(), tx));
            }
            let emit = |v: Value| {
                let _ = app.emit_to("main", "ollama:pull-progress", v);
            };
            let result = tokio::select! {biased;_=cancel.changed()=>Err("Pull cancelled".into()),result=pull(base,model,emit)=>result};
            *state.pull.lock().unwrap() = None;
            match result {
                Ok(()) => Ok(json!({"ok":true,"model":model})),
                Err(e) => {
                    emit(json!({"model":model,"status":"error","error":e.to_string()}));
                    Ok(json!({"ok":false,"model":model,"error":e.to_string()}))
                }
            }
        }
        _ => Err("Unknown Ollama channel.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::tests::peer;
    #[test]
    fn only_loopback_is_local() {
        for host in ["localhost.", "127.1.2.3", "[::1]"] {
            assert!(is_local(&format!("http://{host}:11434")));
        }
        assert!(!is_local("https://localhost.example.com"));
    }
    #[tokio::test]
    async fn reload_unloads_before_warming() {
        use super::super::ModelLoad;
        let (base, requests, worker) = peer(vec!["200 OK\n{}".into(); 4]);
        let model = Some((base, "installed:9b".into()));
        let state = State::default();
        state
            .select(model.clone(), ModelLoad::Ensure)
            .await
            .unwrap();
        state
            .select(model.clone(), ModelLoad::Ensure)
            .await
            .unwrap();
        state.select(model, ModelLoad::Reload).await.unwrap();
        state.select(None, ModelLoad::Ensure).await.unwrap();
        worker.join().unwrap();
        let calls = requests.lock().unwrap();
        let keep: Vec<_> = calls.iter().map(|r| &r["body"]["keep_alive"]).collect();
        assert_eq!(json!(keep), json!(["30m", 0, "30m", 0]));
    }

    #[tokio::test]
    async fn detection_and_pull_report_real_peer_state() {
        let tags = json!({"models":[{"name":"test:small","size":100,"details":{"family":"test","parameter_size":"1B","quantization_level":"Q4"}}]});
        let capabilities = json!({"capabilities":["tools","completion"]});
        let progress = json!({"status":"pulling layer","completed":4,"total":10});
        let (base, requests, thread) = peer(vec![
            format!("200 OK\n{tags}"),
            format!("200 OK\n{capabilities}"),
            format!("200 OK\n{progress}\n{{\"status\":\"success\"}}\n"),
        ]);
        let result = detect(&base).await.unwrap();
        assert_eq!(result["status"], "ready");
        assert_eq!(result["models"][0]["supportsTools"], true);
        let events = std::sync::Mutex::new(vec![]);
        pull(&base, "test:small", |e| events.lock().unwrap().push(e))
            .await
            .unwrap();
        thread.join().unwrap();
        let events = events.lock().unwrap();
        assert_eq!(events[1]["percent"], 40);
        assert_eq!(events[2]["status"], "success");
        assert!(requests.lock().unwrap()[2]["path"]
            .as_str()
            .unwrap()
            .contains("/api/pull"));
    }
}
