use crate::config::Config;
use crate::db::Store;
use crate::providers::truncate;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Deterministic feature-hashing embedder. Works offline with no API key.
pub fn local_embed(text: &str, dim: usize) -> Vec<f32> {
    let dim = dim.max(16);
    let mut v = vec![0f32; dim];
    let lower = text.to_lowercase();
    let add = |tok: &str, w: f32, v: &mut Vec<f32>| {
        let h = fnv1a(tok.as_bytes());
        let idx = (h % dim as u64) as usize;
        let sign = if (h >> 63) & 1 == 0 { 1.0 } else { -1.0 };
        v[idx] += sign * w;
    };
    for word in lower.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')) {
        if word.len() < 2 {
            continue;
        }
        add(word, 1.0, &mut v);
        let chars: Vec<char> = word.chars().collect();
        if chars.len() >= 4 {
            for win in chars.windows(3) {
                let tri: String = win.iter().collect();
                add(&format!("~{}", tri), 0.3, &mut v);
            }
        }
    }
    normalize(&mut v);
    v
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn normalize(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

pub fn cosine(a: &[f32], b: &[f32]) -> Option<f32> {
    if a.is_empty() || a.len() != b.len() {
        return None;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for i in 0..a.len() {
        dot += a[i] * b[i];
        na += a[i] * a[i];
        nb += b[i] * b[i];
    }
    if na == 0.0 || nb == 0.0 {
        return None;
    }
    Some(dot / (na.sqrt() * nb.sqrt()))
}

/// Embed texts with the configured provider, or with the local embedder.
pub async fn embed_texts(cfg: &Config, dir: &Path, texts: &[String]) -> Result<Vec<Vec<f32>>> {
    if texts.is_empty() {
        return Ok(vec![]);
    }
    let provider = cfg.embedding_provider.trim();
    if !provider.is_empty() && !provider.eq_ignore_ascii_case("local") {
        match remote_embed(cfg, dir, provider, texts).await {
            Ok(v) if v.len() == texts.len() => return Ok(v),
            Ok(_) => eprintln!("warning: embedding provider returned an unexpected result count; using local embedder"),
            Err(e) => eprintln!("warning: remote embeddings failed ({}); using local embedder", e),
        }
    }
    Ok(texts.iter().map(|t| local_embed(t, cfg.embedding_dim)).collect())
}

async fn remote_embed(cfg: &Config, dir: &Path, provider: &str, texts: &[String]) -> Result<Vec<Vec<f32>>> {
    if !matches!(provider, "openai" | "openrouter" | "ollama") {
        bail!("embedding provider '{}' is not OpenAI-compatible (use openai, openrouter, ollama)", provider);
    }
    let p = cfg
        .provider_cfg(provider)
        .ok_or_else(|| anyhow!("unknown provider '{}'", provider))?
        .clone();
    let key = cfg.api_key(dir, provider);
    if provider != "ollama" && key.is_none() {
        bail!("no API key for embedding provider '{}'", provider);
    }
    let client = crate::providers::http_client(p.timeout_seconds)?;
    let compat = crate::providers::openai::OpenAiCompat::new(
        provider,
        client,
        &p.base_url,
        key,
        Some(p.referer.clone()),
        Some(p.title.clone()),
    );
    use crate::providers::Provider;
    compat.embed(&cfg.embedding_model, texts).await
}

/// Index new episodic, semantic and skill records. Also pushes vectors to Qdrant when configured.
pub async fn sync_index(store: &Arc<Mutex<Store>>, cfg: &Config, dir: &Path) -> Result<usize> {
    let pending: Vec<(String, String, String)> = {
        let s = store.lock().map_err(|_| anyhow!("store lock poisoned"))?;
        let mut existing: std::collections::HashSet<String> = Default::default();
        for k in ["episodic", "semantic", "skill"] {
            for r in s.embedding_refs(k)? {
                existing.insert(format!("{}:{}", k, r));
            }
        }
        let mut pending = Vec::new();
        for e in s.list_episodic(100_000)? {
            if !existing.contains(&format!("episodic:{}", e.id)) {
                pending.push((
                    "episodic".to_string(),
                    e.id.clone(),
                    format!("{} {} {} {}", e.objective, e.summary, e.outcome, e.lessons),
                ));
            }
        }
        for f in s.list_semantic(100_000)? {
            if !existing.contains(&format!("semantic:{}", f.id)) {
                pending.push(("semantic".to_string(), f.id.clone(), format!("{} {}", f.subject, f.fact)));
            }
        }
        for sk in s.list_skills()? {
            if !existing.contains(&format!("skill:{}", sk.id)) {
                pending.push(("skill".to_string(), sk.id.clone(), format!("{} {}", sk.name, sk.description)));
            }
        }
        pending
    };

    let mut count = 0usize;
    for chunk in pending.chunks(32) {
        let texts: Vec<String> = chunk.iter().map(|(_, _, t)| truncate(t, 2000)).collect();
        let vectors = embed_texts(cfg, dir, &texts).await?;
        let s = store.lock().map_err(|_| anyhow!("store lock poisoned"))?;
        for ((kind, ref_id, text), vec) in chunk.iter().zip(vectors.iter()) {
            s.upsert_embedding(kind, ref_id, text, vec)?;
            count += 1;
        }
    }

    if cfg.vector_store.eq_ignore_ascii_case("qdrant") {
        let all = {
            let s = store.lock().map_err(|_| anyhow!("store lock poisoned"))?;
            s.list_embeddings(&[])?
        };
        if !all.is_empty() {
            if let Err(e) = qdrant_sync(cfg, &all).await {
                eprintln!("warning: Qdrant sync failed ({}); local vectors stay active", e);
            }
        }
    }
    Ok(count)
}

/// Vector search. Uses Qdrant when configured, otherwise SQLite-stored vectors.
pub async fn query_vectors(
    store: &Arc<Mutex<Store>>,
    cfg: &Config,
    dir: &Path,
    text: &str,
    limit: usize,
    kinds: &[&str],
) -> Vec<(String, String, f32)> {
    let limit = limit.max(1);
    let query = match embed_texts(cfg, dir, &[text.to_string()]).await {
        Ok(v) if !v.is_empty() => v[0].clone(),
        _ => local_embed(text, cfg.embedding_dim),
    };
    if cfg.vector_store.eq_ignore_ascii_case("qdrant") {
        match qdrant_search(cfg, &query, limit).await {
            Ok(hits) if !hits.is_empty() => return hits,
            Ok(_) => {}
            Err(e) => eprintln!("warning: Qdrant search failed ({}); using local vectors", e),
        }
    }
    let items = match store.lock() {
        Ok(s) => s.list_embeddings(kinds).unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let mut scored: Vec<(String, String, f32)> = items
        .into_iter()
        .filter_map(|(kind, ref_id, _text, vec)| cosine(&query, &vec).map(|s| (kind, ref_id, s)))
        .filter(|(_, _, s)| *s > 0.05)
        .collect();
    scored.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(limit);
    scored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_embeddings_rank_related_text_higher() {
        let a = local_embed("write a rust file that says hello world", 128);
        let b = local_embed("rust file write hello", 128);
        let c = local_embed("invoice accounting spreadsheet totals", 128);
        assert_eq!(a.len(), 128);
        assert!(cosine(&a, &b).unwrap() > cosine(&a, &c).unwrap());
        assert!(cosine(&a, &local_embed("x", 64)).is_none());
    }
}

// ---------- Qdrant REST client ----------

fn qdrant_http() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().timeout(Duration::from_secs(10)).build()?)
}

fn point_id(kind: &str, ref_id: &str) -> String {
    uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, format!("evo:{}:{}", kind, ref_id).as_bytes()).to_string()
}

