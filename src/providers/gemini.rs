use super::{read_response, ChatRequest, ChatResponse, Message, Provider, Role, ToolCall, Usage};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};

pub struct GeminiProvider {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
}

impl GeminiProvider {
    pub fn new(client: reqwest::Client, base_url: &str, api_key: String) -> Self {
        Self { client, base_url: base_url.trim_end_matches('/').to_string(), api_key }
    }

    async fn send(&self, url: &str, body: &Value) -> Result<reqwest::Response> {
        let resp = self
            .client
            .post(url)
            .header("x-goog-api-key", &self.api_key)
            .header("content-type", "application/json")
            .json(body)
            .send()
            .await?;
        Ok(resp)
    }
}

/// Google's placeholder value for a function call that has no saved signature.
const PLACEHOLDER_SIGNATURE: &str = "skip_thought_signature_validator";

/// Put the placeholder on the first functionCall part of each model turn that
/// has no signature. Later parallel calls stay untouched.
fn with_placeholder_signatures(contents: &[Value]) -> Option<Vec<Value>> {
    let mut changed = false;
    let mut out = contents.to_vec();
    for content in out.iter_mut() {
        if content["role"] != "model" {
            continue;
        }
        if let Some(parts) = content["parts"].as_array_mut() {
            for p in parts.iter_mut() {
                if p.get("functionCall").is_some() {
                    let has_sig = p
                        .get("thoughtSignature")
                        .and_then(|v| v.as_str())
                        .map(|s| !s.is_empty())
                        .unwrap_or(false);
                    if !has_sig {
                        p["thoughtSignature"] = json!(PLACEHOLDER_SIGNATURE);
                        changed = true;
                    }
                    break;
                }
            }
        }
    }
    if changed { Some(out) } else { None }
}

/// Gemini schemas are an OpenAPI subset. Strip JSON-schema keywords Gemini rejects.
fn sanitize_schema(schema: &Value) -> Value {
    match schema {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if matches!(
                    k.as_str(),
                    "additionalProperties" | "$schema" | "default" | "title" | "examples" | "$id" | "$ref"
                ) {
                    continue;
                }
                out.insert(k.clone(), sanitize_schema(v));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sanitize_schema).collect()),
        other => other.clone(),
    }
}

fn convert_messages(messages: &[Message]) -> (String, Vec<Value>) {
    let mut system_parts: Vec<String> = Vec::new();
    let mut contents: Vec<Value> = Vec::new();
    for m in messages {
        match m.role {
            Role::System => {
                if let Some(c) = &m.content {
                    system_parts.push(c.clone());
                }
            }
            Role::User => {
                let part = json!({"text": m.content.clone().unwrap_or_default()});
                // Merge consecutive user text turns so roles stay alternating after resume/compaction.
                let merged = contents.last_mut().map(|last| {
                    let is_text_user = last["role"] == "user"
                        && last["parts"]
                            .as_array()
                            .and_then(|a| a.first())
                            .map(|p| p.get("functionResponse").is_none())
                            .unwrap_or(false);
                    if is_text_user {
                        if let Some(arr) = last["parts"].as_array_mut() {
                            arr.push(part.clone());
                            return true;
                        }
                    }
                    false
                });
                if merged != Some(true) {
                    contents.push(json!({"role": "user", "parts": [part]}));
                }
            }
            Role::Assistant => {
                let mut parts: Vec<Value> = Vec::new();
                if let Some(c) = &m.content {
                    if !c.trim().is_empty() {
                        parts.push(json!({"text": c}));
                    }
                }
                for tc in &m.tool_calls {
                    let mut part = json!({
                        "functionCall": {"name": tc.name, "args": tc.arguments}
                    });
                    // Gemini 3+ needs the original signature back on the call part.
                    // Older models never return one, so nothing is added for them.
                    if let Some(sig) = &tc.thought_signature {
                        if !sig.is_empty() {
                            part["thoughtSignature"] = json!(sig);
                        }
                    }
                    parts.push(part);
                }
                if parts.is_empty() {
                    parts.push(json!({"text": "(no content)"}));
                }
                contents.push(json!({"role": "model", "parts": parts}));
            }
            Role::Tool => {
                let part = json!({
                    "functionResponse": {
                        "name": m.name.clone().unwrap_or_else(|| "tool".to_string()),
                        "response": {"content": m.content.clone().unwrap_or_default()}
                    }
                });
                // Keep parallel tool results in one user turn, after all calls.
                let merged = contents.last_mut().map(|last| {
                    let is_tool_turn = last["role"] == "user"
                        && last["parts"]
                            .as_array()
                            .and_then(|a| a.first())
                            .map(|p| p.get("functionResponse").is_some())
                            .unwrap_or(false);
                    if is_tool_turn {
                        if let Some(arr) = last["parts"].as_array_mut() {
                            arr.push(part.clone());
                            return true;
                        }
                    }
                    false
                });
                if merged != Some(true) {
                    contents.push(json!({"role": "user", "parts": [part]}));
                }
            }
        }
    }
    (system_parts.join("\n\n"), contents)
}

