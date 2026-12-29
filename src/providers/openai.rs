use super::{read_response, ChatRequest, ChatResponse, Message, Provider, Role, ToolCall, Usage};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};

/// Remove `...` reasoning text that Groq models may put in the answer.
fn strip_think_tags(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    const OPEN: &str = "<think>";
    const CLOSE: &str = "</think>";
    loop {
        if let Some(start) = rest.find(OPEN) {
            out.push_str(&rest[..start]);
            let after = &rest[start + OPEN.len()..];
            match after.find(CLOSE) {
                Some(end) => rest = &after[end + CLOSE.len()..],
                None => return out.trim().to_string(),
            }
        } else {
            out.push_str(rest);
            return out.trim().to_string();
        }
    }
}

/// OpenAI-compatible chat completions adapter. Used for OpenAI, OpenRouter, Groq and Ollama (/v1).
pub struct OpenAiCompat {
    label: String,
    client: reqwest::Client,
    base_url: String,
    api_key: Option<String>,
    referer: Option<String>,
    title: Option<String>,
}

impl OpenAiCompat {
    pub fn new(
        label: &str,
        client: reqwest::Client,
        base_url: &str,
        api_key: Option<String>,
        referer: Option<String>,
        title: Option<String>,
    ) -> Self {
        Self {
            label: label.to_string(),
            client,
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
            referer: referer.filter(|s| !s.trim().is_empty()),
            title: title.filter(|s| !s.trim().is_empty()),
        }
    }

    fn messages_json(messages: &[Message]) -> Vec<Value> {
        messages
            .iter()
            .map(|m| match m.role {
                Role::System => json!({"role": "system", "content": m.content.clone().unwrap_or_default()}),
                Role::User => json!({"role": "user", "content": m.content.clone().unwrap_or_default()}),
                Role::Assistant => {
                    let mut msg = json!({"role": "assistant", "content": m.content});
                    if !m.tool_calls.is_empty() {
                        let calls: Vec<Value> = m
                            .tool_calls
                            .iter()
                            .map(|tc| {
                                json!({
                                    "id": tc.id,
                                    "type": "function",
                                    "function": {
                                        "name": tc.name,
                                        "arguments": serde_json::to_string(&tc.arguments).unwrap_or_else(|_| "{}".to_string())
                                    }
                                })
                            })
                            .collect();
                        msg["tool_calls"] = json!(calls);
                    }
                    msg
                }
                Role::Tool => json!({
                    "role": "tool",
                    "tool_call_id": m.tool_call_id.clone().unwrap_or_default(),
                    "content": m.content.clone().unwrap_or_default()
                }),
            })
            .collect()
    }

    fn auth(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let mut rb = rb;
        if let Some(key) = &self.api_key {
            rb = rb.bearer_auth(key);
        }
        if let Some(r) = &self.referer {
            rb = rb.header("HTTP-Referer", r);
        }
        if let Some(t) = &self.title {
            rb = rb.header("X-Title", t);
        }
        rb
    }
}

#[async_trait]
impl Provider for OpenAiCompat {
    fn name(&self) -> &str {
        &self.label
    }

