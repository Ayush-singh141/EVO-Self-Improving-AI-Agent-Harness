use crate::config::{Config, ProviderConfig};
use crate::providers::openai::OpenAiCompat;
use crate::providers::openrouter;
use crate::providers::{anthropic::AnthropicProvider, gemini::GeminiProvider, http_client, parse_retry_duration, ChatRequest, ChatResponse, Message, Provider, ProviderError};
use anyhow::{anyhow, bail, Result};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MODEL_COOLDOWN: Duration = Duration::from_secs(60);

pub struct Route {
    pub provider: Arc<dyn Provider>,
    pub provider_name: String,
    pub candidates: Vec<String>,
    pub mode: String,
    pub api_key: Option<String>,
    pub base_url: String,
    pub pcfg: ProviderConfig,
}

pub struct Router {
    pub routes: Vec<Route>,
    pub last_provider: Option<String>,
    pub last_model: Option<String>,
    pub last_fell_back: Option<String>,
    cooldowns: HashMap<String, Instant>,
}

/// Build a provider instance and its model candidate list for a provider name.
/// Fetches the OpenRouter catalog to apply free/default filtering.
pub async fn build_route(cfg: &Config, dir: &Path, name: &str) -> Result<Route> {
    let pcfg = cfg
        .provider_cfg(name)
        .ok_or_else(|| anyhow!("unknown provider '{}'", name))?
        .clone();
    let key = cfg.api_key(dir, name);
    let client = http_client(pcfg.timeout_seconds)?;

    if name != "ollama" && key.is_none() {
        let env_name = if pcfg.api_key_env.is_empty() {
            format!("{}_API_KEY", name.to_uppercase())
        } else {
            pcfg.api_key_env.clone()
        };
        bail!(
            "no API key for provider '{}'. Set env {} or run: evo config set-key {} <key>",
            name,
            env_name,
            name
        );
    }

    match name {
        "openrouter" => {
            let catalog = match openrouter::fetch_models(&client, &pcfg.base_url).await {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("warning: could not fetch OpenRouter catalog ({}); using preference lists", e);
                    Vec::new()
                }
            };
            let candidates = openrouter::select_candidates(&catalog, &pcfg);
            if candidates.is_empty() {
                bail!("OpenRouter returned no usable tool-capable models for mode '{}'", pcfg.model_mode);
            }
            if pcfg.model_mode.eq_ignore_ascii_case("free") && !pcfg.model.trim().is_empty() {
                let explicit_free = catalog
                    .iter()
                    .find(|m| m.id == pcfg.model.trim())
                    .map(|m| m.is_free())
                    .unwrap_or_else(|| pcfg.model.ends_with(":free"));
                if !explicit_free {
                    eprintln!(
                        "note: OpenRouter mode is 'free', configured model '{}' is not free and will be skipped",
                        pcfg.model
                    );
                }
            }
            let provider: Arc<dyn Provider> = Arc::new(OpenAiCompat::new(
                "openrouter",
                client,
                &pcfg.base_url,
                key.clone(),
                Some(pcfg.referer.clone()),
                Some(pcfg.title.clone()),
            ));
            Ok(Route {
                provider,
                provider_name: name.to_string(),
                candidates,
                mode: pcfg.model_mode.clone(),
                api_key: key,
                base_url: pcfg.base_url.clone(),
                pcfg,
            })
        }
        "openai" => {
            if pcfg.model.trim().is_empty() {
                bail!("no model configured for openai. Run: evo config set openai.model <model>");
            }
            let provider: Arc<dyn Provider> = Arc::new(OpenAiCompat::new(
                "openai",
                client,
                &pcfg.base_url,
                key.clone(),
                None,
                None,
            ));
            Ok(Route {
                provider,
                provider_name: name.to_string(),
                candidates: vec![pcfg.model.clone()],
                mode: "default".into(),
                api_key: key,
                base_url: pcfg.base_url.clone(),
                pcfg,
            })
        }
        "groq" => {
            if pcfg.model.trim().is_empty() {
                bail!("no model configured for groq. Run: evo models --provider groq");
            }
            let provider: Arc<dyn Provider> = Arc::new(OpenAiCompat::new(
                "groq",
                client,
                &pcfg.base_url,
                key.clone(),
                None,
                None,
            ));
            Ok(Route {
                provider,
                provider_name: name.to_string(),
                candidates: vec![pcfg.model.clone()],
                mode: "default".into(),
                api_key: key,
                base_url: pcfg.base_url.clone(),
                pcfg,
            })
        }
        "ollama" => {
            let provider: Arc<dyn Provider> = Arc::new(OpenAiCompat::new(
                "ollama",
                client,
                &pcfg.base_url,
                key.clone(),
                None,
                None,
            ));
            Ok(Route {
                provider,
                provider_name: name.to_string(),
                candidates: vec![pcfg.model.clone()],
                mode: "default".into(),
                api_key: key,
                base_url: pcfg.base_url.clone(),
                pcfg,
            })
        }
        "anthropic" => {
            let provider: Arc<dyn Provider> = Arc::new(AnthropicProvider::new(
                client,
                &pcfg.base_url,
                key.clone().unwrap_or_default(),
            ));
            Ok(Route {
                provider,
                provider_name: name.to_string(),
                candidates: vec![pcfg.model.clone()],
                mode: "default".into(),
                api_key: key,
                base_url: pcfg.base_url.clone(),
                pcfg,
            })
        }
        "gemini" => {
            let provider: Arc<dyn Provider> = Arc::new(GeminiProvider::new(
                client,
                &pcfg.base_url,
                key.clone().unwrap_or_default(),
            ));
            Ok(Route {
                provider,
                provider_name: name.to_string(),
                candidates: vec![pcfg.model.clone()],
                mode: "default".into(),
                api_key: key,
                base_url: pcfg.base_url.clone(),
                pcfg,
            })
        }
        other => bail!("unknown provider '{}'", other),
    }
}

