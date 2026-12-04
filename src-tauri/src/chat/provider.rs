use super::{uuid, Result};
use futures_util::StreamExt;
use reqwest::{Client, Response};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;

pub(super) const OPENROUTER: &str = "https://openrouter.ai/api/v1";
pub(super) const OPENAI: &str = "https://api.openai.com/v1";
pub(super) const ANTHROPIC: &str = "https://api.anthropic.com/v1";
pub(super) const INCEPTION: &str = "https://api.inceptionlabs.ai/v1";

pub(super) struct Provider {
    pub kind: String,
    pub base: String,
    pub key: String,
    pub model: String,
    pub diffusion: bool,
    pub bonsai_settings: Option<super::bonsai::Settings>,
    pub client: Client,
}

#[derive(Default)]
pub(super) struct Reply {
    pub text: String,
    pub calls: Vec<Call>,
}
#[derive(Default)]
pub(super) struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
}
impl Call {
    pub fn input(&self) -> Result<Value> {
        Ok(serde_json::from_str(if self.arguments.is_empty() {
            "{}"
        } else {
            &self.arguments
        })?)
    }
}

pub(super) fn base_url(db: &rusqlite::Connection, kind: &str) -> Result<String> {
    match kind {
        "compatible" => super::compatible::saved_base(db),
        "ollama" => super::ollama::base_url(db),
        "bonsai" => Ok(super::bonsai::BASE.into()),
        _ => Ok(remote_url(kind)?.into()),
    }
}
pub(super) fn remote_url(kind: &str) -> Result<&'static str> {
    match kind {
        "openrouter" => Ok(OPENROUTER),
        "openai" => Ok(OPENAI),
        "anthropic" => Ok(ANTHROPIC),
        "inception" => Ok(INCEPTION),
        _ => Err("Unknown remote provider.".into()),
    }
}
pub(super) fn client() -> Result<Client> {
    // Bound stalled reads, including the first response byte. Pulls can last longer overall.
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .read_timeout(Duration::from_secs(90))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}
pub(super) async fn checked(response: Response) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.text().await?;
    let parsed: Value = serde_json::from_str(&body).unwrap_or_default();
    let message = parsed
        .pointer("/error/message")
        .or_else(|| parsed.get("error"))
        .and_then(Value::as_str)
        .unwrap_or(&body);
    Err(format!(
        "Provider HTTP {}: {}",
        status.as_u16(),
        message.chars().take(500).collect::<String>()
    )
    .into())
}
pub(super) async fn lines(
    response: Response,
    mut consume: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let mut buffer = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("Network stream: {e}"))?;
        let mut start = 0;
        for (i, &byte) in chunk.iter().enumerate() {
            if byte == b'\n' {
                buffer.extend_from_slice(&chunk[start..i]);
                consume(std::str::from_utf8(&buffer)?.trim_end_matches('\r'))?;
                buffer.clear();
                start = i + 1;
            }
        }
        buffer.extend_from_slice(&chunk[start..]);
        if buffer.len() > 16 * 1024 * 1024 {
            return Err("Provider stream record is too large.".into());
        }
    }
    if !buffer.is_empty() {
        consume(std::str::from_utf8(&buffer)?.trim_end_matches('\r'))?;
    }
    Ok(())
}

const CAPTURE_REPLY_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq)]
enum ResponseFormat {
    Chat,
    Capture,
}