async fn qdrant_sync(cfg: &Config, items: &[(String, String, String, Vec<f32>)]) -> Result<()> {
    let client = qdrant_http()?;
    let base = cfg.qdrant_url.trim_end_matches('/');
    let collection = &cfg.qdrant_collection;
    let dim = items[0].3.len();
    let check = client.get(format!("{}/collections/{}", base, collection)).send().await?;
    if !check.status().is_success() {
        let create = client
            .put(format!("{}/collections/{}", base, collection))
            .json(&json!({"vectors": {"size": dim, "distance": "Cosine"}}))
            .send()
            .await?;
        if !create.status().is_success() {
            bail!("cannot create collection '{}': HTTP {}", collection, create.status());
        }
    }
    for chunk in items.chunks(64) {
        let points: Vec<Value> = chunk
            .iter()
            .map(|(kind, ref_id, text, vec)| {
                json!({
                    "id": point_id(kind, ref_id),
                    "vector": vec,
                    "payload": {"kind": kind, "ref_id": ref_id, "text": truncate(text, 800)}
                })
            })
            .collect();
        let resp = client
            .put(format!("{}/collections/{}/points?wait=true", base, collection))
            .json(&json!({"points": points}))
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("upsert failed: HTTP {}", resp.status());
        }
    }
    Ok(())
}

async fn qdrant_search(cfg: &Config, vector: &[f32], limit: usize) -> Result<Vec<(String, String, f32)>> {
    let client = qdrant_http()?;
    let base = cfg.qdrant_url.trim_end_matches('/');
    let resp = client
        .post(format!("{}/collections/{}/points/search", base, cfg.qdrant_collection))
        .json(&json!({"vector": vector, "limit": limit, "with_payload": true}))
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        if status.as_u16() == 404 {
            // First run: the collection does not exist yet. Create it and return no hits.
            let create = client
                .put(format!("{}/collections/{}", base, cfg.qdrant_collection))
                .json(&json!({"vectors": {"size": vector.len(), "distance": "Cosine"}}))
                .send()
                .await?;
            if !create.status().is_success() {
                bail!("cannot create collection '{}': HTTP {}", cfg.qdrant_collection, create.status());
            }
            return Ok(Vec::new());
        }
        bail!("search failed: HTTP {}", status);
    }
    let body: Value = resp.json().await?;
    let mut out = Vec::new();
    if let Some(arr) = body["result"].as_array() {
        for hit in arr {
            let kind = hit["payload"]["kind"].as_str().unwrap_or_default().to_string();
            let ref_id = hit["payload"]["ref_id"].as_str().unwrap_or_default().to_string();
            let score = hit["score"].as_f64().unwrap_or(0.0) as f32;
            if !kind.is_empty() && !ref_id.is_empty() {
                out.push((kind, ref_id, score));
            }
        }
    }
    Ok(out)
}
