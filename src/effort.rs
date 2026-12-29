//! Thinking effort levels.
//!
//! Each provider has its own name, values and supported models:
//! - Gemini: `generationConfig.thinkingConfig.thinkingLevel`
//! - Anthropic: `output_config.effort`
//! - OpenAI (Chat Completions): `reasoning_effort`
//! - OpenRouter: `reasoning.effort` (unified gateway values)
//! - Ollama: `reasoning.effort` (model-defined values from `/api/show`)

use crate::config::{Config, ProviderConfig};
use crate::providers::http_client;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::path::Path;

/// Canonical levels from lowest to highest.
pub const LEVELS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

fn rank(level: &str) -> Option<usize> {
    LEVELS.iter().position(|l| *l == level)
}

fn subset(levels: &[&str]) -> Vec<String> {
    levels.iter().map(|s| s.to_string()).collect()
}

/// Pick the level to send for a model. If the requested level is not supported,
/// use the highest supported level at or below it (or the lowest supported one).
pub fn pick_nearest(requested: &str, supported: &[String]) -> Option<String> {
    let want = requested.trim().to_lowercase();
    if supported.is_empty() {
        return None;
    }
    if supported.iter().any(|l| l == &want) {
        return Some(want);
    }
    let want_rank = rank(&want)?;
    let mut best: Option<(usize, &String)> = None;
    for l in supported {
        if let Some(r) = rank(l) {
            if r <= want_rank && best.map(|(br, _)| r > br).unwrap_or(true) {
                best = Some((r, l));
            }
        }
    }
    if let Some((_, l)) = best {
        return Some(l.clone());
    }
    // Requested is below every supported level: use the lowest supported one.
    supported
        .iter()
        .filter_map(|l| rank(l).map(|r| (r, l)))
        .min_by_key(|(r, _)| *r)
        .map(|(_, l)| l.clone())
}

/// Static level table for providers whose model list does not expose effort
/// support (Gemini, Anthropic and OpenAI).
pub fn levels_for(provider: &str, model: &str) -> Vec<String> {
    let m = model.trim().to_lowercase();
    let m = m.strip_prefix("models/").unwrap_or(&m);
    match provider {
        "gemini" => gemini_levels(m),
        "anthropic" => anthropic_levels(m),
        "openai" => openai_levels(m),
        "groq" => groq_levels(m),
        _ => Vec::new(),
    }
}

fn gemini_levels(m: &str) -> Vec<String> {
    if !m.starts_with("gemini") {
        return Vec::new();
    }
    let low_mid_high = subset(&["low", "medium", "high"]);
    let minimal_high = subset(&["minimal", "low", "medium", "high"]);
    if m.starts_with("gemini-helium") {
        // Helium (and Helium cyber variants) support all five levels.
        return subset(&["minimal", "low", "medium", "high", "xhigh"]);
    }
    if m.starts_with("gemini-4-neon") || m.starts_with("gemini-4-hydrogen") {
        return subset(&["low", "medium", "high", "xhigh"]);
    }
    if m.starts_with("gemini-4-carbon") || m.starts_with("gemini-4-argon") {
        return low_mid_high;
    }
    if m.starts_with("gemini-3.8-flash") {
        return low_mid_high;
    }
    if m.starts_with("gemini-3.1-flash-lite-image") {
        return subset(&["minimal", "high"]);
    }
    if m.starts_with("gemini-3.1-pro") {
        return low_mid_high;
    }
    if m.starts_with("gemini-3-pro") {
        return subset(&["low", "high"]);
    }
    if m.starts_with("gemini-3.6-flash")
        || m.starts_with("gemini-3.5-flash-lite")
        || m.starts_with("gemini-3.1-flash-lite")
        || m.starts_with("gemini-3-flash")
        || m.starts_with("gemini-robotics")
    {
        return minimal_high;
    }
    if m.starts_with("gemini-2.5-flash-lite") {
        return low_mid_high;
    }
    if m.starts_with("gemini-4") {
        return low_mid_high;
    }
    if m.starts_with("gemini-3") {
        return minimal_high;
    }
    // Gemini 2.0, 2.5 Flash and 2.5 Pro do not support thinking levels.
    Vec::new()
}