impl Provider {
    pub fn assistant_tools(&self, messages: &mut Vec<Value>, reply: &Reply, outputs: &[Value]) {
        let mut calls = vec![];
        let mut results = vec![];
        for (call, output) in reply.calls.iter().zip(outputs) {
            match self.kind.as_str() {
                "anthropic" => {
                    calls.push(json!({"type":"tool_use","id":call.id,"name":call.name,"input":call.input().unwrap_or(json!({}))}));
                    results.push(json!({"type":"tool_result","tool_use_id":call.id,"content":output.to_string(),"is_error":output["status"]=="error"}));
                }
                "ollama" => {
                    calls.push(json!({"function":{"name":call.name,"arguments":call.input().unwrap_or(json!({}))}}));
                    results.push(
                        json!({"role":"tool","tool_name":call.name,"content":output.to_string()}),
                    );
                }
                _ => {
                    calls.push(json!({"id":call.id,"type":"function","function":{"name":call.name,"arguments":call.arguments}}));
                    results.push(
                        json!({"role":"tool","tool_call_id":call.id,"content":output.to_string()}),
                    );
                }
            }
        }
        if self.kind == "anthropic" {
            if !reply.text.is_empty() {
                calls.insert(0, json!({"type":"text","text":reply.text}));
            }
            messages.push(json!({"role":"assistant","content":calls}));
            messages.push(json!({"role":"user","content":results}));
        } else {
            messages.push(json!({"role":"assistant","content":reply.text,"tool_calls":calls}));
            messages.extend(results);
        }
    }
    pub fn attach_images(&self, message: &mut Value, images: &[Value]) -> Result<()> {
        if images.is_empty() {
            return Ok(());
        }
        let content = message["content"].as_str().unwrap_or_default();
        let vision = super::store::catalog()
            .iter()
            .any(|m| m["id"] == self.model && m["supportsVision"] == true);
        if !vision && !matches!(self.kind.as_str(), "ollama" | "compatible") {
            message["content"]=format!("[User attached {} image(s), but the current model does not support vision.]\n\n{content}",images.len()).into();
            return Ok(());
        }
        let mut blocks = vec![json!({"type":"text","text":content})];
        let mut binary = vec![];
        for image in images {
            let url = image.as_str().ok_or("Invalid image.")?;
            let (ty, data) = url
                .strip_prefix("data:")
                .and_then(|s| s.split_once(";base64,"))
                .ok_or("Expected an image data URL.")?;
            if !matches!(ty, "image/jpeg" | "image/png" | "image/gif" | "image/webp")
                || data.is_empty()
            {
                return Err("Unsupported image.".into());
            }
            match self.kind.as_str() {
                "ollama" => binary.push(json!(data)),
                "anthropic" => blocks.push(
                    json!({"type":"image","source":{"type":"base64","media_type":ty,"data":data}}),
                ),
                _ => blocks.push(json!({"type":"image_url","image_url":{"url":url}})),
            }
        }
        if self.kind == "ollama" {
            message["images"] = binary.into();
        } else {
            message["content"] = blocks.into();
        }
        Ok(())
    }
    pub async fn generate(
        &self,
        system: &str,
        messages: &[Value],
        tools: &[Value],
        required: bool,
        emit: impl FnMut(&str, &str),
    ) -> Result<Reply> {
        self.generate_with(
            system,
            messages,
            tools,
            required,
            ResponseFormat::Chat,
            emit,
        )
        .await
    }

    pub async fn capture_json(&self, system: &str, text: &str) -> Result<String> {
        // This request carries only the capture. The model has no assistant tools or chat history.
        let messages = [json!({"role":"user","content":text})];
        let reply = self
            .generate_with(
                system,
                &messages,
                &[],
                false,
                ResponseFormat::Capture,
                |_, _| {},
            )
            .await?;
        if !reply.calls.is_empty() {
            return Err("The capture model returned an unexpected tool call.".into());
        }
        Ok(reply.text)
    }

