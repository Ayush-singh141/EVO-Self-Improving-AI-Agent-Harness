use crate::config::ProviderConfig;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A model from the OpenRouter catalog (`GET /api/v1/models`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OrModel {
    pub id: String,
    pub name: String,
    pub context_length: u64,
    pub prompt_price: f64,
    pub completion_price: f64,
    pub supports_tools: bool,
}

impl OrModel {
    /// Free means: id ends with ":free" or both prompt and completion price are zero.
    pub fn is_free(&self) -> bool {
        self.id.ends_with(":free") || (self.prompt_price == 0.0 && self.completion_price == 0.0)
    }
}

pub async fn fetch_models(client: &reqwest::Client, base_url: &str) -> anyhow::Result<Vec<OrModel>> {
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let resp = client.get(&url).send().await?;
    let parsed: Value = super::read_response(resp).await?;
    let arr = parsed["data"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for m in arr {
        let id = m["id"].as_str().unwrap_or_default().to_string();
        // Skip empty ids and variant aliases (ids starting with '~').
        if id.is_empty() || id.starts_with('~') {
            continue;
        }
        let price = |key: &str| -> f64 {
            let v = &m["pricing"][key];
            if let Some(s) = v.as_str() {
                s.parse::<f64>().unwrap_or(-1.0)
            } else if let Some(f) = v.as_f64() {
                f
            } else {
                -1.0
            }
        };
        let prompt_price = price("prompt");
        let completion_price = price("completion");
        let supports_tools = m["supported_parameters"]
            .as_array()
            .map(|a| a.iter().any(|v| v.as_str() == Some("tools")))
            .unwrap_or(false);
        out.push(OrModel {
            id,
            name: m["name"].as_str().unwrap_or_default().to_string(),
            context_length: m["context_length"].as_u64().or_else(|| m["top_provider"]["context_length"].as_u64()).unwrap_or(0),
            // Unknown pricing (-1) is never treated as free unless the id says ":free".
            prompt_price: if prompt_price < 0.0 { 1.0 } else { prompt_price },
            completion_price: if completion_price < 0.0 { 1.0 } else { completion_price },
            supports_tools,
        });
    }
    Ok(out)
}

/// Build the ordered list of models the router may try for OpenRouter.
///
/// - mode "free": only zero-price models (id ending in ":free" or price 0). An explicit
///   non-free model is ignored in this mode.
/// - mode "default": explicit model first, then the preferred mix of paid and free models,
///   then other tool-capable models (free first, then paid), ordered by context length.
pub fn select_candidates(models: &[OrModel], cfg: &ProviderConfig) -> Vec<String> {
    let free_only = cfg.model_mode.eq_ignore_ascii_case("free");
    let explicit = cfg.model.trim().to_string();
    let mut out: Vec<String> = Vec::new();
    let push = |out: &mut Vec<String>, id: String| {
        if !id.is_empty() && !out.iter().any(|x| x == &id) {
            out.push(id);
        }
    };

    let known = |id: &str| models.iter().find(|m| m.id == id);
    let model_is_free = |id: &str| -> bool {
        match known(id) {
            Some(m) => m.is_free(),
            None => id.ends_with(":free"),
        }
    };
    let has_tools = |id: &str| -> bool { known(id).map(|m| m.supports_tools).unwrap_or(true) };

    if !explicit.is_empty() && (!free_only || model_is_free(&explicit)) {
        push(&mut out, explicit);
    }

    let pref = if free_only { &cfg.free_preferred } else { &cfg.default_preferred };
    for p in pref {
        if free_only && !model_is_free(p) {
            continue;
        }
        if models.is_empty() || (has_tools(p) && known(p).is_some()) {
            push(&mut out, p.clone());
        }
        if out.len() >= 6 {
            break;
        }
    }

    if !models.is_empty() {
        let mut free_tools: Vec<&OrModel> = models.iter().filter(|m| m.supports_tools && m.is_free()).collect();
        free_tools.sort_by(|a, b| b.context_length.cmp(&a.context_length));
        let mut paid_tools: Vec<&OrModel> = models.iter().filter(|m| m.supports_tools && !m.is_free()).collect();
        paid_tools.sort_by(|a, b| b.context_length.cmp(&a.context_length));

        if free_only {
            for m in free_tools {
                if out.len() >= 6 {
                    break;
                }
                push(&mut out, m.id.clone());
            }
        } else {
            // Mixed pool: free models (low cost) and paid models (higher quality) in one candidate list.
            for m in free_tools.into_iter().chain(paid_tools.into_iter()) {
                if out.len() >= 6 {
                    break;
                }
                push(&mut out, m.id.clone());
            }
        }
    }

    if out.is_empty() {
        // Catalog unavailable: fall back to preferences only.
        for p in pref {
            if free_only && !p.ends_with(":free") {
                continue;
            }
            push(&mut out, p.clone());
        }
    }
    out.truncate(6);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, price: f64, tools: bool, ctx: u64) -> OrModel {
        OrModel {
            id: id.into(),
            name: id.into(),
            context_length: ctx,
            prompt_price: price,
            completion_price: price,
            supports_tools: tools,
        }
    }

    fn cfg(mode: &str, explicit: &str) -> ProviderConfig {
        ProviderConfig {
            model_mode: mode.into(),
            model: explicit.into(),
            ..Default::default()
        }
    }

    #[test]
    fn free_mode_never_returns_paid_models() {
        let models = vec![
            model("paid/big", 0.005, true, 128_000),
            model("free/small:free", 0.0, true, 32_000),
            model("free/zero", 0.0, true, 64_000),
            model("paid/nonfree-explicit", 0.01, true, 200_000),
        ];
        let c = cfg("free", "paid/nonfree-explicit");
        let got = select_candidates(&models, &c);
        assert!(got.contains(&"free/zero".to_string()));
        assert!(got.contains(&"free/small:free".to_string()));
        assert!(!got.contains(&"paid/big".to_string()));
        assert!(!got.contains(&"paid/nonfree-explicit".to_string()));
        // Largest free tool-capable model comes first when no explicit free model is configured.
        assert_eq!(got[0], "free/zero");
    }

    #[test]
    fn free_mode_keeps_explicit_free_model_first() {
        let models = vec![model("paid/big", 0.005, true, 128_000), model("a/b:free", 0.0, true, 8_000)];
        let c = cfg("free", "a/b:free");
        let got = select_candidates(&models, &c);
        assert_eq!(got[0], "a/b:free");
    }

    #[test]
    fn default_mode_mixes_paid_and_free() {
        let models = vec![
            model("paid/big", 0.005, true, 128_000),
            model("free/small:free", 0.0, true, 32_000),
            model("paid/no-tools", 0.001, false, 128_000),
        ];
        let c = cfg("default", "paid/big");
        let got = select_candidates(&models, &c);
        assert_eq!(got[0], "paid/big");
        assert!(got.contains(&"free/small:free".to_string()));
        assert!(!got.contains(&"paid/no-tools".to_string()));
    }
}
