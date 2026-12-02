use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

fn database() -> Connection {
    let mut db = Connection::open_in_memory().unwrap();
    crate::domain::initialize(&mut db).unwrap();
    initialize(&mut db).unwrap();
    db
}
fn scope() -> actions::Scope<'static> {
    actions::Scope {
        thread: "one",
        request: "req",
        attached: &Value::Null,
    }
}
#[test]
fn threads_history_and_retention() {
    let mut db = database();
    let thread = store::routes(&mut db, "chat:create-thread", &json!({"title":"50% plans"}))
        .unwrap()["conversation"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    store::save(&db, &thread, "user", "hello", &json!({}), None).unwrap();
    store::save(
        &db,
        &thread,
        "assistant",
        "hi",
        &json!({"requestId":"abc"}),
        None,
    )
    .unwrap();
    assert_eq!(
        store::history(&db, &thread, 20).unwrap()[1]["content"],
        "hi"
    );
    assert_eq!(
        store::routes(&mut db, "chat:list-threads", &json!({"search":"%"})).unwrap()
            ["conversations"][0]["messageCount"],
        2
    );
    store::routes(
        &mut db,
        "chat:archive-thread",
        &json!({"conversationId":thread}),
    )
    .unwrap();
    assert_eq!(
        store::routes(&mut db, "chat:list-threads", &json!({"search":"50% plans"})).unwrap()
            ["total"],
        0
    );
    db.execute("UPDATE chat_messages SET created_at='2001-01-01'", [])
        .unwrap();
    store::set(&db, "chat_retention_mode", "forever").unwrap();
    store::sweep(&db).unwrap();
    assert_eq!(store::history(&db, &thread, -1).unwrap().len(), 2);
    store::set(&db, "chat_retention_mode", "session").unwrap();
    store::sweep(&db).unwrap();
    assert!(store::history(&db, &thread, -1).unwrap().is_empty());
}
#[test]
fn approval_is_scoped_and_atomic() {
    let mut db = database();
    store::set(&db, "ai_autonomy_mode", "confirm").unwrap();
    let action = actions::execute(
        &mut db,
        "create_task",
        json!({"title":"Compare calendars"}),
        &scope(),
    )
    .unwrap();
    assert_eq!(action["status"], "confirmation_required");
    let id = action["actionCard"]["actionId"].clone();
    assert_eq!(
        actions::resolve(
            &mut db,
            &json!({"actionId":id,"conversationId":"other","decision":"approve"})
        )
        .unwrap()["lifecycle"],
        "pending"
    );
    assert_eq!(
        actions::resolve(
            &mut db,
            &json!({"actionId":id,"expectedFingerprint":"wrong","decision":"approve"})
        )
        .unwrap()["lifecycle"],
        "pending"
    );
    assert_eq!(
        crate::domain::dispatch(&mut db, "task:list", &[]).unwrap(),
        json!([])
    );
    let approve = json!({"actionId":id,"conversationId":"one","decision":"approve"});
    let done = actions::resolve(&mut db, &approve).unwrap();
    assert_eq!(done["lifecycle"], "executed");
    assert!(done["taskEventId"].is_string());
    assert_eq!(actions::resolve(&mut db, &approve).unwrap()["ok"], false);
    assert_eq!(
        crate::domain::dispatch(&mut db, "task:list", &[])
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let restored = actions::undo(&mut db, &json!({"taskEventId":done["taskEventId"]})).unwrap();
    assert_eq!(restored["undone"], true);
    assert_eq!(
        crate::domain::dispatch(&mut db, "task:list", &[]).unwrap(),
        json!([])
    );
}
#[test]
fn failing_approval_stays_pending() {
    let mut db = database();
    store::set(&db, "ai_autonomy_mode", "confirm").unwrap();
    let pending = actions::execute(
        &mut db,
        "create_task",
        json!({"title":"Missing parent","parentId":"absent"}),
        &scope(),
    )
    .unwrap();
    let id = pending["actionCard"]["actionId"].clone();
    let res = actions::resolve(&mut db, &json!({"actionId":id,"decision":"approve"})).unwrap();
    assert_eq!(res["lifecycle"], "pending");
    assert_eq!(actions::pending(&db).unwrap().len(), 1);
    let res = actions::resolve(&mut db, &json!({"actionId":id,"decision":"reject"})).unwrap();
    assert_eq!(res["lifecycle"], "rejected");
    assert!(actions::pending(&db).unwrap().is_empty());
}
#[test]
fn destructive_tools_and_notes() {
    let mut db = database();
    let scope = scope();
    let created = actions::execute(
        &mut db,
        "create_task",
        json!({"title":"Early report","tags":["draft"]}),
        &scope,
    )
    .unwrap();
    let id = &created["data"]["task"]["id"];
    actions::execute(
        &mut db,
        "update_task",
        json!({"id":id,"add_tags":["B"],"remove_tags":["draft"]}),
        &scope,
    )
    .unwrap();
    let list = actions::execute(&mut db, "list_tasks", json!({"id":id}), &scope).unwrap();
    assert_eq!(list["data"]["tasks"][0]["tags"], json!(["b"]));
    let del = actions::execute(&mut db, "delete_task", json!({"id":id}), &scope).unwrap();
    assert_eq!(del["status"], "confirmation_required");
    let note = crate::domain::dispatch(&mut db, "notes:create", &[]).unwrap();
    actions::execute(
        &mut db,
        "edit_note",
        json!({"noteId":note["id"],"action":"append","content":"Schedule"}),
        &scope,
    )
    .unwrap();
    let p = actions::execute(
        &mut db,
        "edit_note",
        json!({"noteId":note["id"],"action":"rewrite","content":"New"}),
        &scope,
    )
    .unwrap();
    assert_eq!(p["status"], "confirmation_required");
    let read =
        actions::execute(&mut db, "read_note", json!({"noteId":note["id"]}), &scope).unwrap();
    assert_eq!(read["data"]["note"]["content"], "Schedule");
}
#[test]
fn bonsai_routes_local_models() {
    // Switching from a cloud provider must keep the selection within the local catalog.
    let mut db = database();
    store::set(&db, "ai_selected_model", "gpt-4o").unwrap();
    store::set(&db, "ai_provider", "bonsai").unwrap();
    assert_eq!(store::model(&db, Some("gpt-4o")).unwrap(), bonsai::SMALL.id);
    let list = store::routes(&mut db, "chat:get-models", &Value::Null).unwrap();
    assert_eq!(list.as_array().unwrap().len(), bonsai::MODELS.len());
    assert_eq!(list[0]["id"], bonsai::SMALL.id);
    // Removing a model leaves older installations with a usable PQ2 selection.
    store::set(&db, "ai_selected_model", "ternary-bonsai-2.5-27b").unwrap();
    assert_eq!(store::model(&db, None).unwrap(), bonsai::SMALL.id);
    let previous = "ternary-bonsai-2-9b-ptq1_0";
    store::routes(
        &mut db,
        "chat:set-selected-model",
        &json!({"modelId":previous}),
    )
    .unwrap();
    assert_eq!(store::model(&db, Some("gpt-4o")).unwrap(), previous);
    assert_eq!(store::model(&db, Some(bonsai::SMALL.id)).unwrap(), previous);
    assert!(store::routes(
        &mut db,
        "chat:set-selected-model",
        &json!({"modelId":"gpt-4o"})
    )
    .is_err());
    store::routes(
        &mut db,
        "chat:set-selected-model",
        &json!({"modelId":bonsai::SMALL.id}),
    )
    .unwrap();
}

#[test]
fn bonsai_generation_settings() {
    // Existing profiles should start in plain PQ2 mode; rejected edits preserve the saved profile.
    let mut db = database();
    let get = "chat:get-bonsai-settings";
    let set = "chat:set-bonsai-settings";
    let defaults = store::routes(&mut db, get, &Value::Null).unwrap();
    assert_eq!(
        defaults,
        json!({"mtp":false,"draftTokens":2,"temperature":0.7,"topK":20,"topP":0.8})
    );
    let desired = json!({"mtp":true,"draftTokens":3,"temperature":0,"topK":0,"topP":1});
    store::routes(&mut db, set, &desired).unwrap();
    for (field, invalid) in [
        ("mtp", json!("yes")),
        ("draftTokens", json!(0)),
        ("draftTokens", json!(17)),
        ("topK", json!(-1)),
        ("topK", json!(248321)),
        ("topP", json!(1.1)),
        ("temperature", json!(-0.1)),
    ] {
        let mut bad = desired.clone();
        bad[field] = invalid;
        assert!(store::routes(&mut db, set, &bad).is_err());
    }
    let saved = store::routes(&mut db, get, &Value::Null).unwrap();
    assert_eq!(saved["mtp"], true);
    assert_eq!(saved["draftTokens"], 3);
    assert_eq!(saved["topK"], 0);
    assert_eq!(saved["topP"].as_f64(), Some(1.0));
    assert_eq!(saved["temperature"].as_f64(), Some(0.0));
}

#[tokio::test]
async fn bonsai_requires_installation() {
    let dir = tempfile::tempdir().unwrap();
    let err = bonsai::State::default()
        .connect(dir.path(), bonsai::SMALL.id, 0)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Settings → Assistant"));
}

#[test]
fn models_and_input_validation() {
    let mut db = database();
    assert_eq!(store::catalog().len(), 16);
    assert!(store::routes(
        &mut db,
        "chat:set-selected-model",
        &json!({"modelId":"invalid-model"})
    )
    .is_err());
    store::set(&db, "ai_provider", "ollama").unwrap();
    store::routes(
        &mut db,
        "chat:set-selected-model",
        &json!({"modelId":"test:local"}),
    )
    .unwrap();
    assert_eq!(store::model(&db, None).unwrap(), "test:local");
    assert!(actions::execute(
        &mut db,
        "update_task",
        json!({"id":"1","extra":true}),
        &scope()
    )
    .is_err());
    assert!(actions::execute(&mut db, "emit_chips", json!({"chips":[]}), &scope()).is_err());
    let p = actions::execute(
        &mut db,
        "emit_chips",
        json!({"chips":[{"label":"Yes"}]}),
        &scope(),
    )
    .unwrap();
    assert_eq!(p["data"]["chips"][0]["responseText"], "Yes");
}

// Test peers only use a fresh loopback port and synthetic credentials.
pub(super) fn peer(
    responses: Vec<String>,
) -> (String, Arc<Mutex<Vec<Value>>>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let output = requests.clone();
    let thread = std::thread::spawn(move || {
        for response in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut start = String::new();
            reader.read_line(&mut start).unwrap();
            let mut len = 0;
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some((name, v)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        len = v.trim().parse::<usize>().unwrap();
                    }
                }
                headers.push_str(&line);
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            output.lock().unwrap().push(json!({"path":start,"headers":headers,"body":serde_json::from_slice::<Value>(&body).unwrap_or_default()}));
            let (status, response) = response.split_once('\n').unwrap();
            write!(stream,"HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",response.len()).unwrap();
            for chunk in response.as_bytes().chunks(17) {
                stream.write_all(chunk).unwrap();
            }
        }
    });
    (url, requests, thread)
}
pub(super) fn fake(kind: &str, base: String) -> provider::Provider {
    provider::Provider {
        kind: kind.into(),
        base,
        model: "test".into(),
        key: "test-key".into(),
        diffusion: false,
        bonsai_settings: (kind == "bonsai").then(bonsai::Settings::default),
        client: provider::client().unwrap(),
    }
}
fn sse(v: Value) -> String {
    format!("data: {v}\n\n")
}
#[tokio::test]
async fn provider_streams_match_wire() {
    for kind in [
        "openai",
        "openrouter",
        "inception",
        "anthropic",
        "ollama",
        "bonsai",
    ] {
        let record = match kind {
            "anthropic" => {
                sse(json!({"type":"content_block_delta","delta":{"text":"Привет"}}))
                    + &sse(json!({"type":"message_stop"}))
            }
            "ollama" => format!("{}\n", json!({"message":{"content":"Привет"},"done":true})),
            _ => {
                sse(json!({"choices":[{"delta":{"content":"Привет"},"finish_reason":"stop"}]}))
                    + "data: [DONE]\n\n"
            }
        };
        let (base, requests, thread) = peer(vec![format!("200 OK\n{record}")]);
        let mut p = fake(kind, base);
        if kind == "bonsai" {
            p.bonsai_settings = Some(
                serde_json::from_value(json!({
                    "mtp":false, "draftTokens":3, "temperature":0.4, "topK":35, "topP":0.9
                }))
                .unwrap(),
            );
        }
        let mut events = vec![];
        let reply = p
            .generate(
                "identity",
                &[json!({"role":"user","content":"hi"})],
                &actions::definitions(kind == "ollama"),
                false,
                |ty, s| events.push((ty.to_owned(), s.to_owned())),
            )
            .await
            .unwrap();
        thread.join().unwrap();
        assert_eq!(reply.text, "Привет");
        assert_eq!(events[0].0, "token");
        let req = &requests.lock().unwrap()[0];
        let path = if kind == "anthropic" {
            "/messages"
        } else if kind == "ollama" {
            "/api/chat"
        } else {
            "/chat/completions"
        };
        assert!(req["path"].as_str().unwrap().contains(path));
        let body = &req["body"];
        assert_eq!(body["stream"], true);
        assert!(body["tools"].is_array());
        if kind == "bonsai" {
            assert_eq!(body["temperature"], 0.4);
            assert_eq!(body["top_k"], 35);
            assert_eq!(body["top_p"], 0.9);
            assert!(!req["headers"]
                .as_str()
                .unwrap()
                .to_lowercase()
                .contains("authorization:"));
        }
        if kind == "anthropic" {
            assert!(req["headers"]
                .as_str()
                .unwrap()
                .contains("x-api-key: test-key"));
            assert!(body["tools"][0]["input_schema"].is_object());
        }
    }
}
#[tokio::test]
async fn incomplete_stream_never_executes() {
    let part = sse(
        json!({"choices":[{"delta":{"tool_calls":[{"id":"call","function":{"name":"delete_task","arguments":"{}"}}]}}]}),
    );
    let (base, _, thread) = peer(vec![format!("200 OK\n{part}")]);
    let e = fake("openai", base)
        .generate("system", &[], &[], false, |_, _| {})
        .await
        .err()
        .unwrap();
    thread.join().unwrap();
    assert!(e.to_string().contains("before generation completed"));
}

#[tokio::test]
async fn diffusion_replaces_each_frame() {
    let frame = |text: &str| sse(json!({"choices":[{"delta":{"content":text}}]}));
    let body = format!("200 OK\n{}{}data: [DONE]\n\n", frame("T"), frame("Tea"));
    let (base, requests, thread) = peer(vec![body]);
    let mut p = fake("inception", base);
    p.diffusion = true;
    let mut events = vec![];
    let result = p
        .generate(
            "identity",
            &[json!({"role":"user","content":"hi"})],
            &[],
            false,
            |ty, s| events.push((ty.to_owned(), s.to_owned())),
        )
        .await
        .unwrap();
    thread.join().unwrap();
    assert_eq!(requests.lock().unwrap()[0]["body"]["diffusing"], true);
    assert_eq!(
        events
            .iter()
            .map(|(ty, s)| (ty.as_str(), s.as_str()))
            .collect::<Vec<_>>(),
        [
            ("diffusion_frame", "T"),
            ("diffusion_frame", "Tea"),
            ("token", "Tea")
        ]
    );
    assert_eq!(result.text, "Tea");
}