fn anthropic_levels(m: &str) -> Vec<String> {
    let rest = m.strip_prefix("claude-").unwrap_or(m);
    // Remove a trailing date suffix such as -20251101.
    let rest = match rest.rsplit_once('-') {
        Some((head, tail)) if tail.len() == 8 && tail.chars().all(|c| c.is_ascii_digit()) => head,
        _ => rest,
    };
    let all_five = || subset(&["low", "medium", "high", "xhigh", "max"]);
    let no_xhigh = || subset(&["low", "medium", "high", "max"]);
    if rest.starts_with("fable") || rest.starts_with("mythos") {
        return all_five();
    }
    let parts: Vec<&str> = rest.split('-').collect();
    if parts.len() < 3 {
        return Vec::new();
    }
    let family = parts[0];
    let major: u32 = match parts[1].parse() {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let minor: u32 = parts[2].parse().unwrap_or(0);
    match family {
        "opus" => {
            if major >= 5 || (major == 4 && minor >= 7) {
                all_five()
            } else if major == 4 && minor == 6 {
                no_xhigh()
            } else if major == 4 && minor == 5 {
                subset(&["low", "medium", "high"])
            } else {
                Vec::new()
            }
        }
        "sonnet" => {
            if major >= 5 {
                all_five()
            } else if major == 4 && minor == 6 {
                no_xhigh()
            } else {
                Vec::new()
            }
        }
        "haiku" => {
            if major > 5 || (major == 5 && minor >= 5) {
                all_five()
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn openai_levels(m: &str) -> Vec<String> {
    // OpenAI Chat Completions uses reasoning_effort. Values depend on the model,
    // and "max" is Responses API only (use xhigh in Chat Completions).
    if m.contains("gpt-6.3-astra") || m.contains("gpt-6.2-astra") || m.contains("gpt-6.2-sol") {
        return subset(&["low", "medium", "high", "xhigh"]);
    }
    if m.contains("gpt-6.1-terra")
        || m.contains("gpt-6-luna")
        || m.contains("gpt-6-sol")
        || m.contains("gpt-6.1-sol")
        || m.contains("gpt-6-astra")
        || m.contains("gpt-5.6")
    {
        return subset(&["low", "medium", "high", "xhigh"]);
    }
    if m.contains("gpt-5.4") || m.contains("gpt-5.5") || m.contains("gpt-5.2") {
        return subset(&["low", "medium", "high", "xhigh"]);
    }
    if m.starts_with("gpt-5") {
        return subset(&["minimal", "low", "medium", "high"]);
    }
    if m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4") {
        return subset(&["low", "medium", "high"]);
    }
    Vec::new()
}

fn groq_levels(m: &str) -> Vec<String> {
    // Groq accepts reasoning_effort only on some models; other values return 400.
    if m.contains("gpt-oss-safeguard") {
        return Vec::new();
    }
    if m.contains("gpt-oss-20b") || m.contains("gpt-oss-120b") {
        return subset(&["low", "medium", "high"]);
    }
    if m.contains("qwen3.8-27b") {
        return subset(&["low", "medium", "high"]);
    }
    if m.contains("muse-spark-open") {
        return subset(&["low", "medium", "high", "xhigh"]);
    }
    Vec::new()
}

/// Supported effort levels for the active provider and model.
/// OpenRouter and Ollama are asked directly, because support is per model there.
pub async fn resolve(cfg: &Config, _dir: &Path, provider: &str, model: &str) -> Result<Vec<String>> {
    match provider {
        "openrouter" => openrouter_levels(cfg, model).await,
        "ollama" => ollama_levels(cfg, model).await,
        _ => Ok(levels_for(provider, model)),
    }
}

async fn openrouter_levels(cfg: &Config, model: &str) -> Result<Vec<String>> {
    if model.trim().is_empty() {
        return Ok(Vec::new());
    }
    let p: &ProviderConfig = &cfg.openrouter;
    let client = http_client(p.timeout_seconds)?;
    let url = format!("{}/models", p.base_url.trim_end_matches('/'));
    let resp = client.get(&url).send().await?;
    let parsed = crate::providers::read_response(resp).await?;
    let arr = parsed["data"].as_array().cloned().unwrap_or_default();
    let entry = arr
        .iter()
        .find(|m| m["id"].as_str() == Some(model))
        .ok_or_else(|| anyhow!("model '{}' was not found in the OpenRouter catalog", model))?;
    let reasoning = &entry["reasoning"];
    if !reasoning.is_object() {
        return Ok(Vec::new());
    }
    match reasoning.get("supported_efforts") {
        Some(Value::Array(items)) => {
            let mut out: Vec<String> = items
                .iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.to_lowercase())
                .filter(|s| rank(s).is_some())
                .collect();
            out.sort_by_key(|s| rank(s).unwrap_or(0));
            out.dedup();
            Ok(out)
        }
        // null means all gateway effort values are accepted.
        Some(Value::Null) => Ok(subset(&LEVELS)),
        None => Ok(subset(&LEVELS)),
        _ => Ok(Vec::new()),
    }
}

async fn ollama_levels(cfg: &Config, model: &str) -> Result<Vec<String>> {
    if model.trim().is_empty() {
        return Ok(Vec::new());
    }
    let p: &ProviderConfig = &cfg.ollama;
    let client = http_client(p.timeout_seconds)?;
    let base = p.base_url.trim_end_matches('/');
    let root = base.strip_suffix("/v1").unwrap_or(base);
    let resp = client
        .post(format!("{}/api/show", root))
        .json(&json!({ "model": model }))
        .send()
        .await?;
    let parsed = crate::providers::read_response(resp).await?;
    let thinking = &parsed["thinking"];
    let values = thinking["values"].as_array().cloned().unwrap_or_default();
    let mut named: Vec<String> = values
        .iter()
        .filter_map(|v| v.as_str())
        .map(|s| s.to_lowercase())
        .filter(|s| rank(s).is_some())
        .collect();
    named.sort_by_key(|s| rank(s).unwrap_or(0));
    named.dedup();
    if !named.is_empty() {
        return Ok(named);
    }
    if values.iter().any(|v| v.as_bool() == Some(true)) {
        // Boolean thinking models accept compatibility effort aliases.
        return Ok(subset(&["low", "medium", "high"]));
    }
    Ok(Vec::new())
}