/// Parse a provider text hint such as "Please try again in 13.9s" or "retry in 5s".
fn retry_hint_from_message(msg: &str) -> Option<f64> {
    let lower = msg.to_lowercase();
    for marker in ["try again in ", "retry in ", "again in "] {
        if let Some(p) = lower.find(marker) {
            let rest = &lower[p + marker.len()..];
            // Supports both plain seconds ("13.9s") and compound units ("1m31.152s").
            let raw: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == 'm' || *c == 's' || *c == 'h')
                .collect();
            if let Some(d) = parse_retry_duration(raw.trim_end_matches('.')) {
                return Some(d.as_secs_f64());
            }
            let num: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(secs) = num.parse::<f64>() {
                if secs.is_finite() {
                    return Some(secs);
                }
            }
        }
    }
    None
}

/// Delay before one retry: prefer HTTP Retry-After / reset headers, then the
/// provider's own text hint, then sensible rate-limit backoff. When both a header
/// and a body hint exist, wait for the larger one: a header can round down to a
/// fraction of a second while the provider body still needs many seconds.
fn retry_delay(e: &anyhow::Error, attempt: u32) -> (Duration, &'static str) {
    if let Some(pe) = e.downcast_ref::<ProviderError>() {
        if pe.error_code.as_deref() == Some("tool_use_failed") {
            return (Duration::from_millis(350), "retrying tool format");
        }
        let msg = format!("{:#}", e);
        let hint = retry_hint_from_message(&msg);
        if let Some(d) = pe.retry_after {
            let header_secs = d.as_secs_f64();
            let secs = match hint {
                Some(h) => header_secs.max(h),
                None => header_secs,
            };
            if secs >= 0.5 {
                return (Duration::from_secs_f64(secs.clamp(1.0, 90.0) + 0.5), "rate limit");
            }
        }
        if let Some(h) = hint {
            return (Duration::from_secs_f64(h.clamp(1.0, 90.0) + 0.5), "rate limit");
        }
        if pe.status == Some(429) {
            let secs = match attempt {
                1 => 15,
                2 => 30,
                _ => 45,
            };
            return (Duration::from_secs(secs), "rate limit");
        }
    }
    (Duration::from_millis(1200), "retry")
}

/// Parse `"Limit 1000"` in a token rate-limit error and suggest a smaller `max_tokens`.
fn capped_max_tokens_from_error(e: &anyhow::Error, current: Option<u32>) -> Option<u32> {
    let msg = format!("{:#}", e);
    let lower = msg.to_lowercase();
    if !(lower.contains("reduce max_tokens") || lower.contains("otpm") || lower.contains("output tokens per minute")) {
        return None;
    }
    let pos = lower.find("limit ")? + "limit ".len();
    let digits: String = msg[pos..].chars().take_while(|c| c.is_ascii_digit()).collect();
    let limit = digits.parse::<u32>().ok()?;
    let cap = limit.saturating_sub(150).clamp(256, 4096);
    if current.map(|c| c > cap).unwrap_or(true) {
        Some(cap)
    } else {
        None
    }
}

