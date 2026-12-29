use crate::config::{Config, ProviderConfig};
use crate::providers::openai::OpenAiCompat;
use crate::providers::openrouter;
use crate::providers::{anthropic::AnthropicProvider, gemini::GeminiProvider, http_client, ChatRequest, ChatResponse, Message, Provider, ProviderError};
use anyhow::{anyhow, bail, Result};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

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

/// Delay before one retry: use the provider's own wait hint when it gives one
/// (Gemini says "Please retry in 11.8s"), capped at 65 seconds.
fn retry_delay(e: &anyhow::Error) -> Duration {
    let msg = format!("{:#}", e);
    // Gemini: "Please retry in 11.8s". Groq: "Please try again in 6s".
    let start = msg
        .find("retry in ")
        .map(|p| p + "retry in ".len())
        .or_else(|| msg.find("again in ").map(|p| p + "again in ".len()));
    if let Some(pos) = start {
        let rest = &msg[pos..];
        let num: String = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if let Ok(secs) = num.parse::<f64>() {
            return Duration::from_secs_f64(secs.clamp(1.0, 65.0) + 0.5);
        }
    }
    Duration::from_millis(1200)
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
        for fb in &cfg.fallback_providers {
            if fb == &cfg.provider {
                continue;
            }
            match build_route(cfg, dir, fb).await {
                Ok(r) => routes.push(r),
                Err(e) => eprintln!("warning: fallback provider '{}' skipped: {}", fb, e),
            }
        }
        Ok(Router { routes, last_provider: None, last_model: None })
    }

    pub fn describe(&self) -> Vec<String> {
        self.routes
            .iter()
            .map(|r| format!("{} (mode={}) -> [{}]", r.provider_name, r.mode, r.candidates.join(", ")))
            .collect()
    }

    /// Send a chat request. Tries each candidate model with one retry on rate limits /
    /// server errors, then moves to the next candidate, then to fallback routes.
    pub async fn chat(&mut self, req: ChatRequest) -> Result<(ChatResponse, String, String)> {
        let mut errors: Vec<String> = Vec::new();
        for route in &self.routes {
            for model in &route.candidates {
                for attempt in 1..=2u32 {
                    crate::ui::set_spinner_message(&format!(
                        "{} · {} (try {}/2)",
                        if attempt == 1 { "Asking" } else { "Retrying" },
                        model,
                        attempt
                    ));
                    match route.provider.chat(model, &req).await {
                        Ok(resp) => {
                            self.last_provider = Some(route.provider_name.clone());
                            self.last_model = Some(resp.model.clone());
                            let model_name = resp.model.clone();
                            return Ok((resp, route.provider_name.clone(), model_name));
                        }
                        Err(e) => {
                            let retryable = e
                                .downcast_ref::<ProviderError>()
                                .map(|pe| pe.retryable)
                                .unwrap_or(false);
                            let msg = format!("{}:{} -> {}", route.provider_name, model, e);
                            if retryable && attempt == 1 {
                                tokio::time::sleep(retry_delay(&e)).await;
                                continue;
                            }
                            // Auth errors will not be fixed by switching models.
                            let fatal_auth = e
                                .downcast_ref::<ProviderError>()
                                .and_then(|pe| pe.status)
                                .map(|s| s == 401 || s == 403)
                                .unwrap_or(false);
                            if msg.len() > 0 {
                                errors.push(msg);
                            }
                            if fatal_auth {
                                break;
                            }
                        }
                    }
                }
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