    async fn generate_with(
        &self,
        system: &str,
        messages: &[Value],
        tools: &[Value],
        required: bool,
        format: ResponseFormat,
        mut emit: impl FnMut(&str, &str),
    ) -> Result<Reply> {
        let anthropic = self.kind == "anthropic";
        let local = self.kind == "ollama";
        let diffuse = self.kind == "inception" && self.diffusion && tools.is_empty();
        let path = if anthropic {
            "messages"
        } else if local {
            "api/chat"
        } else {
            "chat/completions"
        };
        let mut request = self
            .client
            .post(format!("{}/{path}", self.base.trim_end_matches('/')));
        let mut body = json!({"model":self.model,"stream":true,"messages":messages});
        if anthropic {
            request = request
                .header("x-api-key", &self.key)
                .header("anthropic-version", "2023-06-01");
            body["system"] = system.into();
            body["max_tokens"] = 4096.into();
        } else {
            if !local && self.kind != "bonsai" && !self.key.is_empty() {
                request = request.bearer_auth(&self.key);
            }
            body["messages"]
                .as_array_mut()
                .unwrap()
                .insert(0, json!({"role":"system","content":system}));
        }
        if local {
            let model = self.model.to_lowercase();
            let think = ["think", "r1", "qwq"].iter().any(|s| model.contains(s));
            body["keep_alive"] = "30m".into();
            body["think"] = think.into();
            body["options"] = json!({"temperature":0.2});
            if !think {
                body["options"]["num_predict"] = 1024.into();
            }
        }
        if format == ResponseFormat::Capture {
            match self.kind.as_str() {
                "ollama" => body["format"] = "json".into(),
                "openai" | "bonsai" => body["response_format"] = json!({"type":"json_object"}),
                _ => {}
            }
        }
        if let Some(settings) = self.bonsai_settings {
            settings.sampling(&mut body);
            // Extract task fields greedily so sampling does not randomly merge distinct actions.
            if format == ResponseFormat::Capture {
                body["temperature"] = 0.into();
            }
        }
        if self.kind == "inception" {
            body["max_tokens"] = 4096.into();
            if diffuse {
                body["diffusing"] = true.into();
            }
        }
        if !tools.is_empty() {
            body["tools"]=Value::Array(tools.iter().map(|t|if anthropic{json!({"name":t["name"],"description":t["description"],"input_schema":t["parameters"]})}else{json!({"type":"function","function":t})}).collect());
            if required && !local {
                body["tool_choice"] = if anthropic {
                    json!({"type":"any"})
                } else {
                    json!("required")
                };
            }
        }
        // Provider-native search stays with the selected model and an explicit web request.
        let latest = messages
            .iter()
            .rev()
            .find(|m| m["role"] == "user")
            .and_then(|m| m["content"].as_str())
            .unwrap_or_default()
            .to_lowercase();
        let web = !tools.is_empty()
            && super::store::catalog()
                .iter()
                .any(|m| m["id"] == self.model && m["supportsWebSearch"] == true)
            && [
                "web search",
                "search the web",
                "search online",
                "look it up online",
                "в интернете",
                "в сети",
            ]
            .iter()
            .any(|s| latest.contains(s));
        if web && self.kind == "openrouter" {
            body["plugins"] = json!([{"id":"web","max_results":3}]);
        }
        if web && anthropic {
            body["tools"]
                .as_array_mut()
                .unwrap()
                .push(json!({"type":"web_search_20250305","name":"web_search","max_uses":3}));
        }
        let response = checked(
            request
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("Network request: {e}"))?,
        )
        .await?;
        let mut content = String::new();
        let mut calls = BTreeMap::<i64, Call>::new();
        let mut done = false;
        lines(response, |line| {
            let record = if local {
                line.trim()
            } else if let Some(data) = line.strip_prefix("data:") {
                data.trim()
            } else {
                return Ok(());
            };
            if record.is_empty() {
                return Ok(());
            }
            if record == "[DONE]" {
                done = true;
                return Ok(());
            }
            let v: Value = serde_json::from_str(record)?;
            if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
                return Err(format!(
                    "Provider error: {}",
                    e["message"]
                        .as_str()
                        .or(e.as_str())
                        .unwrap_or("generation failed")
                )
                .into());
            }
            let mut delta = None;
            let mut reasoning = None;
            if local {
                let m = &v["message"];
                delta = m["content"].as_str();
                reasoning = m["thinking"].as_str();
                if let Some(parts) = m["tool_calls"].as_array() {
                    for p in parts {
                        let f = &p["function"];
                        let index = f["index"].as_i64().unwrap_or(calls.len() as i64);
                        let c = calls.entry(index).or_default();
                        c.name = f["name"].as_str().unwrap_or("").into();
                        c.arguments = match &f["arguments"] {
                            Value::String(s) => s.clone(),
                            a => a.to_string(),
                        };
                    }
                }
                done |= v["done"] == true;
            } else if anthropic {
                let index = v["index"].as_i64().unwrap_or(0);
                match v["type"].as_str() {
                    Some("content_block_start") => {
                        let b = &v["content_block"];
                        if b["type"] == "tool_use" {
                            let c = calls.entry(index).or_default();
                            c.id = b["id"].as_str().unwrap_or("").into();
                            c.name = b["name"].as_str().unwrap_or("").into();
                            if b["input"].as_object().is_some_and(|o| !o.is_empty()) {
                                c.arguments = b["input"].to_string();
                            }
                        } else {
                            delta = b["text"].as_str();
                            reasoning = b["thinking"].as_str();
                        }
                    }
                    Some("content_block_delta") => {
                        let d = &v["delta"];
                        delta = d["text"].as_str();
                        reasoning = d["thinking"].as_str();
                        if let Some(fragment) = d["partial_json"].as_str() {
                            calls.entry(index).or_default().arguments.push_str(fragment);
                        }
                    }
                    Some("message_stop") => done = true,
                    _ => {}
                }
            } else {
                let choice = &v["choices"][0];
                let d = &choice["delta"];
                delta = d["content"].as_str();
                reasoning = d["reasoning_content"]
                    .as_str()
                    .or_else(|| d["reasoning"].as_str());
                done |= !choice["finish_reason"].is_null();
                if let Some(parts) = d["tool_calls"].as_array() {
                    for p in parts {
                        let c = calls.entry(p["index"].as_i64().unwrap_or(0)).or_default();
                        if let Some(id) = p["id"].as_str() {
                            c.id.push_str(id);
                        }
                        let f = &p["function"];
                        if let Some(name) = f["name"].as_str() {
                            c.name.push_str(name);
                        }
                        if let Some(s) = f["arguments"].as_str() {
                            c.arguments.push_str(s);
                        }
                    }
                }
            }
            if let Some(s) = reasoning.filter(|s| !s.is_empty()) {
                emit("reasoning", s);
            }
            if let Some(s) = delta.filter(|s| !s.is_empty()) {
                if diffuse {
                    content.clear();
                    emit("diffusion_frame", s);
                } else {
                    emit("token", s);
                }
                if format == ResponseFormat::Capture
                    && content.len() + s.len() > CAPTURE_REPLY_BYTES
                {
                    return Err("Capture reply is too large. Split the draft and retry.".into());
                }
                content.push_str(s);
            }
            Ok(())
        })
        .await?;
        if !done {
            return Err("Network stream ended before generation completed.".into());
        }
        if content.trim().is_empty() && calls.is_empty() {
            return Err("Provider returned an empty response.".into());
        }
        if diffuse && !content.is_empty() {
            emit("token", &content);
        }
        let mut calls: Vec<_> = calls.into_values().collect();
        for c in &mut calls {
            if c.id.is_empty() {
                c.id = uuid();
            }
        }
        Ok(Reply {
            text: content,
            calls,
        })
    }
}