/// Fetch the valid chat model IDs for a provider from its own model-list API.
///
/// No inference calls are made here, so this does not use model tokens.
pub async fn fetch_provider_models(cfg: &Config, dir: &Path, name: &str) -> Result<Vec<String>> {
    let pcfg = cfg
        .provider_cfg(name)
        .ok_or_else(|| anyhow!("unknown provider '{}'", name))?;
    let key = cfg.api_key(dir, name).unwrap_or_default();
    if name != "ollama" && key.trim().is_empty() {
        bail!("no API key for provider '{}'. Run: evo config set-key {} <key>", name, name);
    }
    let client = http_client(pcfg.timeout_seconds)?;
    let base = pcfg.base_url.trim_end_matches('/');
    let mut models: Vec<String> = Vec::new();
    match name {
        "openrouter" => {
            let catalog = openrouter::fetch_models(&client, base).await?;
            let free_only = pcfg.model_mode.eq_ignore_ascii_case("free");
            models = catalog
                .into_iter()
                .filter(|m| m.supports_tools && (!free_only || m.is_free()))
                .map(|m| m.id)
                .collect();
        }
        "openai" | "groq" => {
            let resp = client.get(format!("{}/models", base)).bearer_auth(&key).send().await?;
            let parsed = crate::providers::read_response(resp).await?;
            for m in parsed["data"].as_array().cloned().unwrap_or_default() {
                let id = m["id"].as_str().unwrap_or_default().to_string();
                let lower = id.to_lowercase();
                let non_chat = lower.contains("embed")
                    || lower.contains("whisper")
                    || lower.contains("tts")
                    || lower.contains("dall-e")
                    || lower.contains("moderation")
                    || lower.contains("audio")
                    || lower.contains("image")
                    || lower.contains("realtime")
                    || lower.contains("transcribe")
                    || lower.contains("prompt-guard")
                    || lower.contains("orpheus")
                    || lower.contains("search");
                if !id.is_empty() && !non_chat {
                    models.push(id);
                }
            }
        }
        "anthropic" => {
            let mut after: Option<String> = None;
            for _ in 0..10 {
                let mut url = format!("{}/v1/models?limit=1000", base);
                if let Some(a) = &after {
                    url.push_str(&format!("&after_id={}", a));
                }
                let resp = client
                    .get(&url)
                    .header("x-api-key", &key)
                    .header("anthropic-version", "2023-06-01")
                    .send()
                    .await?;
                let parsed = crate::providers::read_response(resp).await?;
                for m in parsed["data"].as_array().cloned().unwrap_or_default() {
                    let id = m["id"].as_str().unwrap_or_default().to_string();
                    if !id.is_empty() {
                        models.push(id);
                    }
                }
                let more = parsed["has_more"].as_bool().unwrap_or(false);
                let last = parsed["last_id"].as_str().map(|s| s.to_string());
                match (more, last) {
                    (true, Some(l)) if !l.is_empty() => after = Some(l),
                    _ => break,
                }
            }
        }
        "gemini" => {
            let mut token: Option<String> = None;
            for _ in 0..10 {
                let mut url = format!("{}/v1beta/models?pageSize=1000", base);
                if let Some(t) = &token {
                    url.push_str(&format!("&pageToken={}", t));
                }
                let resp = client.get(&url).header("x-goog-api-key", &key).send().await?;
                let parsed = crate::providers::read_response(resp).await?;
                for m in parsed["models"].as_array().cloned().unwrap_or_default() {
                    let can_generate = m["supportedGenerationMethods"]
                        .as_array()
                        .map(|a| a.iter().any(|v| v.as_str() == Some("generateContent")))
                        .unwrap_or(false);
                    let id = m["name"]
                        .as_str()
                        .unwrap_or_default()
                        .trim_start_matches("models/")
                        .to_string();
                    let lower = id.to_lowercase();
                    let non_chat = lower.contains("tts")
                        || lower.contains("transcribe")
                        || lower.contains("embedding")
                        || lower.contains("nano-banana")
                        || lower.contains("-image");
                    if can_generate && !id.is_empty() && !non_chat {
                        models.push(id);
                    }
                }
                match parsed["nextPageToken"].as_str() {
                    Some(t) if !t.is_empty() => token = Some(t.to_string()),
                    _ => break,
                }
            }
        }
        "ollama" => {
            let resp = client.get(format!("{}/models", base)).send().await?;
            let parsed = crate::providers::read_response(resp).await?;
            for m in parsed["data"].as_array().cloned().unwrap_or_default() {
                let id = m["id"].as_str().unwrap_or_default().to_string();
                if !id.is_empty() {
                    models.push(id);
                }
            }
        }
        other => bail!("unknown provider '{}'", other),
    }
    models.sort();
    models.dedup();
    Ok(models)
}

