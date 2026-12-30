pub mod anthropic;
pub mod gemini;
pub mod openai;
pub mod openrouter;

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    /// Extra provider state to send back with the call (Gemini thoughtSignature).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_signature: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

impl Message {
    pub fn system(text: impl Into<String>) -> Self {
        Self { role: Role::System, content: Some(text.into()), tool_calls: vec![], tool_call_id: None, name: None }
    }
    pub fn user(text: impl Into<String>) -> Self {
        Self { role: Role::User, content: Some(text.into()), tool_calls: vec![], tool_call_id: None, name: None }
    }
    pub fn assistant(text: impl Into<String>) -> Self {
        Self { role: Role::Assistant, content: Some(text.into()), tool_calls: vec![], tool_call_id: None, name: None }
    }
    pub fn tool(call_id: impl Into<String>, name: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: Role::Tool,
            content: Some(content.into()),
            tool_calls: vec![],
            tool_call_id: Some(call_id.into()),
            name: Some(name.into()),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatResponse {
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub model: String,
    pub finish_reason: Option<String>,
    pub usage: Option<Usage>,
}

#[derive(Clone, Debug)]
pub struct ChatRequest {
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    /// Thinking effort level (minimal, low, medium, high, xhigh, max).
    pub effort: Option<String>,
}

impl ChatRequest {
    pub fn simple(messages: Vec<Message>) -> Self {
        Self { messages, tools: vec![], max_tokens: None, temperature: None, effort: None }
    }
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn name(&self) -> &str;
    async fn chat(&self, model: &str, req: &ChatRequest) -> Result<ChatResponse>;
    async fn health_check(&self, model: &str) -> Result<String>;
    /// Embeddings (OpenAI-compatible providers only).
    async fn embed(&self, _model: &str, _texts: &[String]) -> Result<Vec<Vec<f32>>> {
        anyhow::bail!("embeddings are not supported by provider '{}'", self.name())
    }
}

#[derive(Debug)]
pub struct ProviderError {
    pub message: String,
    pub retryable: bool,
    pub status: Option<u16>,
    pub retry_after: Option<Duration>,
    pub error_code: Option<String>,
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ProviderError {}

/// Parse a provider rate-limit reset duration from headers such as
/// `retry-after: 12`, `retry-after-ms: 1500`, `x-ratelimit-reset-tokens: 1m2.5s`.
pub fn parse_retry_duration(raw: &str) -> Option<Duration> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if let Ok(secs) = s.parse::<f64>() {
        if secs >= 0.0 && secs.is_finite() {
            return Some(Duration::from_secs_f64(secs));
        }
    }
    let mut total_secs = 0.0f64;
    let mut num = String::new();
    let mut chars = s.chars().peekable();
    let mut matched = false;
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            continue;
        }
        if num.is_empty() {
            continue;
        }
        let val: f64 = match num.parse::<f64>() {
            Ok(v) if v.is_finite() => v,
            _ => return None,
        };
        num.clear();
        matched = true;
        match c {
            'h' => total_secs += val * 3600.0,
            'm' => {
                if chars.peek() == Some(&'s') {
                    chars.next();
                    total_secs += val / 1000.0;
                } else {
                    total_secs += val * 60.0;
                }
            }
            's' => total_secs += val,
            _ => return None,
        }
    }
    if matched && num.is_empty() {
        Some(Duration::from_secs_f64(total_secs.max(0.0)))
    } else {
        None
    }
}

fn extract_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    if let Some(ms) = headers
        .get("retry-after-ms")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<f64>().ok())
    {
        if ms >= 0.0 && ms.is_finite() {
            return Some(Duration::from_secs_f64(ms / 1000.0));
        }
    }
    for name in [
        "retry-after",
        "x-ratelimit-reset-tokens",
        "x-ratelimit-reset-requests",
    ] {
        if let Some(d) = headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_retry_duration)
        {
            return Some(d);
        }
    }
    None
}

