use super::{
    actions, atomic, bonsai, emit, field, now,
    provider::{self, Call, Provider},
    runtime, store, uuid, with_db, Result,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::sync::watch;

struct Turn {
    id: String,
    thread: String,
    model: String,
    language: String,
    kind: String,
    bonsai_settings: Option<bonsai::Settings>,
    base: String,
    text: String,
    reminder_deadline: Option<String>,
    images: Vec<Value>,
    note: Value,
    messages: Vec<Value>,
    diffusion: bool,
    router: bool,
}
fn prepare(db: &mut Connection, r: &Value) -> Result<(Turn, Value)> {
    if store::setting(db, "ai.enabled", "true")? == "false" {
        return Err("The AI assistant is disabled in Settings.".into());
    }
    let text = field(r, "content")?;
    // Validate the renderer-parsed deadline and keep the task's displayed wall time local.
    let reminder_deadline = r["reminderDeadline"]
        .as_str()
        .map(|value| -> Result<String> {
            if let Ok(instant) = chrono::DateTime::parse_from_rfc3339(value) {
                return Ok(instant
                    .with_timezone(&chrono::Local)
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
            }
            Ok(chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")?.to_string())
        })
        .transpose()?;
    let id = uuid();
    let kind = store::provider(db)?;
    let model = store::model(db, r["modelId"].as_str())?;
    let base = provider::base_url(db, &kind)?;
    if kind == "compatible" && model.is_empty() {
        return Err("Set a model ID for your OpenAI-compatible server in Settings.".into());
    }
    let bonsai_settings = if kind == "bonsai" {
        Some(bonsai::Settings::load(db)?)
    } else {
        None
    };
    let images = match r.get("images") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(v)) => v.clone(),
        _ => return Err("Expected an image list.".into()),
    };
    let note = &r["noteContext"];
    let mut meta = json!({"requestId":id,"modelId":model});
    if !images.is_empty() {
        meta["imageCount"] = images.len().into();
    }
    if !note.is_null() {
        meta["noteContext"] = json!({"noteId":field(note,"noteId")?,"title":field(note,"title")?});
        field(note, "markdown")?;
    }
    store::sweep(db)?;
    let thread = store::ensure(db, r["conversationId"].as_str())?;
    let message = store::save(db, &thread, "user", text, &meta, None)?;
    let messages = store::history(
        db,
        &thread,
        if matches!(kind.as_str(), "ollama" | "bonsai") {
            10
        } else {
            20
        },
    )?
    .iter()
    .map(|m| json!({"role":m["role"],"content":m["content"]}))
    .collect();
    let receipt = json!({"conversationId":thread,"requestId":id,"userMessage":message});
    let diffusion = store::setting(db, "ai_inception_diffusion_mode", "streaming")? == "diffusion";
    let router = store::setting(db, "ai_runtime_deterministic_router", "false")? == "true";
    Ok((
        Turn {
            id,
            thread,
            model,
            kind,
            bonsai_settings,
            language: store::setting(db, crate::UI_LANGUAGE, "en")?,
            base,
            text: text.into(),
            reminder_deadline,
            images,
            note: note.clone(),
            messages,
            diffusion,
            router,
        },
        receipt,
    ))
}

pub(super) fn start(app: &AppHandle, r: &Value) -> Result<Value> {
    let profile = app.state::<crate::Profile>();
    if profile.restoring.load(Ordering::Acquire) {
        return Err("Profile restore in progress.".into());
    }
    // Keep this turn and its stored action cards within the same profile generation.
    let lease = profile
        .operations
        .clone()
        .try_read_owned()
        .map_err(|_| "Profile restore in progress.")?;
    let state = runtime(app);
    let mut active = state.turns.lock().unwrap();
    let (turn, receipt) = with_db(app, |db| atomic(db, |db| prepare(db, r)))?;
    let (tx, mut rx) = watch::channel(false);
    active.insert(turn.id.clone(), (turn.thread.clone(), tx));
    drop(active);
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let _lease = lease;
        let guard = rx.clone();
        let outcome =
            tokio::select! {biased;_=rx.changed()=>Ok(()),res=run(&handle,&turn,&guard)=>res};
        if let Err(e) = outcome {
            if !*guard.borrow() {
                let msg = e.to_string();
                let (code, retryable) = classify(&msg);
                emit(
                    &handle,
                    &turn.id,
                    json!({"type":"error","message":msg,"code":code,"retryable":retryable}),
                );
            }
        }
        runtime(&handle).turns.lock().unwrap().remove(&turn.id);
    });
    Ok(receipt)
}
fn classify(msg: &str) -> (&'static str, bool) {
    let s = msg.to_lowercase();
    if ["api key", "keychain", "401", "403", "invalid model"]
        .iter()
        .any(|w| s.contains(w))
    {
        ("config_error", false)
    } else if ["does not support tools", "context length", "context window"]
        .iter()
        .any(|w| s.contains(w))
    {
        ("model_incompatible", false)
    } else if s.contains("not found") && (s.contains("model") || s.contains("pull")) {
        ("model_not_found", false)
    } else if s.contains("network") {
        ("network_error", true)
    } else if s.contains("tool") {
        ("tool_error", false)
    } else if s.contains("provider") {
        ("provider_error", !s.contains("http 4") || s.contains("429"))
    } else {
        ("unknown_error", false)
    }
}
#[derive(Default)]
struct Transcript {
    text: String,
    thinking: String,
    cards: Vec<Value>,
    executions: Vec<Value>,
    descriptions: Vec<String>,
    order: Vec<String>,
    chips: Option<Value>,
    attempts: u8,
    first_token: Option<String>,
}
impl Transcript {
    fn step(&mut self, step: &str) {
        if self.order.last().map(String::as_str) != Some(step) {
            self.order.push(step.to_owned());
        }
    }
    fn delta(&mut self, ty: &str, text: &str) {
        if ty == "reasoning" {
            self.thinking.push_str(text);
            self.step("thinking");
        }
        if ty == "token" {
            if self.first_token.is_none() {
                self.first_token = Some(now());
            }
            self.text.push_str(text);
            self.step("text");
        }
    }
    fn result(
        &mut self,
        call: &Call,
        description: String,
        output: &Value,
        retrieval: bool,
    ) -> Value {
        let card = &output["actionCard"];
        if !card.is_null() {
            self.cards.push(card.clone());
        }
        let mut execution = json!({"toolName":call.name,"toolCallId":call.id,"status":output["status"],"message":output["message"]});
        let mut event = execution.clone();
        event["type"] = "tool_call_completed".into();
        event["summary"] = output["message"].clone();
        if !card.is_null() {
            event["actionCard"] = card.clone();
            execution["actionCardId"] = card["id"].clone();
        }
        let i = self.executions.len();
        self.step(&format!("tool:{i}"));
        if call.name == "list_tasks" && retrieval {
            if let Some(tasks) = output["data"]["tasks"].as_array().filter(|v| !v.is_empty()) {
                execution["taskResults"] = json!(tasks);
                event["taskResults"] = json!(tasks);
                self.step(&format!("task_results:{i}"));
            }
        }
        if let Some(chips) = output["data"]["chips"].as_array() {
            self.chips = Some(json!(chips));
            event["chips"] = json!(chips);
        }
        self.descriptions.push(description);
        self.executions.push(execution);
        event
    }
}
fn explicit(text: &str) -> Option<(&'static str, Value)> {
    let text = text.trim();
    let lower = text.to_lowercase();
    if [
        "list notes",
        "list my notes",
        "show my notes",
        "show all notes",
        "list all notes",
        "список заметок",
        "покажи заметки",
        "покажи мои заметки",
        "покажи все заметки",
    ]
    .contains(&lower.trim_end_matches(['.', '?', '!']))
    {
        return Some(("list_notes", json!({})));
    }
    if lower.ends_with('?') {
        return None;
    }
    for prefix in ["create task:", "add task:", "create task called "] {
        if lower.starts_with(prefix) {
            let title = text[prefix.len()..].trim().trim_matches(['"', '\'']).trim();
            if !title.is_empty() {
                return Some(("create_task", json!({"title":title})));
            }
        }
    }
    None
}
fn decision(text: &str) -> Option<&'static str> {
    match text
        .trim()
        .trim_end_matches(['.', '!'])
        .to_lowercase()
        .as_str()
    {
        "yes"
        | "yeah"
        | "yep"
        | "do it"
        | "go ahead"
        | "sure"
        | "ok"
        | "okay"
        | "confirmed"
        | "approve"
        | "please"
        | "absolutely"
        | "definitely"
        | "да"
        | "подтверждаю" => Some("approve"),
        "no" | "nope" | "cancel" | "stop" | "abort" | "reject" | "don't" | "do not"
        | "never mind" | "not now" | "нет" | "отмена" => Some("reject"),
        _ => None,
    }
}
fn typed(db: &mut Connection, turn: &Turn) -> Result<Option<Value>> {
    let Some(choice) = decision(&turn.text) else {
        return Ok(None);
    };
    let queue = actions::pending(db)?;
    if queue.is_empty() {
        return Ok(None);
    }
    let eligible: Vec<_> = queue
        .iter()
        .filter(|a| {
            a["conversationId"] == turn.thread
                && a["fingerprint"].is_string()
                && a["expiresAt"].is_string()
        })
        .collect();
    if eligible.len() != 1 {
        return Ok(Some(
            json!({"message": if turn.language == "ru" { "Выберите нужное действие в исходной карточке подтверждения." } else { "Use the original approval card to choose a specific action." }}),
        ));
    }
    let action = eligible[0];
    let mut r = actions::resolve(
        db,
        &json!({"actionId":action["actionId"],"decision":choice,"conversationId":turn.thread,"expectedFingerprint":action["fingerprint"]}),
    )?;
    if r["ok"] == true {
        if r["actionCard"].is_null() {
            r["actionCard"] = json!({"id":uuid(),"title":"Action rejected","detail":r["message"],"toolName":action["toolName"],"status":"confirmation_required","createdAt":now(),"undoable":false});
        }
        r["actionCard"]["actionId"] = action["actionId"].clone();
        r["actionCard"]["lifecycle"] = r["lifecycle"].clone();
    }
    Ok(Some(r))
}
fn scope<'a>(turn: &'a Turn) -> actions::Scope<'a> {
    actions::Scope {
        thread: &turn.thread,
        request: &turn.id,
        attached: &turn.note,
    }
}
fn apply_tool(
    app: &AppHandle,
    turn: &Turn,
    guard: &watch::Receiver<bool>,
    name: &str,
    input: Value,
) -> Result<Value> {
    let out = with_db(app, |db| {
        if *guard.borrow() {
            return Err("Chat cancelled.".into());
        }
        atomic(db, |db| actions::execute(db, name, input, &scope(turn)))
    })?;
    if out["status"] == "success"
        && matches!(
            name,
            "create_task" | "update_task" | "complete_task" | "delete_task" | "undo_last_action"
        )
    {
        crate::tasks_changed(app);
    }
    Ok(out)
}