impl Router {
    pub async fn from_config(cfg: &Config, dir: &Path) -> Result<Router> {
        let primary = build_route(cfg, dir, &cfg.provider).await?;
        let mut routes = vec![primary];
        let mut fallbacks: Vec<String> = cfg
            .fallback_providers
            .iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        // When no explicit fallback list is configured, automatically add any other
        // provider that already has a key available locally or in the environment.
        if fallbacks.is_empty() && cfg.auto_fallback {
            for name in ["anthropic", "openai", "gemini", "groq", "openrouter"] {
                if name != cfg.provider && cfg.api_key(dir, name).is_some() {
                    fallbacks.push(name.to_string());
                }
            }
        }
        let mut seen: Vec<String> = vec![cfg.provider.trim().to_lowercase()];
        for fb in &fallbacks {
            if seen.contains(fb) {
                continue;
            }
            seen.push(fb.clone());
            match build_route(cfg, dir, fb).await {
                Ok(r) => routes.push(r),
                Err(e) => eprintln!("warning: fallback provider '{}' skipped: {}", fb, e),
            }
        }
        Ok(Router {
            routes,
            last_provider: None,
            last_model: None,
            last_fell_back: None,
            cooldowns: HashMap::new(),
        })
    }

    pub fn describe(&self) -> Vec<String> {
        self.routes
            .iter()
            .map(|r| format!("{} (mode={}) -> [{}]", r.provider_name, r.mode, r.candidates.join(", ")))
            .collect()
    }

    fn in_cooldown(&self, key: &str, now: Instant) -> bool {
        self.cooldowns
            .get(key)
            .map(|until| *until > now)
            .unwrap_or(false)
    }

    /// Send a chat request. Tries each candidate model with retries on rate limits,
    /// server errors, and transient tool-JSON errors, then moves to the next candidate
    /// and fallback routes. Models that recently failed are tried after healthy ones.
    pub async fn chat(&mut self, req: ChatRequest) -> Result<(ChatResponse, String, String)> {
        let mut errors: Vec<String> = Vec::new();
        let now = Instant::now();
        self.cooldowns.retain(|_, until| *until > now);
        self.last_fell_back = None;

        let primary_key = self
            .routes
            .first()
            .and_then(|r| r.candidates.first().map(|m| (r.provider_name.clone(), m.clone())));

        let mut order: Vec<(usize, String)> = Vec::new();
        let mut cooled: Vec<(usize, String)> = Vec::new();
        for (ri, route) in self.routes.iter().enumerate() {
            for model in &route.candidates {
                let key = format!("{}:{}", route.provider_name, model);
                if self.in_cooldown(&key, now) {
                    cooled.push((ri, model.clone()));
                } else {
                    order.push((ri, model.clone()));
                }
            }
        }
        order.extend(cooled);

        let mut skip_routes: Vec<usize> = Vec::new();
        for (ri, model) in order {
            if skip_routes.contains(&ri) {
                continue;
            }
            let route = &self.routes[ri];
            let mut req_for_call = req.clone();
            const MAX_ATTEMPTS: u32 = 5;
            const WAIT_BUDGET: Duration = Duration::from_secs(180);
            let mut waited = Duration::ZERO;
            let mut model_failed_non_tool = false;
            for attempt in 1..=MAX_ATTEMPTS {
                crate::ui::set_spinner_message(&format!(
                    "{} · {} (try {}/{})",
                    if attempt == 1 { "Asking" } else { "Retrying" },
                    model,
                    attempt,
                    MAX_ATTEMPTS
                ));
                match route.provider.chat(&model, &req_for_call).await {
                    Ok(resp) => {
                        let key = format!("{}:{}", route.provider_name, model);
                        self.cooldowns.remove(&key);
                        if let Some((pp, pm)) = &primary_key {
                            if pp != &route.provider_name || pm != &model {
                                self.last_fell_back = Some(format!("{}:{}", pp, pm));
                            }
                        }
                        self.last_provider = Some(route.provider_name.clone());
                        self.last_model = Some(resp.model.clone());
                        let model_name = resp.model.clone();
                        return Ok((resp, route.provider_name.clone(), model_name));
                    }
                    Err(e) => {
                        let pe = e.downcast_ref::<ProviderError>();
                        let retryable = pe.map(|p| p.retryable).unwrap_or(false);
                        let is_tool_err = pe.and_then(|p| p.error_code.as_deref()) == Some("tool_use_failed");
                        let msg = format!("{}:{} -> {}", route.provider_name, model, e);
                        if retryable && attempt < MAX_ATTEMPTS {
                            if let Some(cap) = capped_max_tokens_from_error(&e, req_for_call.max_tokens) {
                                req_for_call.max_tokens = Some(cap);
                            }
                            let (delay, reason) = retry_delay(&e, attempt);
                            if reason != "rate limit" || waited + delay <= WAIT_BUDGET {
                                waited += delay;
                                crate::ui::set_spinner_message(&format!(
                                    "Waiting {:.0}s ({}) · {}",
                                    delay.as_secs_f64(),
                                    reason,
                                    model
                                ));
                                tokio::time::sleep(delay).await;
                                continue;
                            }
                        }
                        let fatal_auth = pe
                            .and_then(|p| p.status)
                            .map(|s| s == 401 || s == 403)
                            .unwrap_or(false);
                        if !msg.is_empty() {
                            errors.push(msg);
                        }
                        if !is_tool_err {
                            model_failed_non_tool = true;
                        }
                        if fatal_auth {
                            skip_routes.push(ri);
                        }
                        break;
                    }
                }
            }
            if model_failed_non_tool {
                let key = format!("{}:{}", route.provider_name, model);
                self.cooldowns.insert(key, Instant::now() + MODEL_COOLDOWN);
            }
        }
        let mut msg = format!("all model calls failed:\n{}", errors.join("\n"));
        if errors.iter().any(|e| e.contains("free daily quota") || e.contains("free-models-per-day")) {
            msg.push_str("\nHint: the free daily quota is used up. Wait for the reset, or add credits and run: evo config set openrouter.mode default");
        }
        bail!("{}", msg)
    }

