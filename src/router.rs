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
                                tokio::time::sleep(Duration::from_millis(1200)).await;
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
