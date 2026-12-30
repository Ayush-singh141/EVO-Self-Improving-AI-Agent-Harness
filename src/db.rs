use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

pub fn new_id(prefix: &str) -> String {
    let u = uuid::Uuid::new_v4().simple().to_string();
    format!("{}_{}", prefix, &u[..10])
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub turns: i64,
    pub last_objective: String,
    pub last_result: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: String,
    pub session_id: String,
    pub objective: String,
    pub status: String,
    pub current_step: i64,
    pub plan_version: i64,
    pub max_steps: i64,
    pub result: Option<String>,
    pub verified: bool,
    pub learning_status: String,
    pub state_json: Option<String>,
    pub error: Option<String>,
    /// RFC3339 time after which a quota-paused task can be resumed automatically.
    pub resume_after: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepRecord {
    pub id: String,
    pub task_id: String,
    pub idx: i64,
    pub description: String,
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCallRecord {
    pub id: String,
    pub task_id: String,
    pub step_idx: i64,
    pub tool: String,
    pub arguments: String,
    pub validation: String,
    pub result: String,
    pub success: bool,
    pub duration_ms: i64,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EpisodicMemory {
    pub id: String,
    pub task_id: Option<String>,
    pub objective: String,
    pub summary: String,
    pub outcome: String,
    pub success: bool,
    pub lessons: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SemanticMemory {
    pub id: String,
    pub subject: String,
    pub fact: String,
    pub confidence: f64,
    pub provenance: String,
    pub source_task: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SkillRecord {
    pub id: String,
    pub name: String,
    pub description: String,
    pub status: String,
    pub current_version: i64,
    pub path: String,
    pub uses: i64,
    pub test_result: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReflectionRecord {
    pub id: String,
    pub task_id: String,
    pub success: bool,
    pub verified: bool,
    pub observations: Vec<String>,
    pub failure_patterns: Vec<String>,
    pub improvement_candidates: Vec<String>,
    pub reusable_experience: bool,
    pub semantic_facts: Vec<String>,
    pub raw: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProposalRecord {
    pub id: String,
    pub reflection_id: Option<String>,
    pub task_id: Option<String>,
    pub level: i64,
    pub kind: String,
    pub title: String,
    pub rationale: String,
    pub evidence: String,
    pub payload: String,
    pub status: String,
    pub created_at: String,
    pub decided_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvaluationRecord {
    pub id: String,
    pub proposal_id: Option<String>,
    pub suite: String,
    pub candidate: String,
    pub baseline_score: f64,
    pub candidate_score: f64,
    pub regression_rate: f64,
    pub metrics: String,
    pub passed: bool,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VersionRecord {
    pub id: String,
    pub proposal_id: Option<String>,
    pub level: i64,
    pub kind: String,
    pub version: i64,
    pub payload: String,
    pub active: bool,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScheduleRecord {
    pub id: String,
    pub name: String,
    pub objective: String,
    /// "interval" (spec = seconds) or "cron" (spec = 5-field cron expression).
    pub kind: String,
    pub spec: String,
    pub enabled: bool,
    pub auto_approve: bool,
    pub last_run: Option<String>,
    pub next_run: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

pub struct Store {
    pub conn: Connection,
}

#[derive(Clone, Debug, Default)]
pub struct UsageTotals {
    pub requests: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}

#[derive(Clone, Debug, Default)]
pub struct UsageByModel {
    pub model: String,
    pub requests: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}

fn bool_from_i64(v: i64) -> bool {
    v != 0
}

/// Minimum number of query terms that must match for a memory or skill hit.
/// One-word queries need one hit; longer queries need a real share of the terms.
fn required_hits(term_count: usize) -> usize {
    if term_count <= 1 {
        1
    } else if term_count == 2 {
        2
    } else {
        (((term_count as f64) * 0.34).ceil() as usize).max(2)
    }
}

fn token_set(s: &str) -> std::collections::HashSet<String> {
    const STOP: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "into", "from", "then", "than", "are",
        "was", "were", "you", "your", "its", "has", "have", "had", "not", "but", "all", "can",
        "will", "should", "would", "could", "use", "using", "create", "write", "read", "make",
        "file", "files", "named", "contains", "content", "verify", "check", "only", "exactly",
        "objective", "please", "each", "about", "after", "before", "also", "them", "they",
    ];
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3 && !STOP.contains(w))
        .map(|w| w.to_string())
        .collect()
}

fn similar_text(a: &str, b: &str) -> bool {
    let ta = token_set(a);
    let tb = token_set(b);
    if ta.is_empty() || tb.is_empty() {
        return false;
    }
    let inter = ta.intersection(&tb).count();
    if inter < 3 {
        return false;
    }
    let jaccard = inter as f64 / ta.union(&tb).count() as f64;
    let overlap = inter as f64 / ta.len().min(tb.len()) as f64;
    jaccard >= 0.4 || overlap >= 0.5
}

pub fn payload_skill_id(payload: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(payload)
        .ok()?
        .get("skill_id")?
        .as_str()
        .map(|s| s.to_string())
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let store = Store { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
CREATE TABLE IF NOT EXISTS sessions (
  id TEXT PRIMARY KEY, title TEXT, created_at TEXT
);
CREATE TABLE IF NOT EXISTS tasks (
  id TEXT PRIMARY KEY, session_id TEXT, objective TEXT, status TEXT,
  current_step INTEGER DEFAULT 0, plan_version INTEGER DEFAULT 1, max_steps INTEGER DEFAULT 30,
  result TEXT, verified INTEGER DEFAULT 0, learning_status TEXT DEFAULT 'pending',
  state_json TEXT, error TEXT, resume_after TEXT, created_at TEXT, updated_at TEXT, completed_at TEXT
);
CREATE TABLE IF NOT EXISTS task_steps (
  id TEXT PRIMARY KEY, task_id TEXT, idx INTEGER, description TEXT, status TEXT,
  created_at TEXT, updated_at TEXT
);
CREATE TABLE IF NOT EXISTS tool_calls (
  id TEXT PRIMARY KEY, task_id TEXT, step_idx INTEGER, tool TEXT, arguments TEXT,
  validation TEXT, result TEXT, success INTEGER, duration_ms INTEGER, created_at TEXT
);
CREATE TABLE IF NOT EXISTS episodic_memories (
  id TEXT PRIMARY KEY, task_id TEXT, objective TEXT, summary TEXT, outcome TEXT,
  success INTEGER, lessons TEXT, created_at TEXT
);
CREATE TABLE IF NOT EXISTS semantic_memories (
  id TEXT PRIMARY KEY, subject TEXT, fact TEXT, confidence REAL, provenance TEXT,
  source_task TEXT, created_at TEXT
);
CREATE TABLE IF NOT EXISTS skills (
  id TEXT PRIMARY KEY, name TEXT, description TEXT, status TEXT, current_version INTEGER DEFAULT 1,
  path TEXT, uses INTEGER DEFAULT 0, test_result TEXT, created_at TEXT, updated_at TEXT
);
CREATE TABLE IF NOT EXISTS skill_versions (
  id TEXT PRIMARY KEY, skill_id TEXT, version INTEGER, artifact TEXT, test_result TEXT, created_at TEXT
);
CREATE TABLE IF NOT EXISTS reflections (
  id TEXT PRIMARY KEY, task_id TEXT, success INTEGER, verified INTEGER, observations TEXT,
  failure_patterns TEXT, improvement_candidates TEXT, reusable_experience INTEGER,
  semantic_facts TEXT, raw TEXT, created_at TEXT
);
CREATE TABLE IF NOT EXISTS evolution_proposals (
  id TEXT PRIMARY KEY, reflection_id TEXT, task_id TEXT, level INTEGER, kind TEXT, title TEXT,
  rationale TEXT, evidence TEXT, payload TEXT, status TEXT, created_at TEXT, decided_at TEXT
);
CREATE TABLE IF NOT EXISTS evaluations (
  id TEXT PRIMARY KEY, proposal_id TEXT, suite TEXT, candidate TEXT, baseline_score REAL,
  candidate_score REAL, regression_rate REAL, metrics TEXT, passed INTEGER, created_at TEXT
);
CREATE TABLE IF NOT EXISTS evolution_versions (
  id TEXT PRIMARY KEY, proposal_id TEXT, level INTEGER, kind TEXT, version INTEGER,
  payload TEXT, active INTEGER, created_at TEXT
);
CREATE TABLE IF NOT EXISTS model_configs (
  id TEXT PRIMARY KEY, provider TEXT, model TEXT, model_mode TEXT, active INTEGER, created_at TEXT
);
CREATE TABLE IF NOT EXISTS audit_logs (
  id TEXT PRIMARY KEY, task_id TEXT, action TEXT, detail TEXT, allowed INTEGER, created_at TEXT
);
CREATE TABLE IF NOT EXISTS embeddings (
  id TEXT PRIMARY KEY, kind TEXT, ref_id TEXT, text TEXT, vector BLOB, dim INTEGER, created_at TEXT
);
CREATE TABLE IF NOT EXISTS schedules (
  id TEXT PRIMARY KEY, name TEXT, objective TEXT, kind TEXT, spec TEXT, enabled INTEGER DEFAULT 1,
  auto_approve INTEGER DEFAULT 0, last_run TEXT, next_run TEXT, created_at TEXT, updated_at TEXT
);
CREATE TABLE IF NOT EXISTS usage_events (
  id TEXT PRIMARY KEY, provider TEXT, model TEXT, prompt_tokens INTEGER, completion_tokens INTEGER,
  total_tokens INTEGER, created_at TEXT
);
"#,
        )?;
        // Older databases were created before resume_after existed.
        let _ = self.conn.execute("ALTER TABLE tasks ADD COLUMN resume_after TEXT", []);
        Ok(())
    }

    // ---------- sessions / tasks ----------
    pub fn ensure_session(&self, id: &str, title: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO sessions (id, title, created_at) VALUES (?1, ?2, ?3)",
            params![id, title, now()],
        )?;
        Ok(())
    }

    /// List saved sessions with task counts, newest activity first.
    pub fn list_sessions(&self, limit: i64) -> Result<Vec<SessionSummary>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, COALESCE(s.title, '') AS title, s.created_at,
                    COUNT(t.id) AS turns,
                    COALESCE(MAX(t.updated_at), s.created_at) AS updated_at,
                    COALESCE((SELECT objective FROM tasks t2 WHERE t2.session_id = s.id ORDER BY t2.rowid DESC LIMIT 1), '') AS last_objective,
                    (SELECT result FROM tasks t3 WHERE t3.session_id = s.id AND t3.result IS NOT NULL ORDER BY t3.rowid DESC LIMIT 1) AS last_result
             FROM sessions s LEFT JOIN tasks t ON t.session_id = s.id
             WHERE s.id NOT LIKE 'subagent:%' AND s.id NOT LIKE 'sched:%'
             GROUP BY s.id
             HAVING COUNT(t.id) > 0
             ORDER BY updated_at DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |r| {
            Ok(SessionSummary {
                id: r.get("id")?,
                title: r.get("title")?,
                created_at: r.get("created_at")?,
                updated_at: r.get("updated_at")?,
                turns: r.get("turns")?,
                last_objective: r.get("last_objective")?,
                last_result: r.get("last_result")?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Load completed user/assistant turns for a session in chronological order.
    pub fn load_session_messages(&self, session_id: &str) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT objective, COALESCE(result, '') FROM tasks
             WHERE session_id = ?1 AND status = 'completed'
             ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![session_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Summarize unfinished/failed tasks in a session so `--resume` keeps context of prior attempts.
    pub fn load_session_resume_notes(&self, session_id: &str) -> Result<(usize, Vec<String>)> {
        let mut stmt = self.conn.prepare(
            "SELECT id, objective, status, current_step, max_steps, COALESCE(error, '')
             FROM tasks
             WHERE session_id = ?1 AND status != 'completed'
             ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows: Vec<(String, String, String, i64, i64, String)> = stmt
            .query_map(params![session_id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect::<std::result::Result<_, _>>()?;
        let total = rows.len();
        let mut notes = Vec::new();
        for (tid, obj, status, step, max_steps, err) in rows.into_iter().rev().take(2).collect::<Vec<_>>().into_iter().rev() {
            let calls = self.list_tool_calls(&tid).unwrap_or_default();
            let mut written: Vec<String> = Vec::new();
            for c in &calls {
                if c.tool == "fs_write" && c.success {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&c.arguments) {
                        if let Some(p) = v.get("path").and_then(|x| x.as_str()) {
                            if !written.iter().any(|w| w == p) {
                                written.push(p.to_string());
                            }
                        }
                    }
                }
            }
            let mut line = format!(
                "- task {} (status: {}, step {}/{}): {}",
                tid,
                status,
                step,
                max_steps,
                crate::providers::truncate(&obj, 160)
            );
            if !written.is_empty() {
                line.push_str(&format!(" | files written: {}", written.join(", ")));
            }
            if !err.trim().is_empty() {
                line.push_str(&format!(" | error: {}", crate::providers::truncate(err.trim(), 240)));
            }
            notes.push(line);
        }
        Ok((total, notes))
    }

    pub fn create_task(&self, session_id: &str, objective: &str, max_steps: i64) -> Result<TaskRecord> {
        let id = new_id("task");
        let ts = now();
        self.conn.execute(
            "INSERT INTO tasks (id, session_id, objective, status, current_step, plan_version, max_steps, learning_status, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'pending', 0, 1, ?4, 'pending', ?5, ?6)",
            params![id, session_id, objective, max_steps, ts, ts],
        )?;
        self.get_task(&id)?.ok_or_else(|| anyhow::anyhow!("task insert failed"))
    }

    pub fn get_task(&self, id: &str) -> Result<Option<TaskRecord>> {
        let t = self
            .conn
            .query_row("SELECT * FROM tasks WHERE id = ?1", params![id], |r| {
                Ok(TaskRecord {
                    id: r.get("id")?,
                    session_id: r.get("session_id")?,
                    objective: r.get("objective")?,
                    status: r.get("status")?,
                    current_step: r.get("current_step")?,
                    plan_version: r.get("plan_version")?,
                    max_steps: r.get("max_steps")?,
                    result: r.get("result")?,
                    verified: bool_from_i64(r.get("verified")?),
                    learning_status: r.get("learning_status")?,
                    state_json: r.get("state_json")?,
                    error: r.get("error")?,
                    resume_after: r.get("resume_after")?,
                    created_at: r.get("created_at")?,
                    updated_at: r.get("updated_at")?,
                    completed_at: r.get("completed_at")?,
                })
            })
            .optional()?;
        Ok(t)
    }

    pub fn list_tasks(&self, limit: i64) -> Result<Vec<TaskRecord>> {
        let mut stmt = self.conn.prepare("SELECT id FROM tasks ORDER BY created_at DESC LIMIT ?1")?;
        let ids: Vec<String> = stmt
            .query_map(params![limit], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<_, _>>()?;
        let mut out = Vec::new();
        for id in ids {
            if let Some(t) = self.get_task(&id)? {
                out.push(t);
            }
        }
        Ok(out)
    }

    /// Most recent paused or failed task in a session that can be resumed.
    pub fn latest_resumable_task(&self, session_id: &str) -> Result<Option<TaskRecord>> {
        let id: Option<String> = {
            let mut stmt = self.conn.prepare(
                "SELECT id FROM tasks WHERE session_id = ?1 AND status IN ('paused', 'failed', 'cancelled') ORDER BY rowid DESC LIMIT 1",
            )?;
            stmt.query_row(params![session_id], |r| r.get(0)).optional()?
        };
        match id {
            Some(id) => self.get_task(&id),
            None => Ok(None),
        }
    }

    /// Most recent task in a session regardless of status.
    pub fn latest_task(&self, session_id: &str) -> Result<Option<TaskRecord>> {
        let id: Option<String> = {
            let mut stmt = self.conn.prepare(
                "SELECT id FROM tasks WHERE session_id = ?1 ORDER BY rowid DESC LIMIT 1",
            )?;
            stmt.query_row(params![session_id], |r| r.get(0)).optional()?
        };
        match id {
            Some(id) => self.get_task(&id),
            None => Ok(None),
        }
    }

    /// Most recent task overall regardless of status.
    pub fn latest_task_any(&self) -> Result<Option<TaskRecord>> {
        let id: Option<String> = {
            let mut stmt = self.conn.prepare("SELECT id FROM tasks ORDER BY rowid DESC LIMIT 1")?;
            stmt.query_row([], |r| r.get(0)).optional()?
        };
        match id {
            Some(id) => self.get_task(&id),
            None => Ok(None),
        }
    }

    pub fn set_task_resume_after(&self, id: &str, resume_after: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET resume_after=?2, updated_at=?3 WHERE id=?1",
            params![id, resume_after, now()],
        )?;
        Ok(())
    }

    pub fn update_task(&self, id: &str, status: &str, current_step: i64, result: Option<&str>, verified: bool, state_json: Option<&str>, error: Option<&str>, completed: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET status=?2, current_step=?3, result=COALESCE(?4, result), verified=?5,
             state_json=COALESCE(?6, state_json), error=?7, updated_at=?8,
             completed_at = CASE WHEN ?9 THEN ?8 ELSE completed_at END WHERE id=?1",
            params![id, status, current_step, result, verified as i64, state_json, error, now(), completed],
        )?;
        Ok(())
    }

    pub fn set_task_status(&self, id: &str, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET status=?2, updated_at=?3 WHERE id=?1",
            params![id, status, now()],
        )?;
        Ok(())
    }

    pub fn set_task_state(&self, id: &str, state_json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET state_json=?2, updated_at=?3 WHERE id=?1",
            params![id, state_json, now()],
        )?;
        Ok(())
    }

    pub fn set_task_max_steps(&self, id: &str, max_steps: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET max_steps=?2, updated_at=?3 WHERE id=?1",
            params![id, max_steps, now()],
        )?;
        Ok(())
    }

    pub fn set_learning_status(&self, id: &str, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET learning_status=?2, updated_at=?3 WHERE id=?1",
            params![id, status, now()],
        )?;
        Ok(())
    }

    // ---------- steps ----------
    pub fn replace_steps(&self, task_id: &str, steps: &[String]) -> Result<()> {
        self.conn.execute("DELETE FROM task_steps WHERE task_id=?1", params![task_id])?;
        let ts = now();
        for (i, s) in steps.iter().enumerate() {
            self.conn.execute(
                "INSERT INTO task_steps (id, task_id, idx, description, status, created_at, updated_at) VALUES (?1,?2,?3,?4,'pending',?5,?5)",
                params![new_id("step"), task_id, i as i64, s, ts],
            )?;
        }
        Ok(())
    }

    /// Replace the plan while preserving per-step statuses (pending/in_progress/completed).
    pub fn replace_steps_with_status(&self, task_id: &str, steps: &[(String, String)]) -> Result<()> {
        self.conn.execute("DELETE FROM task_steps WHERE task_id=?1", params![task_id])?;
        let ts = now();
        for (i, (desc, status)) in steps.iter().enumerate() {
            self.conn.execute(
                "INSERT INTO task_steps (id, task_id, idx, description, status, created_at, updated_at) VALUES (?1,?2,?3,?4,?5,?6,?6)",
                params![new_id("step"), task_id, i as i64, desc, status, ts],
            )?;
        }
        Ok(())
    }

    pub fn set_step_status(&self, task_id: &str, idx: i64, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE task_steps SET status=?3, updated_at=?4 WHERE task_id=?1 AND idx=?2",
            params![task_id, idx, status, now()],
        )?;
        Ok(())
    }

    pub fn list_steps(&self, task_id: &str) -> Result<Vec<StepRecord>> {
        let mut stmt = self.conn.prepare("SELECT id, task_id, idx, description, status FROM task_steps WHERE task_id=?1 ORDER BY idx")?;
        let rows = stmt
            .query_map(params![task_id], |r| {
                Ok(StepRecord {
                    id: r.get(0)?,
                    task_id: r.get(1)?,
                    idx: r.get(2)?,
                    description: r.get(3)?,
                    status: r.get(4)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // ---------- tool calls / audit ----------
    pub fn record_tool_call(&self, task_id: &str, step_idx: i64, tool: &str, args: &str, validation: &str, result: &str, success: bool, duration_ms: i64) -> Result<String> {
        let id = new_id("tc");
        self.conn.execute(
            "INSERT INTO tool_calls (id, task_id, step_idx, tool, arguments, validation, result, success, duration_ms, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![id, task_id, step_idx, tool, args, validation, result, success as i64, duration_ms, now()],
        )?;
        Ok(id)
    }

    pub fn list_tool_calls(&self, task_id: &str) -> Result<Vec<ToolCallRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, step_idx, tool, arguments, validation, result, success, duration_ms, created_at FROM tool_calls WHERE task_id=?1 ORDER BY created_at",
        )?;
        let rows = stmt
            .query_map(params![task_id], |r| {
                Ok(ToolCallRecord {
                    id: r.get(0)?,
                    task_id: r.get(1)?,
                    step_idx: r.get(2)?,
                    tool: r.get(3)?,
                    arguments: r.get(4)?,
                    validation: r.get(5)?,
                    result: r.get(6)?,
                    success: bool_from_i64(r.get(7)?),
                    duration_ms: r.get(8)?,
                    created_at: r.get(9)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn audit(&self, task_id: Option<&str>, action: &str, detail: &str, allowed: bool) -> Result<()> {
        self.conn.execute(
            "INSERT INTO audit_logs (id, task_id, action, detail, allowed, created_at) VALUES (?1,?2,?3,?4,?5,?6)",
            params![new_id("audit"), task_id, action, detail, allowed as i64, now()],
        )?;
        Ok(())
    }

    pub fn list_audit(&self, limit: i64) -> Result<Vec<(String, String, String, bool, String)>> {
        let mut stmt = self.conn.prepare("SELECT task_id, action, detail, allowed, created_at FROM audit_logs ORDER BY created_at DESC LIMIT ?1")?;
        let rows = stmt
            .query_map(params![limit], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    bool_from_i64(r.get(3)?),
                    r.get::<_, String>(4)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // ---------- model configs ----------
    pub fn log_model_config(&self, provider: &str, model: &str, mode: &str) -> Result<()> {
        self.conn.execute("UPDATE model_configs SET active=0", [])?;
        self.conn.execute(
            "INSERT INTO model_configs (id, provider, model, model_mode, active, created_at) VALUES (?1,?2,?3,?4,1,?5)",
            params![new_id("model"), provider, model, mode, now()],
        )?;
        Ok(())
    }

    // ---------- model token usage ----------
    pub fn record_usage(&self, provider: &str, model: &str, prompt_tokens: u64, completion_tokens: u64) -> Result<()> {
        let total = prompt_tokens + completion_tokens;
        self.conn.execute(
            "INSERT INTO usage_events (id, provider, model, prompt_tokens, completion_tokens, total_tokens, created_at) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                new_id("use"),
                provider,
                model,
                prompt_tokens as i64,
                completion_tokens as i64,
                total as i64,
                now()
            ],
        )?;
        Ok(())
    }

    pub fn usage_totals(&self, provider: &str, since: Option<&str>) -> Result<UsageTotals> {
        let (requests, prompt_tokens, completion_tokens, total_tokens): (i64, i64, i64, i64) = match since {
            Some(s) => self.conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(completion_tokens),0), COALESCE(SUM(total_tokens),0) FROM usage_events WHERE provider=?1 AND created_at >= ?2",
                params![provider, s],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?,
            None => self.conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(completion_tokens),0), COALESCE(SUM(total_tokens),0) FROM usage_events WHERE provider=?1",
                params![provider],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?,
        };
        Ok(UsageTotals {
            requests: requests.max(0) as u64,
            prompt_tokens: prompt_tokens.max(0) as u64,
            completion_tokens: completion_tokens.max(0) as u64,
            total_tokens: total_tokens.max(0) as u64,
        })
    }

    pub fn usage_by_model(&self, provider: &str, since: Option<&str>) -> Result<Vec<UsageByModel>> {
        fn row_to_usage(r: &Row<'_>) -> rusqlite::Result<UsageByModel> {
            Ok(UsageByModel {
                model: r.get(0)?,
                requests: r.get::<_, i64>(1)?.max(0) as u64,
                prompt_tokens: r.get::<_, i64>(2)?.max(0) as u64,
                completion_tokens: r.get::<_, i64>(3)?.max(0) as u64,
                total_tokens: r.get::<_, i64>(4)?.max(0) as u64,
            })
        }
        let rows: Vec<UsageByModel> = match since {
            Some(s) => {
                let mut stmt = self.conn.prepare(
                    "SELECT model, COUNT(*), COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(completion_tokens),0), COALESCE(SUM(total_tokens),0) FROM usage_events WHERE provider=?1 AND created_at >= ?2 GROUP BY model ORDER BY SUM(total_tokens) DESC, COUNT(*) DESC",
                )?;
                let mapped = stmt.query_map(params![provider, s], row_to_usage)?;
                mapped.collect::<std::result::Result<Vec<_>, _>>()?
            }
            None => {
                let mut stmt = self.conn.prepare(
                    "SELECT model, COUNT(*), COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(completion_tokens),0), COALESCE(SUM(total_tokens),0) FROM usage_events WHERE provider=?1 GROUP BY model ORDER BY SUM(total_tokens) DESC, COUNT(*) DESC",
                )?;
                let mapped = stmt.query_map(params![provider], row_to_usage)?;
                mapped.collect::<std::result::Result<Vec<_>, _>>()?
            }
        };
        Ok(rows)
    }

    /// Usage totals grouped by provider: (provider, requests, prompt, completion, total).
    pub fn usage_by_provider(&self, since: Option<&str>) -> Result<Vec<(String, u64, u64, u64, u64)>> {
        let map = |r: &Row<'_>| -> rusqlite::Result<(String, u64, u64, u64, u64)> {
            Ok((
                r.get(0)?,
                r.get::<_, i64>(1)?.max(0) as u64,
                r.get::<_, i64>(2)?.max(0) as u64,
                r.get::<_, i64>(3)?.max(0) as u64,
                r.get::<_, i64>(4)?.max(0) as u64,
            ))
        };
        let sql = match since {
            Some(_) => "SELECT provider, COUNT(*), COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(completion_tokens),0), COALESCE(SUM(total_tokens),0) FROM usage_events WHERE created_at >= ?1 GROUP BY provider ORDER BY SUM(total_tokens) DESC",
            None => "SELECT provider, COUNT(*), COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(completion_tokens),0), COALESCE(SUM(total_tokens),0) FROM usage_events GROUP BY provider ORDER BY SUM(total_tokens) DESC",
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = match since {
            Some(s) => stmt.query_map(params![s], map)?.collect::<std::result::Result<Vec<_>, _>>()?,
            None => stmt.query_map([], map)?.collect::<std::result::Result<Vec<_>, _>>()?,
        };
        Ok(rows)
    }

    // ---------- episodic / semantic memory ----------
    pub fn add_episodic(&self, task_id: Option<&str>, objective: &str, summary: &str, outcome: &str, success: bool, lessons: &str) -> Result<String> {
        let id = new_id("epi");
        self.conn.execute(
            "INSERT INTO episodic_memories (id, task_id, objective, summary, outcome, success, lessons, created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![id, task_id, objective, summary, outcome, success as i64, lessons, now()],
        )?;
        Ok(id)
    }

    fn row_episodic(r: &Row<'_>) -> rusqlite::Result<EpisodicMemory> {
        Ok(EpisodicMemory {
            id: r.get("id")?,
            task_id: r.get("task_id")?,
            objective: r.get("objective")?,
            summary: r.get("summary")?,
            outcome: r.get("outcome")?,
            success: bool_from_i64(r.get("success")?),
            lessons: r.get("lessons")?,
            created_at: r.get("created_at")?,
        })
    }

    pub fn list_episodic(&self, limit: i64) -> Result<Vec<EpisodicMemory>> {
        let mut stmt = self.conn.prepare("SELECT * FROM episodic_memories ORDER BY created_at DESC LIMIT ?1")?;
        let rows = stmt.query_map(params![limit], Self::row_episodic)?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn search_episodic(&self, terms: &[String], limit: i64) -> Result<Vec<EpisodicMemory>> {
        if terms.is_empty() {
            return self.list_episodic(limit);
        }
        let mut clauses = Vec::new();
        let mut args: Vec<String> = Vec::new();
        for (i, t) in terms.iter().enumerate() {
            clauses.push(format!(
                "(lower(objective) LIKE ?{0} OR lower(summary) LIKE ?{0} OR lower(lessons) LIKE ?{0} OR lower(outcome) LIKE ?{0})",
                i + 1
            ));
            args.push(format!("%{}%", t.to_lowercase()));
        }
        let sql = format!(
            "SELECT * FROM episodic_memories WHERE {} ORDER BY created_at DESC LIMIT {}",
            clauses.join(" OR "),
            limit
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), Self::row_episodic)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn add_semantic(&self, subject: &str, fact: &str, confidence: f64, provenance: &str, source_task: Option<&str>) -> Result<String> {
        // Simple dedup: skip identical facts.
        let existing: Option<String> = self
            .conn
            .query_row("SELECT id FROM semantic_memories WHERE lower(fact)=lower(?1) LIMIT 1", params![fact], |r| r.get(0))
            .optional()?;
        if let Some(id) = existing {
            return Ok(id);
        }
        let id = new_id("sem");
        self.conn.execute(
            "INSERT INTO semantic_memories (id, subject, fact, confidence, provenance, source_task, created_at) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![id, subject, fact, confidence, provenance, source_task, now()],
        )?;
        Ok(id)
    }

    fn row_semantic(r: &Row<'_>) -> rusqlite::Result<SemanticMemory> {
        Ok(SemanticMemory {
            id: r.get("id")?,
            subject: r.get("subject")?,
            fact: r.get("fact")?,
            confidence: r.get("confidence")?,
            provenance: r.get("provenance")?,
            source_task: r.get("source_task")?,
            created_at: r.get("created_at")?,
        })
    }

    pub fn list_semantic(&self, limit: i64) -> Result<Vec<SemanticMemory>> {
        let mut stmt = self.conn.prepare("SELECT * FROM semantic_memories ORDER BY created_at DESC LIMIT ?1")?;
        let rows = stmt.query_map(params![limit], Self::row_semantic)?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn search_semantic(&self, terms: &[String], limit: i64) -> Result<Vec<SemanticMemory>> {
        if terms.is_empty() {
            return self.list_semantic(limit);
        }
        let mut stmt = self.conn.prepare("SELECT * FROM semantic_memories ORDER BY confidence DESC, created_at DESC LIMIT 500")?;
        let all = stmt.query_map([], Self::row_semantic)?.collect::<std::result::Result<Vec<_>, _>>()?;
        let lower: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();
        let needed = required_hits(lower.len());
        let mut out = Vec::new();
        for f in all {
            let hay = format!("{} {}", f.subject, f.fact).to_lowercase();
            let hits = lower.iter().filter(|t| hay.contains(t.as_str())).count();
            if hits >= needed {
                out.push(f);
                if out.len() as i64 >= limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Keep memory bounded: drop old low-confidence semantic facts and retire low-use skills
    /// beyond the given caps. User-added facts are never removed by the cap.
    pub fn prune_memory(&self, max_semantic: i64, max_skills: i64) -> Result<()> {
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(90)).to_rfc3339();
        self.conn.execute(
            "DELETE FROM semantic_memories WHERE lower(COALESCE(provenance,'')) NOT LIKE 'user%' AND confidence < 0.7 AND created_at < ?1",
            params![cutoff],
        )?;
        self.conn.execute(
            "DELETE FROM semantic_memories WHERE lower(COALESCE(provenance,'')) NOT LIKE 'user%' AND id NOT IN (SELECT id FROM semantic_memories ORDER BY created_at DESC LIMIT ?1)",
            params![max_semantic],
        )?;
        self.conn.execute(
            "UPDATE skills SET status='retired', updated_at=?1 WHERE status='active' AND uses=0 AND id IN (SELECT id FROM skills WHERE status='active' AND uses=0 ORDER BY updated_at DESC LIMIT -1 OFFSET ?2)",
            params![now(), max_skills],
        )?;
        Ok(())
    }

    // ---------- skills ----------
    fn row_skill(r: &Row<'_>) -> rusqlite::Result<SkillRecord> {
        Ok(SkillRecord {
            id: r.get("id")?,
            name: r.get("name")?,
            description: r.get("description")?,
            status: r.get("status")?,
            current_version: r.get("current_version")?,
            path: r.get("path")?,
            uses: r.get("uses")?,
            test_result: r.get("test_result")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }

    pub fn add_skill(&self, id: &str, name: &str, description: &str, status: &str, path: &str, version: i64, artifact: &str) -> Result<()> {
        let ts = now();
        self.conn.execute(
            "INSERT INTO skills (id, name, description, status, current_version, path, uses, created_at, updated_at) VALUES (?1,?2,?3,?4,?5,?6,0,?7,?7)",
            params![id, name, description, status, version, path, ts],
        )?;
        self.conn.execute(
            "INSERT INTO skill_versions (id, skill_id, version, artifact, test_result, created_at) VALUES (?1,?2,?3,?4,NULL,?5)",
            params![new_id("sv"), id, version, artifact, ts],
        )?;
        Ok(())
    }

    pub fn get_skill(&self, id: &str) -> Result<Option<SkillRecord>> {
        let s = self
            .conn
            .query_row("SELECT * FROM skills WHERE id=?1", params![id], Self::row_skill)
            .optional()?;
        Ok(s)
    }

    pub fn list_skills(&self) -> Result<Vec<SkillRecord>> {
        let mut stmt = self.conn.prepare("SELECT * FROM skills ORDER BY updated_at DESC")?;
        let rows = stmt.query_map([], Self::row_skill)?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn search_skills(&self, terms: &[String], limit: i64) -> Result<Vec<SkillRecord>> {
        let mut stmt = self.conn.prepare("SELECT * FROM skills WHERE status='active' ORDER BY uses DESC, updated_at DESC LIMIT 200")?;
        let all = stmt.query_map([], Self::row_skill)?.collect::<std::result::Result<Vec<_>, _>>()?;
        let lower: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();
        let needed = required_hits(lower.len());
        let mut out: Vec<SkillRecord> = Vec::new();
        for s in all {
            let hay = format!("{} {}", s.name, s.description).to_lowercase();
            let hits = lower.iter().filter(|t| hay.contains(t.as_str())).count();
            if !lower.is_empty() && hits < needed {
                continue;
            }
            // Do not return a near-duplicate of a skill already chosen.
            if out.iter().any(|o| similar_text(&s.description, &o.description)) {
                continue;
            }
            out.push(s);
            if out.len() as i64 >= limit {
                break;
            }
        }
        Ok(out)
    }

    /// Find an existing active/candidate skill whose description is very close to the new one.
    pub fn find_similar_skill(&self, description: &str) -> Result<Option<SkillRecord>> {
        let mut stmt = self.conn.prepare("SELECT * FROM skills WHERE status IN ('active','candidate') ORDER BY updated_at DESC LIMIT 200")?;
        let all = stmt.query_map([], Self::row_skill)?.collect::<std::result::Result<Vec<_>, _>>()?;
        let target = token_set(description);
        if target.is_empty() {
            return Ok(None);
        }
        let mut best: Option<(f64, SkillRecord)> = None;
        for s in all {
            let other = token_set(&s.description);
            if other.is_empty() {
                continue;
            }
            let inter = target.intersection(&other).count();
            if inter < 2 {
                continue;
            }
            let jaccard = inter as f64 / target.union(&other).count() as f64;
            let overlap = inter as f64 / target.len().min(other.len()) as f64;
            if jaccard >= 0.4 || (inter >= 3 && overlap >= 0.5) {
                let score = jaccard.max(overlap);
                if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
                    best = Some((score, s));
                }
            }
        }
        Ok(best.map(|b| b.1))
    }

    /// Update the recorded version/status of a skill (used by rollback).
    pub fn set_skill_version(&self, skill_id: &str, version: i64, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE skills SET current_version=?2, status=?3, updated_at=?4 WHERE id=?1",
            params![skill_id, version, status, now()],
        )?;
        Ok(())
    }

    /// True when the proposal has at least one passed evaluation on record.
    pub fn has_passed_evaluation(&self, proposal_id: &str) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM evaluations WHERE proposal_id=?1 AND passed=1",
            params![proposal_id],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// Mark tasks left in 'running' by a dead process as paused so they can be resumed.
    pub fn mark_stale_tasks(&self, stale_minutes: i64) -> Result<usize> {
        let cutoff = (chrono::Utc::now() - chrono::Duration::minutes(stale_minutes.max(1))).to_rfc3339();
        let n = self.conn.execute(
            "UPDATE tasks SET status='paused', error='process stopped while running; resume with evo tasks resume <id>', updated_at=?1 WHERE status='running' AND updated_at < ?2",
            params![now(), cutoff],
        )?;
        Ok(n)
    }

    pub fn set_skill_status(&self, id: &str, status: &str, test_result: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE skills SET status=?2, test_result=COALESCE(?3, test_result), updated_at=?4 WHERE id=?1",
            params![id, status, test_result, now()],
        )?;
        Ok(())
    }

    pub fn add_skill_version(&self, skill_id: &str, version: i64, artifact: &str, test_result: Option<&str>) -> Result<()> {
        let ts = now();
        self.conn.execute(
            "INSERT INTO skill_versions (id, skill_id, version, artifact, test_result, created_at) VALUES (?1,?2,?3,?4,?5,?6)",
            params![new_id("sv"), skill_id, version, artifact, test_result, ts],
        )?;
        self.conn.execute(
            "UPDATE skills SET current_version=?2, updated_at=?3 WHERE id=?1",
            params![skill_id, version, ts],
        )?;
        Ok(())
    }

    pub fn increment_skill_use(&self, id: &str) -> Result<()> {
        self.conn.execute("UPDATE skills SET uses=uses+1, updated_at=?2 WHERE id=?1", params![id, now()])?;
        Ok(())
    }

    // ---------- reflections / proposals / evaluations / versions ----------
    pub fn insert_reflection(&self, r: &ReflectionRecord) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO reflections (id, task_id, success, verified, observations, failure_patterns, improvement_candidates, reusable_experience, semantic_facts, raw, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                r.id,
                r.task_id,
                r.success as i64,
                r.verified as i64,
                serde_json::to_string(&r.observations)?,
                serde_json::to_string(&r.failure_patterns)?,
                serde_json::to_string(&r.improvement_candidates)?,
                r.reusable_experience as i64,
                serde_json::to_string(&r.semantic_facts)?,
                r.raw,
                r.created_at
            ],
        )?;
        Ok(())
    }

    pub fn get_reflection_by_task(&self, task_id: &str) -> Result<Option<ReflectionRecord>> {
        let r = self
            .conn
            .query_row("SELECT * FROM reflections WHERE task_id=?1 ORDER BY created_at DESC LIMIT 1", params![task_id], |r| {
                let obs: String = r.get("observations")?;
                let fp: String = r.get("failure_patterns")?;
                let ic: String = r.get("improvement_candidates")?;
                let sf: String = r.get("semantic_facts")?;
                Ok(ReflectionRecord {
                    id: r.get("id")?,
                    task_id: r.get("task_id")?,
                    success: bool_from_i64(r.get("success")?),
                    verified: bool_from_i64(r.get("verified")?),
                    observations: serde_json::from_str(&obs).unwrap_or_default(),
                    failure_patterns: serde_json::from_str(&fp).unwrap_or_default(),
                    improvement_candidates: serde_json::from_str(&ic).unwrap_or_default(),
                    reusable_experience: bool_from_i64(r.get("reusable_experience")?),
                    semantic_facts: serde_json::from_str(&sf).unwrap_or_default(),
                    raw: r.get("raw")?,
                    created_at: r.get("created_at")?,
                })
            })
            .optional()?;
        Ok(r)
    }

    pub fn list_reflections(&self, limit: i64) -> Result<Vec<ReflectionRecord>> {
        let mut stmt = self.conn.prepare("SELECT task_id FROM reflections ORDER BY created_at DESC LIMIT ?1")?;
        let ids: Vec<String> = stmt.query_map(params![limit], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
        let mut out = Vec::new();
        for id in ids {
            if let Some(r) = self.get_reflection_by_task(&id)? {
                out.push(r);
            }
        }
        Ok(out)
    }

    pub fn insert_proposal(&self, p: &ProposalRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO evolution_proposals (id, reflection_id, task_id, level, kind, title, rationale, evidence, payload, status, created_at, decided_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![p.id, p.reflection_id, p.task_id, p.level, p.kind, p.title, p.rationale, p.evidence, p.payload, p.status, p.created_at, p.decided_at],
        )?;
        Ok(())
    }

    fn row_proposal(r: &Row<'_>) -> rusqlite::Result<ProposalRecord> {
        Ok(ProposalRecord {
            id: r.get("id")?,
            reflection_id: r.get("reflection_id")?,
            task_id: r.get("task_id")?,
            level: r.get("level")?,
            kind: r.get("kind")?,
            title: r.get("title")?,
            rationale: r.get("rationale")?,
            evidence: r.get("evidence")?,
            payload: r.get("payload")?,
            status: r.get("status")?,
            created_at: r.get("created_at")?,
            decided_at: r.get("decided_at")?,
        })
    }

    pub fn get_proposal(&self, id: &str) -> Result<Option<ProposalRecord>> {
        Ok(self.conn.query_row("SELECT * FROM evolution_proposals WHERE id=?1", params![id], Self::row_proposal).optional()?)
    }

    pub fn list_proposals(&self, limit: i64) -> Result<Vec<ProposalRecord>> {
        let mut stmt = self.conn.prepare("SELECT * FROM evolution_proposals ORDER BY created_at DESC LIMIT ?1")?;
        let rows = stmt.query_map(params![limit], Self::row_proposal)?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn set_proposal_status(&self, id: &str, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE evolution_proposals SET status=?2, decided_at=?3 WHERE id=?1",
            params![id, status, now()],
        )?;
        Ok(())
    }

    pub fn insert_evaluation(&self, e: &EvaluationRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO evaluations (id, proposal_id, suite, candidate, baseline_score, candidate_score, regression_rate, metrics, passed, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![e.id, e.proposal_id, e.suite, e.candidate, e.baseline_score, e.candidate_score, e.regression_rate, e.metrics, e.passed as i64, e.created_at],
        )?;
        Ok(())
    }

    pub fn list_evaluations(&self, limit: i64) -> Result<Vec<EvaluationRecord>> {
        let mut stmt = self.conn.prepare("SELECT * FROM evaluations ORDER BY created_at DESC LIMIT ?1")?;
        let rows = stmt
            .query_map(params![limit], |r| {
                Ok(EvaluationRecord {
                    id: r.get("id")?,
                    proposal_id: r.get("proposal_id")?,
                    suite: r.get("suite")?,
                    candidate: r.get("candidate")?,
                    baseline_score: r.get("baseline_score")?,
                    candidate_score: r.get("candidate_score")?,
                    regression_rate: r.get("regression_rate")?,
                    metrics: r.get("metrics")?,
                    passed: bool_from_i64(r.get("passed")?),
                    created_at: r.get("created_at")?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Store a promoted version. For strategies (kind="strategy") the new version becomes active
    /// and previous strategy versions are deactivated so rollback stays possible.
    pub fn add_version(&self, proposal_id: Option<&str>, level: i64, kind: &str, payload: &str) -> Result<i64> {
        let max: Option<i64> = self
            .conn
            .query_row("SELECT MAX(version) FROM evolution_versions WHERE kind=?1", params![kind], |r| r.get(0))?;
        let version = max.unwrap_or(0) + 1;
        if kind == "strategy" {
            self.conn.execute("UPDATE evolution_versions SET active=0 WHERE kind='strategy'", [])?;
        } else if kind == "skill" {
            // Deactivate the previous active version of the same skill.
            if let Some(sid) = payload_skill_id(payload) {
                let rows: Vec<(String, String)> = {
                    let mut stmt = self.conn.prepare("SELECT id, payload FROM evolution_versions WHERE kind='skill' AND active=1")?;
                    let mapped = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                    mapped.collect::<std::result::Result<Vec<_>, _>>()?
                };
                for (vid, vp) in rows {
                    if payload_skill_id(&vp).as_deref() == Some(sid.as_str()) {
                        self.set_version_active(&vid, false)?;
                    }
                }
            }
        }
        self.conn.execute(
            "INSERT INTO evolution_versions (id, proposal_id, level, kind, version, payload, active, created_at) VALUES (?1,?2,?3,?4,?5,?6,1,?7)",
            params![new_id("ver"), proposal_id, level, kind, version, payload, now()],
        )?;
        Ok(version)
    }

    pub fn list_versions(&self, kind: Option<&str>) -> Result<Vec<VersionRecord>> {
        let map = |r: &Row<'_>| -> rusqlite::Result<VersionRecord> {
            Ok(VersionRecord {
                id: r.get("id")?,
                proposal_id: r.get("proposal_id")?,
                level: r.get("level")?,
                kind: r.get("kind")?,
                version: r.get("version")?,
                payload: r.get("payload")?,
                active: bool_from_i64(r.get("active")?),
                created_at: r.get("created_at")?,
            })
        };
        let mut rows: Vec<VersionRecord> = if let Some(kind) = kind {
            let mut stmt = self.conn.prepare("SELECT * FROM evolution_versions WHERE kind=?1 ORDER BY version DESC")?;
            let v: Vec<VersionRecord> = stmt.query_map(params![kind], map)?.collect::<std::result::Result<Vec<_>, _>>()?;
            v
        } else {
            let mut stmt = self.conn.prepare("SELECT * FROM evolution_versions ORDER BY created_at DESC")?;
            let v: Vec<VersionRecord> = stmt.query_map([], map)?.collect::<std::result::Result<Vec<_>, _>>()?;
            v
        };
        rows.sort_by_key(|v| std::cmp::Reverse(v.version));
        Ok(rows)
    }

    pub fn set_version_active(&self, id: &str, active: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE evolution_versions SET active=?2 WHERE id=?1",
            params![id, active as i64],
        )?;
        Ok(())
    }

    /// Roll back one kind of version. Strategies restore the previous strategy version.
    /// Skills restore the previous version of each affected skill and sync the skills table.
    pub fn rollback_kind(&self, kind: &str) -> Result<String> {
        let versions = self.list_versions(Some(kind))?;
        let active: Vec<_> = versions.iter().filter(|v| v.active).collect();
        if active.is_empty() {
            return Err(anyhow::anyhow!("no active version of kind '{}' to roll back", kind));
        }
        if kind == "skill" {
            let mut restored: Vec<String> = Vec::new();
            let mut removed: Vec<String> = Vec::new();
            let mut handled: Vec<String> = Vec::new();
            for v in &active {
                let sid = payload_skill_id(&v.payload).unwrap_or_else(|| v.id.clone());
                if handled.contains(&sid) {
                    continue;
                }
                handled.push(sid.clone());
                let cur_version = v.version;
                self.set_version_active(&v.id, false)?;
                let prev = versions
                    .iter()
                    .filter(|x| {
                        !x.active
                            && x.version < cur_version
                            && payload_skill_id(&x.payload).as_deref() == Some(sid.as_str())
                    })
                    .max_by_key(|x| x.version);
                match prev {
                    Some(p) => {
                        self.set_version_active(&p.id, true)?;
                        self.set_skill_version(&sid, p.version, "active")?;
                        restored.push(format!("{} -> v{}", sid, p.version));
                    }
                    None => {
                        let _ = self.set_skill_version(&sid, cur_version, "retired");
                        removed.push(sid.clone());
                    }
                }
            }
            let mut msg = String::new();
            if !restored.is_empty() {
                msg.push_str(&format!("rolled back skills: {}", restored.join(", ")));
            }
            if !removed.is_empty() {
                if !msg.is_empty() {
                    msg.push_str("; ");
                }
                msg.push_str(&format!("retired with no earlier version: {}", removed.join(", ")));
            }
            return Ok(msg);
        }
        let cur_version = active[0].version;
        for v in &active {
            self.set_version_active(&v.id, false)?;
        }
        let prev = versions.iter().filter(|v| !v.active && v.version < cur_version).max_by_key(|v| v.version);
        match prev {
            Some(p) => {
                self.set_version_active(&p.id, true)?;
                Ok(format!("rolled back '{}' from version {} to version {}", kind, cur_version, p.version))
            }
            None => Ok(format!("deactivated '{}' version {}; no earlier version to activate", kind, cur_version)),
        }
    }

    pub fn active_strategies(&self) -> Result<Vec<VersionRecord>> {
        let mut stmt = self.conn.prepare("SELECT * FROM evolution_versions WHERE kind='strategy' AND active=1 ORDER BY version")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(VersionRecord {
                    id: r.get("id")?,
                    proposal_id: r.get("proposal_id")?,
                    level: r.get("level")?,
                    kind: r.get("kind")?,
                    version: r.get("version")?,
                    payload: r.get("payload")?,
                    active: bool_from_i64(r.get("active")?),
                    created_at: r.get("created_at")?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // ---------- embeddings (vector memory) ----------
    pub fn upsert_embedding(&self, kind: &str, ref_id: &str, text: &str, vector: &[f32]) -> Result<()> {
        let mut bytes = Vec::with_capacity(vector.len() * 4);
        for v in vector {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        self.conn.execute("DELETE FROM embeddings WHERE kind=?1 AND ref_id=?2", params![kind, ref_id])?;
        self.conn.execute(
            "INSERT INTO embeddings (id, kind, ref_id, text, vector, dim, created_at) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![new_id("emb"), kind, ref_id, text, bytes, vector.len() as i64, now()],
        )?;
        Ok(())
    }

    pub fn list_embeddings(&self, kinds: &[&str]) -> Result<Vec<(String, String, String, Vec<f32>)>> {
        let mut stmt = self.conn.prepare("SELECT kind, ref_id, text, vector FROM embeddings")?;
        let rows = stmt
            .query_map([], |r| {
                let kind: String = r.get(0)?;
                let ref_id: String = r.get(1)?;
                let text: String = r.get(2)?;
                let bytes: Vec<u8> = r.get(3)?;
                Ok((kind, ref_id, text, bytes))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut out = Vec::new();
        for (kind, ref_id, text, bytes) in rows {
            if !kinds.is_empty() && !kinds.contains(&kind.as_str()) {
                continue;
            }
            let vector: Vec<f32> = bytes
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            out.push((kind, ref_id, text, vector));
        }
        Ok(out)
    }

    pub fn embedding_refs(&self, kind: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT ref_id FROM embeddings WHERE kind=?1")?;
        let rows = stmt.query_map(params![kind], |r| r.get(0))?.collect::<std::result::Result<Vec<String>, _>>()?;
        Ok(rows)
    }

    pub fn get_episodic(&self, id: &str) -> Result<Option<EpisodicMemory>> {
        Ok(self.conn.query_row("SELECT * FROM episodic_memories WHERE id=?1", params![id], Self::row_episodic).optional()?)
    }

    pub fn get_semantic(&self, id: &str) -> Result<Option<SemanticMemory>> {
        Ok(self.conn.query_row("SELECT * FROM semantic_memories WHERE id=?1", params![id], Self::row_semantic).optional()?)
    }

    // ---------- schedules ----------
    fn row_schedule(r: &Row<'_>) -> rusqlite::Result<ScheduleRecord> {
        Ok(ScheduleRecord {
            id: r.get("id")?,
            name: r.get("name")?,
            objective: r.get("objective")?,
            kind: r.get("kind")?,
            spec: r.get("spec")?,
            enabled: bool_from_i64(r.get("enabled")?),
            auto_approve: bool_from_i64(r.get("auto_approve")?),
            last_run: r.get("last_run")?,
            next_run: r.get("next_run")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }

    pub fn add_schedule(&self, name: &str, objective: &str, kind: &str, spec: &str, auto_approve: bool, next_run: Option<&str>) -> Result<ScheduleRecord> {
        let id = new_id("sched");
        let ts = now();
        self.conn.execute(
            "INSERT INTO schedules (id, name, objective, kind, spec, enabled, auto_approve, last_run, next_run, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,1,?6,NULL,?7,?8,?8)",
            params![id, name, objective, kind, spec, auto_approve as i64, next_run, ts],
        )?;
        self.get_schedule(&id)?.ok_or_else(|| anyhow::anyhow!("schedule insert failed"))
    }

    pub fn get_schedule(&self, id: &str) -> Result<Option<ScheduleRecord>> {
        Ok(self.conn.query_row("SELECT * FROM schedules WHERE id=?1", params![id], Self::row_schedule).optional()?)
    }

    pub fn list_schedules(&self) -> Result<Vec<ScheduleRecord>> {
        let mut stmt = self.conn.prepare("SELECT * FROM schedules ORDER BY created_at DESC")?;
        let rows = stmt.query_map([], Self::row_schedule)?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn set_schedule_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE schedules SET enabled=?2, updated_at=?3 WHERE id=?1",
            params![id, enabled as i64, now()],
        )?;
        Ok(())
    }

    pub fn delete_schedule(&self, id: &str) -> Result<bool> {
        let n = self.conn.execute("DELETE FROM schedules WHERE id=?1", params![id])?;
        Ok(n > 0)
    }

    pub fn record_schedule_run(&self, id: &str, last_run: &str, next_run: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE schedules SET last_run=?2, next_run=?3, updated_at=?2 WHERE id=?1",
            params![id, last_run, next_run],
        )?;
        Ok(())
    }
}