impl Turn {
    fn selection(&self) -> super::selection::Selection<'_> {
        super::selection::Selection {
            kind: &self.kind,
            model: &self.model,
            base: &self.base,
            bonsai_settings: self.bonsai_settings,
            diffusion: self.diffusion,
        }
    }
}

async fn run(app: &AppHandle, turn: &Turn, cancel: &watch::Receiver<bool>) -> Result<()> {
    let started = now();
    let mut transcript = Transcript::default();
    let mut provider = None;
    let _model_lease;
    let send = |event: Value| {
        if !*cancel.borrow() {
            emit(app, &turn.id, event);
        }
    };
    if let Some(result) = with_db(app, |db| {
        if *cancel.borrow() {
            return Err("Chat cancelled.".into());
        }
        typed(db, turn)
    })? {
        transcript.text = field(&result, "message")?.into();
        transcript.step("text");
        transcript.attempts = 1;
        if !result["actionCard"].is_null() {
            transcript.cards.push(result["actionCard"].clone());
        }
        if result["lifecycle"] == "executed" {
            crate::tasks_changed(app);
        }
    } else if turn.router && matches!(explicit(&turn.text), Some(("list_notes", _))) {
        let call = Call {
            id: uuid(),
            name: "list_notes".into(),
            arguments: "{}".into(),
        };
        let desc = if turn.language == "ru" {
            "Список заметок"
        } else {
            "List notes"
        }
        .to_owned();
        send(
            json!({"type":"tool_call_started","toolName":call.name,"toolCallId":call.id,"description":desc}),
        );
        let result = apply_tool(app, turn, cancel, "list_notes", json!({}))?;
        let notes = result["data"]["active"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| n["title"].as_str())
            .collect::<Vec<_>>();
        transcript.text = if turn.language == "ru" && notes.is_empty() {
            "У вас нет активных заметок.".into()
        } else if turn.language == "ru" {
            format!("Активные заметки:\n- {}", notes.join("\n- "))
        } else if notes.is_empty() {
            "You do not have any active notes.".into()
        } else {
            format!("Active notes:\n- {}", notes.join("\n- "))
        };
        send(transcript.result(&call, desc, &result, true));
        transcript.step("text");
        transcript.attempts = 1;
    } else {
        let (p, lease) = turn.selection().connect(app).await?;
        _model_lease = lease;
        let snapshot = with_db(app, |db| {
            Ok(crate::domain::dispatch(
                db,
                "settings:get-identity-context-snapshot",
                &[
                    json!({"request":turn.text,"isSlimMode":matches!(turn.kind.as_str(),"ollama"|"bonsai")}),
                ],
            )?)
        })?;
        let mut system = field(&snapshot, "compiledPrompt")?.to_owned();
        if turn.language == "ru" {
            system.push_str("\nThe interface language is Russian. Reply in Russian unless the user asks for another language.");
        }
        if let Some(deadline) = &turn.reminder_deadline {
            system.push_str(&format!("\nThe requested reminder resolves to {deadline} in local time. Use this dueDate with reminderOffset at_due."));
        }
        if !turn.note.is_null() {
            let md = field(&turn.note, "markdown")?;
            system.push_str(&format!("\n\n<user_note_context>\nUse this attached note directly. Read it again only for its latest state.\nnote_id: {}\ntitle: {}\n{}\n</user_note_context>",field(&turn.note,"noteId")?,field(&turn.note,"title")?,md.chars().take(12000).collect::<String>()));
        }
        let mut messages = turn.messages.clone();
        if let Some(last) = messages.last_mut() {
            p.attach_images(last, &turn.images)?;
        }
        let request = Request {
            system: &system,
            text: &turn.text,
            reminder_deadline: turn.reminder_deadline.as_deref(),
            messages,
            router: turn.router,
        };
        generate(
            &p,
            request,
            &mut transcript,
            |name, input| apply_tool(app, turn, cancel, name, input),
            send,
        )
        .await?;
        provider = Some(p);
    }
    if *cancel.borrow() {
        return Ok(());
    }
    transcript.finish(&turn.language);
    let meta = json!({"requestId":turn.id,"modelId":turn.model,"origin":"user","actionCards":transcript.cards,"toolExecutions":transcript.executions,"telemetry":{"startedAt":started,"completedAt":now(),"firstTokenAt":transcript.first_token,"attemptCount":transcript.attempts},"reasoningText":transcript.thinking,"stepDescriptions":transcript.descriptions,"stepOrder":transcript.order,"chips":transcript.chips});
    let assistant = with_db(app, |db| {
        atomic(db, |db| {
            if *cancel.borrow() {
                return Err("Chat cancelled.".into());
            }
            store::save(
                db,
                &turn.thread,
                "assistant",
                &transcript.text,
                &meta,
                transcript.chips.as_ref(),
            )
        })
    })?;
    send(
        json!({"type":"assistant_done","assistantMessage":assistant,"actionCards":transcript.cards,"chips":transcript.chips}),
    );
    if with_db(app, |db| store::needs_title(db, &turn.thread))? {
        let mut title = short_title(&turn.text, 40);
        if let Some(p) = provider {
            let messages = [json!({"role":"user","content":turn.text})];
            let generation=p.generate("Write a concise 3–6 word title in the language of the conversation. Output only the title, without quotes or trailing punctuation.",&messages,&[],false,|_,_|{});
            if let Ok(Ok(reply)) = tokio::time::timeout(Duration::from_secs(5), generation).await {
                let generated = short_title(&reply.text, 80);
                if !generated.is_empty() {
                    title = generated;
                }
            }
        }
        with_db(app, |db| store::auto_title(db, &turn.thread, &title))?;
    }
    Ok(())
}
fn short_title(raw: &str, limit: usize) -> String {
    let s = raw
        .trim()
        .trim_matches(['"', '\'', '\x60'])
        .trim_end_matches('.')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if s.chars().count() > limit {
        format!(
            "{}...",
            s.chars().take(limit - 3).collect::<String>().trim_end()
        )
    } else {
        s
    }
}
struct Request<'a> {
    system: &'a str,
    text: &'a str,
    reminder_deadline: Option<&'a str>,
    messages: Vec<Value>,
    router: bool,
}
async fn generate(
    provider: &Provider,
    mut request: Request<'_>,
    state: &mut Transcript,
    mut execute: impl FnMut(&str, Value) -> Result<Value>,
    mut emit: impl FnMut(Value),
) -> Result<()> {
    let local = provider.kind == "ollama";
    let limit = if local { 5 } else { 25 };
    let definitions = actions::definitions(local);
    let mut seen = HashMap::<String, String>::new();
    let mut previous = HashSet::new();
    let mut reminder_title = None;
    let mut tools = &definitions[..];
    let mut fallback = explicit(request.text);
    let lower = request.text.to_lowercase();
    let retrieval = ![
        "summar",
        "recap",
        "overview",
        "snapshot",
        "weekly",
        "progress",
        "focus",
        "итоги",
        "обзор",
    ]
    .iter()
    .any(|s| lower.contains(s));
    let mut required = request.router && fallback.is_some();
    // The intent probe recognizes indirect and multilingual task instructions.
    let small_talk = [
        "hi",
        "hello",
        "hey",
        "thanks",
        "thank you",
        "ok",
        "okay",
        "привет",
        "спасибо",
    ]
    .contains(&lower.trim());
    let mut text_only = small_talk;
    if !required && !small_talk {
        let prompt = [json!({"role":"user","content":request.text})];
        let probe=provider.generate("Classify the latest request for a productivity app. Return strict JSON {\"needsToolAction\":true} if it asks to create, change, list, find or read tasks or notes, including indirect requests in any language. Otherwise return {\"needsToolAction\":false}.",&prompt,&[],false,|_,_|{});
        if let Ok(Ok(reply)) = tokio::time::timeout(Duration::from_secs(8), probe).await {
            let raw = reply
                .text
                .trim()
                .trim_start_matches("```json")
                .trim_end_matches("```")
                .trim();
            if let Some(intent) = serde_json::from_str::<Value>(raw)
                .ok()
                .and_then(|v| v["needsToolAction"].as_bool())
            {
                required = intent;
                text_only = !intent;
            }
        }
    }
    if provider.kind == "inception" && provider.diffusion && text_only {
        tools = &[];
    }
    state.attempts = 1;
    for step in 0..limit {
        let mut reply = loop {
            let answer = provider
                .generate(
                    request.system,
                    &request.messages,
                    tools,
                    required && step == 0,
                    |ty, s| {
                        state.delta(ty, s);
                        emit(json!({"type":ty,"text":s}));
                    },
                )
                .await;
            match answer {
                Err(e)
                    if state.attempts == 1
                        && step == 0
                        && state.text.is_empty()
                        && state.thinking.is_empty()
                        && classify(&e.to_string()).1 =>
                {
                    state.attempts += 1;
                    continue;
                }
                res => break res?,
            }
        };
        if reply.calls.is_empty() {
            if step == 0 && required {
                if let Some((name, input)) = fallback.take() {
                    reply.calls.push(Call {
                        id: uuid(),
                        name: name.into(),
                        arguments: input.to_string(),
                    });
                }
            }
            if reply.calls.is_empty() {
                break;
            }
        }
        let mut outputs = Vec::new();
        let mut names = HashSet::new();
        let mut stop_tools = false;
        for call in &mut reply.calls {
            let description = call.name.replace('_', " ");
            emit(
                json!({"type":"tool_call_started","toolName":call.name,"toolCallId":call.id,"description":description}),
            );
            let definition = tools.iter().find(|t| t["name"] == call.name);
            if let Some(definition) = definition {
                if call.input().is_err() {
                    let prompt = [
                        json!({"role":"user","content":json!({"schema":definition["parameters"],"arguments":call.arguments}).to_string()}),
                    ];
                    let repair=provider.generate(
                        "Repair the JSON syntax of the supplied tool arguments. Preserve the values and the requested action. Output only the JSON object.",
                        &prompt, &[], false, |_,_|{}
                    );
                    if let Ok(Ok(reply)) =
                        tokio::time::timeout(Duration::from_secs(8), repair).await
                    {
                        let fixed = reply
                            .text
                            .trim()
                            .trim_start_matches("```json")
                            .trim_end_matches("```")
                            .trim();
                        if serde_json::from_str::<Value>(fixed).is_ok_and(|v| v.is_object()) {
                            call.arguments = fixed.to_owned();
                        }
                    }
                }
            }
            let mut run = || -> Result<Value> {
                if definition.is_none() {
                    return Err(
                        format!("Tool {} is unavailable for this request.", call.name).into(),
                    );
                }
                let mut input = call.input()?;
                // Ground the first reminder and its retries in the same clock reading.
                // Echo the applied arguments so the assistant confirms the stored schedule.
                if let (Some(deadline), "create_task", Some(title)) = (
                    request.reminder_deadline,
                    call.name.as_str(),
                    input["title"].as_str(),
                ) {
                    if reminder_title.get_or_insert_with(|| title.to_owned()) == title {
                        input["dueDate"] = json!(deadline);
                        input["reminderOffset"] = json!("at_due");
                        call.arguments = input.to_string();
                    }
                }
                let signature = format!("{}:{input}", call.name);
                let mutating = actions::mutation(&call.name);
                if mutating {
                    if let Some(status) = seen.get(&signature) {
                        return Ok(
                            json!({"status":status,"message":"Duplicate action skipped in this turn."}),
                        );
                    }
                }
                let result = execute(&call.name, input);
                if mutating {
                    let status = result
                        .as_ref()
                        .ok()
                        .and_then(|r| r["status"].as_str())
                        .unwrap_or("error");
                    seen.insert(signature, status.into());
                }
                result
            };
            let output =
                run().unwrap_or_else(|e| json!({"status":"error","message":e.to_string()}));
            stop_tools |= output["status"] == "error" || previous.contains(&call.name);
            names.insert(call.name.clone());
            emit(state.result(call, description, &output, retrieval));
            outputs.push(output);
        }
        provider.assistant_tools(&mut request.messages, &reply, &outputs);
        previous = names;
        if stop_tools {
            tools = &[];
        }
    }
    Ok(())
}
impl Transcript {
    fn finish(&mut self, language: &str) {
        if self.chips.is_none() {
            if let Some((text, chips)) = super::chips::extract(&self.text) {
                self.text = text;
                self.chips = Some(chips);
            }
        }
        if let Some(tasks) = self
            .executions
            .iter()
            .rev()
            .find_map(|e| e["taskResults"].as_array())
        {
            let n = tasks.len();
            if n > 0 {
                let today = tasks.iter().all(|t| t["today"] == true);
                self.text = if language == "ru" && today {
                    format!("Задачи на сегодня: {n}.")
                } else if language == "ru" {
                    format!("Найдено задач: {n}.")
                } else if today {
                    if n == 1 {
                        "Here is your task for today.".into()
                    } else {
                        format!("Here are your {n} tasks for today.")
                    }
                } else {
                    format!(
                        "I found {n} matching task{}.",
                        if n == 1 { "" } else { "s" }
                    )
                };
            }
        }
        if self.text.trim().is_empty() {
            self.text = self
                .executions
                .iter()
                .filter_map(|e| e["message"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
        }
        if self.text.trim().is_empty() {
            self.text = if language == "ru" {
                "Ассистент не вернул текст ответа."
            } else {
                "No assistant text was generated for this turn."
            }
            .into();
        }
        self.step("text");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::tests::{fake, peer};

    #[test]
    fn pending_turn_obeys_selection() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::domain::initialize(&mut db).unwrap();
        store::set(&db, "ai_provider", "bonsai").unwrap();
        let request = json!({"content":"Hello","modelId":bonsai::SMALL.id});
        let (old, _) = prepare(&mut db, &request).unwrap();

        // A stale renderer ID cannot load the former weights after a radio change.
        let model = bonsai::MODELS[1].id;
        store::set(&db, "ai_selected_model", model).unwrap();
        assert!(old.selection().check_local(&db).is_err());
        let (new, _) = prepare(&mut db, &request).unwrap();
        assert_eq!(new.model, model);
        assert_eq!(new.bonsai_settings, Some(bonsai::Settings::default()));
        new.selection().check_local(&db).unwrap();
        store::set(&db, "ai.enabled", "false").unwrap();
        assert!(new.selection().check_local(&db).is_err());
    }

    #[tokio::test]
    async fn streamed_call_mutates_once() {
        let call = |index, id, name, args| json!({"index":index,"id":id,"function":{"name":name,"arguments":args}});
        let a =
            json!({"choices":[{"delta":{"tool_calls":[call(0,"id1","create_","{\"title\":")]}}]});
        let b = json!({"choices":[{"delta":{"tool_calls":[call(0,"","task","\"Buy tea\"}"),call(1,"id2","create_task","{\"title\":\"Buy tea\"}")]}, "finish_reason":"tool_calls"}]});
        let c = json!({"choices":[{"delta":{"content":"Done"},"finish_reason":"stop"}]});
        let (url, record, thread) = peer(vec![
            format!("200 OK\ndata: {a}\n\ndata: {b}\n\ndata: [DONE]\n\n"),
            format!("200 OK\ndata: {c}\n\ndata: [DONE]\n\n"),
        ]);
        let p = fake("openai", url);
        let mut db = Connection::open_in_memory().unwrap();
        crate::domain::initialize(&mut db).unwrap();
        let mut state = Transcript::default();
        let mut events = vec![];
        generate(
            &p,
            Request {
                system: "scheduler",
                text: "hi",
                reminder_deadline: Some("2026-12-01T22:20:00+03:00"),
                messages: vec![json!({"role":"user","content":"hi"})],
                router: false,
            },
            &mut state,
            |name, input| {
                actions::execute(
                    &mut db,
                    name,
                    input,
                    &actions::Scope {
                        thread: "thread",
                        request: "req",
                        attached: &Value::Null,
                    },
                )
            },
            |event| events.push(event),
        )
        .await
        .unwrap();
        thread.join().unwrap();
        assert_eq!(state.cards.len(), 1);
        assert_eq!(state.executions.len(), 2);
        assert_eq!(state.text, "Done");
        let tasks = crate::domain::dispatch(&mut db, "task:list", &[]).unwrap();
        assert_eq!(tasks.as_array().unwrap().len(), 1);
        assert!(events
            .iter()
            .any(|e| e["type"] == "tool_call_completed"
                && e["actionCard"]["taskId"] == tasks[0]["id"]));
        let req = record.lock().unwrap();
        let sent: Value = serde_json::from_str(
            req[1]["body"]["messages"][2]["tool_calls"][0]["function"]["arguments"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(sent["dueDate"], tasks[0]["dueDate"]);
        assert_eq!(sent["reminderOffset"], "at_due");
        assert_eq!(req[1]["body"]["messages"][3]["role"], "tool");
        assert_eq!(req[1]["body"]["messages"][3]["tool_call_id"], "id1");
    }
}
