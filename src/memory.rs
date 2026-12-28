use crate::config::{skill_path, Config};
use crate::db::{EpisodicMemory, SemanticMemory, SkillRecord, Store};
use crate::providers::truncate;
use anyhow::Result;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub struct RetrievedSkill {
    pub skill: SkillRecord,
    pub content: String,
}

pub struct Retrieval {
    pub episodic: Vec<EpisodicMemory>,
    pub semantic: Vec<SemanticMemory>,
    pub skills: Vec<RetrievedSkill>,
}

/// Extract simple search keywords from a query. Common filler words are skipped.
pub fn keywords(query: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "into", "from", "then", "than", "are",
        "was", "were", "you", "your", "its", "has", "have", "had", "not", "but", "all", "can",
        "will", "should", "would", "could", "use", "using", "create", "write", "read", "make",
        "file", "files", "named", "contains", "content", "verify", "check", "only", "exactly",
        "please", "each", "about", "after", "before", "also", "them", "they", "objective",
    ];
    let mut out: Vec<String> = Vec::new();
    for w in query
        .to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-' || c == ':'))
    {
        if w.len() >= 3 && !STOP.contains(&w) && !out.iter().any(|x| x == w) {
            out.push(w.to_string());
        }
        if out.len() >= 8 {
            break;
        }
    }
    out
}

/// Minimum number of terms that must match for a skill to be injected.
fn needed_hits(term_count: usize) -> usize {
    if term_count <= 1 {
        1
    } else if term_count == 2 {
        2
    } else {
        (((term_count as f64) * 0.34).ceil() as usize).max(2)
    }
}

fn skill_matches(sk: &SkillRecord, terms: &[String]) -> bool {
    if terms.is_empty() {
        return true;
    }
    let hay = format!("{} {}", sk.name, sk.description).to_lowercase();
    let hits = terms.iter().filter(|t| hay.contains(t.as_str())).count();
    hits >= needed_hits(terms.len())
}

/// Hybrid retrieval: keyword hits first, then vector hits (local or Qdrant) fill the remaining slots.
pub async fn retrieve_hybrid(
    store: &Arc<Mutex<Store>>,
    cfg: &Config,
    dir: &Path,
    query: &str,
    top_k: usize,
) -> Result<Retrieval> {
    let k = top_k.max(1);
    let terms = keywords(query);
    let mut r = {
        let s = store.lock().map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        retrieve(&s, dir, query, k)?
    };
    let hits = crate::vectors::query_vectors(store, cfg, dir, query, k * 2, &["episodic", "semantic", "skill"]).await;
    for (kind, ref_id, _score) in hits {
        match kind.as_str() {
            "episodic" if r.episodic.len() < k && !r.episodic.iter().any(|e| e.id == ref_id) => {
                let found = {
                    let s = store.lock().map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    s.get_episodic(&ref_id)?
                };
                if let Some(e) = found {
                    r.episodic.push(e);
                }
            }
            "semantic" if r.semantic.len() < k && !r.semantic.iter().any(|e| e.id == ref_id) => {
                let found = {
                    let s = store.lock().map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    s.get_semantic(&ref_id)?
                };
                if let Some(f) = found {
                    r.semantic.push(f);
                }
            }
            "skill" if r.skills.len() < 3 && !r.skills.iter().any(|s| s.skill.id == ref_id) => {
                let found = {
                    let s = store.lock().map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    s.get_skill(&ref_id)?
                };
                if let Some(sk) = found {
                    // Only active skills are eligible, even when they still have a vector.
                    if sk.status != "active" || !skill_matches(&sk, &terms) {
                        continue;
                    }
                    let md = std::fs::read_to_string(skill_path(dir, &sk.path).join("SKILL.md")).unwrap_or_default();
                    r.skills.push(RetrievedSkill { skill: sk, content: truncate(&md, 1800) });
                }
            }
            _ => {}
        }
    }
    Ok(r)
}

/// Keyword retrieval over episodic memory, semantic memory and active skills.
pub fn retrieve(store: &Store, dir: &Path, query: &str, top_k: usize) -> Result<Retrieval> {
    let k = top_k.max(1) as i64;
    let terms = keywords(query);
    let episodic = store.search_episodic(&terms, k)?;
    let semantic = store.search_semantic(&terms, k)?;
    let skills_found = store.search_skills(&terms, 3)?;
    let mut skills = Vec::new();
    for s in skills_found {
        let md_path = skill_path(dir, &s.path).join("SKILL.md");
        let content = std::fs::read_to_string(&md_path).unwrap_or_default();
        skills.push(RetrievedSkill {
            skill: s,
            content: truncate(&content, 1800),
        });
    }
    Ok(Retrieval { episodic, semantic, skills })
}

pub fn format_context(r: &Retrieval) -> String {    let mut out = String::new();
    if !r.episodic.is_empty() {
        out.push_str("Past episodes (objective | outcome | lessons):\n");
        for e in &r.episodic {
            out.push_str(&format!(
                "- {} | {} | {}\n",
                truncate(&e.objective, 140),
                truncate(&e.outcome, 80),
                truncate(&e.lessons, 200)
            ));
        }
    }
    if !r.semantic.is_empty() {
        out.push_str("Known facts:\n");
        for f in &r.semantic {
            out.push_str(&format!("- {} (confidence {:.2})\n", truncate(&f.fact, 240), f.confidence));
        }
    }
    for s in &r.skills {
        out.push_str(&format!(
            "Skill '{}' v{} ({}): {}\n{}\n",
            s.skill.name,
            s.skill.current_version,
            s.skill.status,
            s.skill.description,
            s.content
        ));
    }
    out
}