fn classify_error(code: u16, status_server: bool, text: &str) -> (bool, Option<String>) {
    let lower = text.to_lowercase();
    if code == 413
        || lower.contains("request too large")
        || lower.contains("reduce your message size")
        || lower.contains("context_length_exceeded")
        || lower.contains("maximum context length")
        || lower.contains("prompt is too long")
        || lower.contains("exceeds the maximum")
    {
        return (false, Some("request_too_large".into()));
    }
    if code == 400
        && (lower.contains("tool_use_failed")
            || lower.contains("failed to parse tool call arguments")
            || lower.contains("failed to call a function")
            || lower.contains("tool call validation failed"))
    {
        return (true, Some("tool_use_failed".into()));
    }
    // Daily token caps (Groq TPD) do not clear within a retry window: do not retry.
    if code == 429 && (lower.contains("tokens per day") || lower.contains("tpd") || lower.contains("per day")) {
        return (false, Some("rate_limit_daily".into()));
    }
    if code == 429
        && (lower.contains("otpm")
            || lower.contains("tpm")
            || lower.contains("reduce max_tokens")
            || lower.contains("rate_limit_exceeded"))
    {
        return (true, Some("rate_limit_tokens".into()));
    }
    let retryable = code == 408 || code == 429 || status_server;
    (retryable, None)
}

pub fn http_client(timeout_seconds: u64) -> Result<reqwest::Client> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_seconds.max(5)))
        .connect_timeout(Duration::from_secs(15))
        .user_agent("EVO-Agent/0.1 (+rust)")
        .build()?;
    Ok(client)
}

pub fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push_str("...[truncated]");
        out
    }
}

pub async fn read_response(resp: reqwest::Response) -> Result<Value> {
    let status = resp.status();
    let retry_after = extract_retry_after(resp.headers());
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let code = status.as_u16();
        let (retryable, error_code) = classify_error(code, status.is_server_error(), &text);
        let message = format!("HTTP {}: {}", code, truncate(&text, 600));
        return Err(ProviderError {
            message,
            retryable,
            status: Some(code),
            retry_after,
            error_code,
        }
        .into());
    }
    serde_json::from_str(&text)
        .map_err(|e| anyhow::anyhow!("invalid JSON response from provider: {} (body: {})", e, truncate(&text, 300)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_retry_duration_handles_numbers_and_units() {
        assert_eq!(parse_retry_duration("12"), Some(Duration::from_secs(12)));
        assert_eq!(parse_retry_duration("500ms"), Some(Duration::from_millis(500)));
        assert_eq!(parse_retry_duration("1m30s"), Some(Duration::from_secs(90)));
        assert_eq!(parse_retry_duration(""), None);
    }

    #[test]
    fn classify_tool_use_failed_400_as_retryable() {
        let body = r#"{"error":{"message":"Failed to parse tool call arguments as JSON","code":"tool_use_failed"}}"#;
        let (retryable, code) = classify_error(400, false, body);
        assert!(retryable);
        assert_eq!(code.as_deref(), Some("tool_use_failed"));
    }

    #[test]
    fn classify_daily_token_limit_as_not_retryable() {
        let body = r#"{"error":{"message":"Rate limit reached for model on tokens per day (TPD): Limit 200000, Used 196049, Requested 4162. Please try again in 1m31.152s.","type":"tokens","code":"rate_limit_exceeded"}}"#;
        let (retryable, code) = classify_error(429, false, body);
        assert!(!retryable);
        assert_eq!(code.as_deref(), Some("rate_limit_daily"));
    }

    #[test]
    fn classify_413_request_too_large() {
        let body = r#"{"error":{"message":"Request too large for model on tokens per minute (TPM): Limit 8000, Requested 8929, please reduce your message size","code":"rate_limit_exceeded"}}"#;
        let (retryable, code) = classify_error(413, false, body);
        assert!(!retryable);
        assert_eq!(code.as_deref(), Some("request_too_large"));
    }
}
