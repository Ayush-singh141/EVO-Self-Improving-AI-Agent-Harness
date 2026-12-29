use super::{read_response, ChatRequest, ChatResponse, Message, Provider, Role, ToolCall, Usage};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};

pub struct AnthropicProvider {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
}

impl AnthropicProvider {
    pub fn new(client: reqwest::Client, base_url: &str, api_key: String) -> Self {
        Self { client, base_url: base_url.trim_end_matches('/').to_string(), api_key }
    }
}

fn convert_messages(messages: &[Message]) -> (String, Vec<Value>) {
    let mut system_parts: Vec<String> = Vec::new();
    let mut out: Vec<Value> = Vec::new();
    for m in messages {
        match m.role {
            Role::System => {
                if let Some(c) = &m.content {
                    system_parts.push(c.clone());
                }
            }
            Role::User => {
                out.push(json!({
                    "role": "user",
                    "content": [{"type": "text", "text": m.content.clone().unwrap_or_default()}]
                }));
            }
            Role::Assistant => {
                let mut blocks: Vec<Value> = Vec::new();
                if let Some(c) = &m.content {
                    if !c.trim().is_empty() {
                        blocks.push(json!({"type": "text", "text": c}));
                    }
                }
                for tc in &m.tool_calls {
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": tc.id,
                        "name": tc.name,
                        "input": tc.arguments
                    }));
                }
                if blocks.is_empty() {
                    blocks.push(json!({"type": "text", "text": "(no content)"}));
                }
                out.push(json!({"role": "assistant", "content": blocks}));
            }
            Role::Tool => {
                // Tool results are sent as user messages containing tool_result blocks.
                let text = m.content.clone().unwrap_or_default();
                let block = json!({
                    "type": "tool_result",
                    "tool_use_id": m.tool_call_id.clone().unwrap_or_default(),
                    "content": text
                });
                // Merge consecutive tool results into a single user message.
                if let Some(last) = out.last_mut() {
                    if last["role"] == "user" {
                        if let Some(arr) = last["content"].as_array_mut() {
                            if arr.first().map(|b| b["type"] == "tool_result").unwrap_or(false) {
                                arr.push(block);
                                continue;
                            }
                        }
                    }
                }
                out.push(json!({"role": "user", "content": [block]}));
            }
        }
    }
    (system_parts.join("\n\n"), out)
}

#[async_trait]
impl Provider for AnthropicProvider {
    fn name(&self) -> &str {
        "anthropic"
    }

    async fn chat(&self, model: &str, req: &ChatRequest) -> Result<ChatResponse> {
        let (system, messages) = convert_messages(&req.messages);
        let mut body = json!({
            "model": model,
            "max_tokens": req.max_tokens.unwrap_or(4096),
            "messages": messages,
        });
        if !system.is_empty() {
            body["system"] = json!(system);
        }
        if !req.tools.is_empty() {
            let tools: Vec<Value> = req
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "input_schema": t.parameters
                    })
                })
                .collect();
            body["tools"] = json!(tools);
        }
        if let Some(t) = req.temperature {
            body["temperature"] = json!(t);
        }
        if let Some(effort) = req.effort.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
            let levels = crate::effort::levels_for("anthropic", model);
            if let Some(level) = crate::effort::pick_nearest(effort, &levels) {
                body["output_config"] = json!({"effort": level});
            }
        }

        let url = format!("{}/v1/messages", self.base_url);
        let resp = self
            .client
            .post(&url)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .json(&body)
            .send()
            .await?;
        let parsed = read_response(resp).await?;

        let mut text = String::new();
        let mut tool_calls = Vec::new();
        if let Some(blocks) = parsed["content"].as_array() {
            for b in blocks {
                match b["type"].as_str().unwrap_or_default() {
                    "text" => {
                        if let Some(t) = b["text"].as_str() {
                            text.push_str(t);
                        }
                    }
                    "tool_use" => {
                        tool_calls.push(ToolCall {
                            id: b["id"].as_str().unwrap_or_default().to_string(),
                            name: b["name"].as_str().unwrap_or_default().to_string(),
                            arguments: b["input"].clone(),
                            thought_signature: None,
                        });
                    }
                    _ => {}
                }
            }
        }
        let content = if text.trim().is_empty() { None } else { Some(text) };
        let usage = parsed["usage"].as_object().map(|u| Usage {
            prompt_tokens: u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0),
            completion_tokens: u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0),
        });

        Ok(ChatResponse {
            content,
            tool_calls,
            model: parsed["model"].as_str().map(|s| s.to_string()).unwrap_or_else(|| model.to_string()),
            finish_reason: parsed["stop_reason"].as_str().map(|s| s.to_string()),
            usage,
        })
    }

    async fn health_check(&self, model: &str) -> Result<String> {
        let url = format!("{}/v1/models", self.base_url);
        let resp = self
            .client
            .get(&url)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", "2023-06-01")
            .send()
            .await?;
        let parsed = read_response(resp).await?;
        let count = parsed["data"].as_array().map(|a| a.len()).unwrap_or(0);
        Ok(format!("ok: {} models visible, configured model '{}'", count, model))
    }
}