#[async_trait]
impl Provider for GeminiProvider {
    fn name(&self) -> &str {
        "gemini"
    }

    async fn chat(&self, model: &str, req: &ChatRequest) -> Result<ChatResponse> {
        let (system, contents) = convert_messages(&req.messages);
        let mut body = json!({"contents": contents});
        if !system.is_empty() {
            body["systemInstruction"] = json!({"parts": [{"text": system}]});
        }
        if !req.tools.is_empty() {
            let decls: Vec<Value> = req
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "parameters": sanitize_schema(&t.parameters)
                    })
                })
                .collect();
            body["tools"] = json!([{"functionDeclarations": decls}]);
        }
        let mut gen = json!({});
        if let Some(t) = req.temperature {
            gen["temperature"] = json!(t);
        }
        if let Some(mt) = req.max_tokens {
            gen["maxOutputTokens"] = json!(mt);
        }
        if let Some(effort) = req.effort.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
            let levels = crate::effort::levels_for("gemini", model);
            if let Some(level) = crate::effort::pick_nearest(effort, &levels) {
                // Gemini REST uses thinkingConfig.thinkingLevel (lowercase value).
                gen["thinkingConfig"] = json!({"thinkingLevel": level});
            }
        }
        if gen.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
            body["generationConfig"] = gen;
        }

        let url = format!("{}/v1beta/models/{}:generateContent", self.base_url, model);
        let resp = self.send(&url, &body).await?;
        let parsed = match read_response(resp).await {
            Ok(p) => p,
            Err(e) => {
                // Gemini 3+ rejects a replayed tool call that has no signature, for example
                // history from an old session or from another model. Google allows a dummy
                // value here. Older models never reach this retry.
                let msg = format!("{:#}", e);
                let patched = if msg.contains("thought_signature") {
                    with_placeholder_signatures(&contents)
                } else {
                    None
                };
                match patched {
                    Some(fixed) => {
                        let mut body2 = body.clone();
                        body2["contents"] = json!(fixed);
                        let resp2 = self.send(&url, &body2).await?;
                        read_response(resp2).await?
                    }
                    None => return Err(e),
                }
            }
        };

        let candidate = &parsed["candidates"][0];
        let parts = candidate["content"]["parts"].as_array();
        let mut text = String::new();
        let mut tool_calls = Vec::new();
        if let Some(parts) = parts {
            for (i, p) in parts.iter().enumerate() {
                // Gemini 2.5+ "thinking" parts are not part of the answer.
                let is_thought = p["thought"].as_bool().unwrap_or(false);
                if let Some(t) = p["text"].as_str() {
                    if !is_thought {
                        text.push_str(t);
                    }
                }
                if let Some(fc) = p.get("functionCall") {
                    let name = fc["name"].as_str().unwrap_or_default().to_string();
                    if !name.is_empty() {
                        let arguments = if fc["args"].is_object() { fc["args"].clone() } else { json!({}) };
                        // Older models omit thoughtSignature; keep None then.
                        let thought_signature = p["thoughtSignature"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string());
                        tool_calls.push(ToolCall {
                            id: format!("{}_{}", crate::db::new_id("call"), i),
                            name,
                            arguments,
                            thought_signature,
                        });
                    }
                }
            }
        }
        let content = if text.trim().is_empty() { None } else { Some(text) };
        let usage = parsed["usageMetadata"].as_object().map(|u| Usage {
            prompt_tokens: u.get("promptTokenCount").and_then(|v| v.as_u64()).unwrap_or(0),
            completion_tokens: u.get("candidatesTokenCount").and_then(|v| v.as_u64()).unwrap_or(0),
        });

        Ok(ChatResponse {
            content,
            tool_calls,
            model: parsed["modelVersion"].as_str().map(|s| s.to_string()).unwrap_or_else(|| model.to_string()),
            finish_reason: candidate["finishReason"].as_str().map(|s| s.to_string()),
            usage,
        })
    }

    async fn health_check(&self, model: &str) -> Result<String> {
        let url = format!("{}/v1beta/models", self.base_url);
        let resp = self.client.get(&url).header("x-goog-api-key", &self.api_key).send().await?;
        let parsed = read_response(resp).await?;
        let count = parsed["models"].as_array().map(|a| a.len()).unwrap_or(0);
        Ok(format!("ok: {} models visible, configured model '{}'", count, model))
    }
}