    /// Convenience: single text completion without tools.
    pub async fn complete(&mut self, messages: Vec<Message>) -> Result<String> {
        let (resp, _, _) = self.chat(ChatRequest::simple(messages)).await?;
        Ok(resp.content.unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider_err(retry_after: Option<Duration>, status: Option<u16>, message: &str) -> anyhow::Error {
        anyhow::Error::new(ProviderError {
            message: message.to_string(),
            retryable: true,
            status,
            retry_after,
            error_code: None,
        })
    }

    #[test]
    fn retry_hint_parses_provider_messages() {
        assert_eq!(
            retry_hint_from_message("HTTP 429: ... Please try again in 13.9275s. Need more tokens?"),
            Some(13.9275)
        );
        assert_eq!(retry_hint_from_message("Please retry in 11.8s"), Some(11.8));
        assert_eq!(
            retry_hint_from_message("Please try again in 1m31.152s. Need more tokens?"),
            Some(91.152)
        );
        assert_eq!(retry_hint_from_message("no hint here"), None);
    }

    #[test]
    fn retry_delay_uses_larger_of_header_and_body_hint() {
        // A header can round down to a fraction of a second while the body still asks for 13.9s.
        let err = provider_err(
            Some(Duration::from_millis(200)),
            Some(429),
            "HTTP 429: rate limit: Please try again in 13.9s",
        );
        let (delay, reason) = retry_delay(&err, 1);
        assert_eq!(reason, "rate limit");
        assert!(delay.as_secs_f64() >= 14.0, "delay was {:?}", delay);

        // Header larger than the body hint wins.
        let err = provider_err(
            Some(Duration::from_secs(30)),
            Some(429),
            "HTTP 429: rate limit: Please try again in 5s",
        );
        let (delay, _) = retry_delay(&err, 1);
        assert!(delay.as_secs_f64() >= 30.0, "delay was {:?}", delay);
    }

    #[test]
    fn retry_delay_without_hints_uses_rate_limit_backoff() {
        let err = provider_err(None, Some(429), "HTTP 429: too many requests");
        let (delay, reason) = retry_delay(&err, 1);
        assert_eq!(reason, "rate limit");
        assert!(delay.as_secs() >= 15);
    }
}