    async fn chat(&self, model: &str, req: &ChatRequest) -> Result<ChatResponse> {
        let mut body = json!({
            "model": model,
            "messages": Self::messages_json(&req.messages),
        });
        if !req.tools.is_empty() {
            let tools: Vec<Value> = req
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {"name": t.name, "description": t.description, "parameters": t.parameters}
                    })
                })
                .collect();
            body["tools"] = json!(tools);
            body["tool_choice"] = json!("auto");
        }
        if let Some(mt) = req.max_tokens {
            body["max_tokens"] = json!(mt);
        }
        if let Some(t) = req.temperature {
            body["temperature"] = json!(t);
        }
        if let Some(effort) = req.effort.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
            match self.label.as_str() {
                // OpenRouter and Ollama use the OpenAI-style reasoning object.
                "openrouter" | "ollama" => {
                    body["reasoning"] = json!({"effort": effort});
                }
                "openai" | "groq" => {
                    let levels = crate::effort::levels_for(self.label.as_str(), model);
                    if let Some(level) = crate::effort::pick_nearest(effort, &levels) {
                        body["reasoning_effort"] = json!(level);
                    }
                }
                _ => {}
            }
        }

        let url = format!("{}/chat/completions", self.base_url);
        let rb = self.client.post(&url).json(&body);
        let resp = self.auth(rb).send().await?;
        let parsed = read_response(resp).await?;

        let choice = &parsed["choices"][0];
        let msg = &choice["message"];

        let content = msg["content"]
            .as_str()
            .map(|s| s.to_string())
            .or_else(|| {
                // Some models return content as an array of parts.
                msg["content"].as_array().map(|parts| {
                    parts
                        .iter()
                        .filter_map(|p| p["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("")
                })
            })
            .map(|s| if self.label == "groq" { strip_think_tags(&s) } else { s })
            .filter(|s| !s.trim().is_empty());

        let mut tool_calls = Vec::new();
        if let Some(calls) = msg["tool_calls"].as_array() {
            for c in calls {
                let id = c["id"].as_str().map(|s| s.to_string()).unwrap_or_else(|| crate::db::new_id("call"));
                let name = c["function"]["name"].as_str().unwrap_or_default().to_string();
                let arguments = match &c["function"]["arguments"] {
                    Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({"raw": s})),
                    Value::Object(_) => c["function"]["arguments"].clone(),
                    _ => json!({}),
                };
                if !name.is_empty() {
                    tool_calls.push(ToolCall { id, name, arguments, thought_signature: None });
                }
            }
        }

        let usage = parsed["usage"].as_object().map(|u| Usage {
            prompt_tokens: u.get("prompt_tokens").and_then(|v| v.as_u64()).unwrap_or(0),
            completion_tokens: u.get("completion_tokens").and_then(|v| v.as_u64()).unwrap_or(0),
        });

        Ok(ChatResponse {
            content,
            tool_calls,
            model: parsed["model"].as_str().map(|s| s.to_string()).unwrap_or_else(|| model.to_string()),
            finish_reason: choice["finish_reason"].as_str().map(|s| s.to_string()),
            usage,
        })
    }

    async fn health_check(&self, model: &str) -> Result<String> {
        let url = format!("{}/models", self.base_url);
        let rb = self.client.get(&url);
        let resp = self.auth(rb).send().await?;
        let parsed = read_response(resp).await?;
        let count = parsed["data"].as_array().map(|a| a.len()).unwrap_or(0);
        Ok(format!("ok: {} models visible, configured model '{}'", count, model))
    }

    async fn embed(&self, model: &str, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let url = format!("{}/embeddings", self.base_url);
        let mut out: Vec<Vec<f32>> = Vec::with_capacity(texts.len());
        // Send in batches to stay under request size limits.
        for chunk in texts.chunks(64) {
            let body = json!({"model": model, "input": chunk});
            let resp = self.auth(self.client.post(&url).json(&body)).send().await?;
            let parsed = read_response(resp).await?;
            let data = parsed["data"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("embedding response has no 'data' array"))?;
            let mut items: Vec<(usize, Vec<f32>)> = Vec::new();
            for (i, d) in data.iter().enumerate() {
                let idx = d["index"].as_u64().unwrap_or(i as u64) as usize;
                let vec: Vec<f32> = d["embedding"]
                    .as_array()
                    .map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect())
                    .unwrap_or_default();
                if vec.is_empty() {
                    anyhow::bail!("embedding response contains an empty vector");
                }
                items.push((idx, vec));
            }
            items.sort_by_key(|(i, _)| *i);
            for (_, v) in items {
                out.push(v);
            }
        }
        Ok(out)
    }
}
