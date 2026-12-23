use crate::db::Store;
use anyhow::{Context, Result};
use rusqlite::types::ValueRef;
use serde_json::{json, Value};

pub struct SyncReport {
    pub tables: usize,
    pub rows: usize,
}

const MIRRORED_TABLES: [&str; 16] = [
    "sessions",
    "tasks",
    "task_steps",
    "tool_calls",
    "episodic_memories",
    "semantic_memories",
    "skills",
    "skill_versions",
    "reflections",
    "evolution_proposals",
    "evaluations",
    "evolution_versions",
    "model_configs",
    "audit_logs",
    "schedules",
    "embeddings",
];

/// Mirror every SQLite record into PostgreSQL as JSONB rows in `evo_records`.
/// Upserts on (table_name, id), so repeated syncs are safe.
pub fn sync_from_store(store: &Store, url: &str) -> Result<SyncReport> {
    let mut client = postgres::Client::connect(url, postgres::NoTls).context("connect to PostgreSQL")?;
    client.batch_execute(
        "CREATE TABLE IF NOT EXISTS evo_records (
            table_name TEXT NOT NULL,
            id TEXT NOT NULL,
            data JSONB NOT NULL,
            synced_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            PRIMARY KEY (table_name, id)
        )",
    )?;
    let mut rows_total = 0usize;
    for table in MIRRORED_TABLES {
        let sql = format!("SELECT * FROM {}", table);
        let mut stmt = store.conn.prepare(&sql)?;
        let cols: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let mut obj = serde_json::Map::new();
            let mut id = String::new();
            for (i, name) in cols.iter().enumerate() {
                let v = match row.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(n) => json!(n),
                    ValueRef::Real(f) => json!(f),
                    ValueRef::Text(b) => json!(String::from_utf8_lossy(b)),
                    ValueRef::Blob(b) => json!(format!("<blob {} bytes>", b.len())),
                };
                if name == "id" {
                    id = v.as_str().unwrap_or_default().to_string();
                }
                obj.insert(name.clone(), v);
            }
            if id.is_empty() {
                continue;
            }
            let data = Value::Object(obj).to_string();
            client.execute(
                "INSERT INTO evo_records (table_name, id, data, synced_at) VALUES ($1, $2, $3::text::jsonb, now())
                 ON CONFLICT (table_name, id) DO UPDATE SET data = EXCLUDED.data, synced_at = now()",
                &[&table as &(dyn postgres::types::ToSql + Sync), &id, &data],
            )?;
            rows_total += 1;
        }
    }
    Ok(SyncReport { tables: MIRRORED_TABLES.len(), rows: rows_total })
}
