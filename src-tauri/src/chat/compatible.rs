use super::{atomic, field, keys, provider, store, with_db, Result};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

const BASE_URL: &str = "ai_compatible_base_url";
pub(super) const MODEL: &str = "ai_compatible_model";
const LM_STUDIO: &str = "http://localhost:1234/v1";

fn normalize(raw: &str) -> Result<String> {
    let url =
        reqwest::Url::parse(raw.trim()).map_err(|_| "Enter a valid HTTP or HTTPS base URL.")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(
            "Use an HTTP or HTTPS base URL without credentials, query, or fragment.".into(),
        );
    }
    // Preserve proxy path prefixes when appending the OpenAI API routes.
    Ok(url.as_str().trim_end_matches('/').into())
}
pub(super) fn saved_base(db: &Connection) -> Result<String> {
    normalize(&store::setting(db, BASE_URL, LM_STUDIO)?)
}

#[derive(Deserialize)]
struct ModelList {
    data: Vec<Model>,
}

#[derive(Deserialize)]
struct Model {
    id: String,
}

async fn discover(base: &str, key: &str) -> Result<Vec<String>> {
    let mut request = provider::client()?.get(format!("{base}/models"));
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    let response = provider::checked(request.send().await?).await?;
    let list: ModelList = response
        .json()
        .await
        .map_err(|_| "Expected an OpenAI model list with data[].id.")?;
    let mut ids: Vec<_> = list
        .data
        .into_iter()
        .map(|m| m.id)
        .filter(|id| !id.trim().is_empty())
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

pub(super) async fn route(app: &AppHandle, channel: &str, r: &Value) -> Result<Value> {
    let profile = app.state::<crate::Profile>();
    if channel == "chat:get-compatible-config" {
        let (base, model) = with_db(app, |db| {
            Ok((saved_base(db)?, store::setting(db, MODEL, "")?))
        })?;
        return Ok(
            json!({"baseUrl":base,"modelId":model,"hasKey":keys::endpoint_has(&profile.dir,&base)?}),
        );
    }

    let base = normalize(field(r, "baseUrl")?)?;
    let key = r["apiKey"].as_str().map(str::trim);
    if key.is_some_and(|s| s.len() > 512) {
        return Err("API key exceeds 512 bytes.".into());
    }
    if matches!(channel, "chat:discover-models" | "chat:probe-capture") {
        let key = match key {
            Some(value) => value.into(),
            None => keys::for_endpoint(&profile.dir, "compatible", &base)?,
        };
        if channel == "chat:probe-capture" {
            let provider = provider::Provider {
                kind: "compatible".into(),
                base,
                key,
                model: field(r, "modelId")?.into(),
                diffusion: false,
                bonsai_settings: None,
                client: provider::client()?,
            };
            super::capture::probe(&provider).await?;
            return Ok(Value::Null);
        }
        return Ok(json!(discover(&base, &key).await?));
    }

    let model = field(r, "modelId")?;
    // A blank key explicitly clears this endpoint. Omission preserves its Keychain item.
    let has_key = match key {
        Some(key) => {
            keys::set_endpoint_key(&profile.dir, &base, key)?;
            !key.is_empty()
        }
        None => keys::endpoint_has(&profile.dir, &base)?,
    };
    with_db(app, |db| {
        atomic(db, |db| {
            store::set(db, BASE_URL, &base)?;
            store::set(db, MODEL, model)
        })
    })?;
    Ok(json!({"baseUrl":base,"modelId":model,"hasKey":has_key}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::tests::{fake, peer};

    #[test]
    fn compatible_owns_model() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::domain::initialize(&mut db).unwrap();
        store::set(&db, "ai_provider", "compatible").unwrap();
        store::set(&db, "ai_selected_model", "gpt-4o-mini").unwrap();
        assert_eq!(store::model(&db, None).unwrap(), "");
        store::routes(
            &mut db,
            "chat:set-selected-model",
            &json!({"modelId":"org/model"}),
        )
        .unwrap();
        store::set(&db, BASE_URL, " https://Models.example/proxy/v1/ ").unwrap();
        assert_eq!(
            provider::base_url(&db, "compatible").unwrap(),
            "https://models.example/proxy/v1"
        );
        assert_eq!(store::model(&db, Some("stale")).unwrap(), "org/model");
        assert_eq!(
            store::routes(&mut db, "chat:get-models", &Value::Null).unwrap()[0]["id"],
            "org/model"
        );
        store::set(&db, "ai_provider", "openai").unwrap();
        assert_eq!(store::model(&db, None).unwrap(), "gpt-4o-mini");
        assert_eq!(provider::base_url(&db, "openai").unwrap(), provider::OPENAI);
        for bad in [
            "file:///tmp/x",
            "https://user:pw@example.org",
            "https://a.org/?token=demo",
            "https://a.org/#v1",
        ] {
            assert!(normalize(bad).is_err());
        }
    }

    #[tokio::test]
    async fn compatible_uses_saved_root() {
        for key in ["", "test-key"] {
            let listing = r#"200 OK
{"data":[{"id":"org/model"},{"id":"org/model"}]}"#;
            let completion = r#"200 OK
data: {"choices":[{"delta":{"content":"hi"},"finish_reason":"stop"}]}

"#;
            let (origin, requests, thread) = peer(vec![listing.into(), completion.into()]);
            let base = format!("{origin}/proxy/v1");
            assert_eq!(discover(&base, key).await.unwrap(), ["org/model"]);
            let mut provider = fake("compatible", base);
            provider.key = key.to_owned();
            provider.model = "org/model".into();
            assert_eq!(
                provider
                    .generate("system", &[], &[], false, |_, _| {})
                    .await
                    .unwrap()
                    .text,
                "hi"
            );
            thread.join().unwrap();
            let requests = requests.lock().unwrap();
            assert!(requests[0]["path"]
                .as_str()
                .unwrap()
                .starts_with("GET /proxy/v1/models "));
            assert!(requests[1]["path"]
                .as_str()
                .unwrap()
                .starts_with("POST /proxy/v1/chat/completions "));
            assert_eq!(requests[1]["body"]["model"], "org/model");
            for req in requests.iter() {
                let headers = req["headers"].as_str().unwrap().to_lowercase();
                if key.is_empty() {
                    assert!(!headers.contains("authorization:"));
                } else {
                    assert!(headers.contains("authorization: bearer test-key"));
                }
            }
        }
    }

    #[tokio::test]
    async fn compatible_discovery_errors() {
        for (response, expected) in [
            ("401 Unauthorized\n{}", "HTTP 401"),
            ("200 OK\n{}", "data[].id"),
        ] {
            let (base, _, thread) = peer(vec![response.into()]);
            let error = discover(&base, "test-key").await.unwrap_err();
            thread.join().unwrap();
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
    #[tokio::test]
    async fn compatible_refuses_redirect() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let location = format!("http://{}/models", target.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
                line.clear();
            }
            write!(stream, "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n").unwrap();
        });
        // A follow-up to the destination would either time out or leave an accepted connection.
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            discover(&base, "sample-key"),
        )
        .await
        .unwrap()
        .unwrap_err();
        server.join().unwrap();
        assert!(error.to_string().contains("HTTP 307"));
        assert_eq!(
            target.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
