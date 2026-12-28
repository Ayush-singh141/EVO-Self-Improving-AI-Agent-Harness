use crate::config::{self, Config};
use crate::db::Store;
use crate::eval;
use crate::learning;
use crate::memory;
use crate::runtime::{build_agent, AgentOptions};
use anyhow::Result;
use axum::{
    extract::{
        ws::{Message as WsMessage, WebSocket, WebSocketUpgrade},
        Path as AxPath, Query, Request, State,
    },
    http::StatusCode,
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router as AxRouter,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

#[derive(Clone)]
struct AppState {
    dir: PathBuf,
    cfg: Config,
    store: Arc<Mutex<Store>>,
    events: broadcast::Sender<Value>,
    gate: Arc<tokio::sync::Mutex<()>>,
}

fn fail(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({"error": msg.into()}))).into_response()
}

fn db_err(e: anyhow::Error) -> Response {
    fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

async fn auth(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let token = st.cfg.web_token.trim();
    if token.is_empty() {
        return next.run(req).await;
    }
    let header_ok = req
        .headers()
        .get("x-evo-token")
        .and_then(|v| v.to_str().ok())
        .map(|v| v == token)
        .unwrap_or(false);
    let query_ok = req
        .uri()
        .query()
        .map(|q| q.split('&').any(|kv| kv.strip_prefix("token=") == Some(token)))
        .unwrap_or(false);
    if header_ok || query_ok {
        next.run(req).await
    } else {
        fail(StatusCode::UNAUTHORIZED, "missing or wrong web token (use x-evo-token header or ?token=)")
    }
}

/// Start the dashboard, REST API, WebSocket event feed and the scheduler.
pub async fn serve(dir: PathBuf, port: u16, host: String) -> Result<()> {
    let cfg = Config::load(&dir)?;
    std::fs::create_dir_all(config::workspace_dir(&dir))?;
    std::fs::create_dir_all(config::skills_dir(&dir))?;
    let store = Arc::new(Mutex::new(Store::open(&config::db_path(&dir))?));
    if let Ok(s) = store.lock() {
        let _ = s.mark_stale_tasks(10);
    }
    let (events, _) = broadcast::channel::<Value>(1024);
    let state = AppState {
        dir: dir.clone(),
        cfg: cfg.clone(),
        store: store.clone(),
        events: events.clone(),
        gate: Arc::new(tokio::sync::Mutex::new(())),
    };
    let app = AxRouter::new()
        .route("/", get(index))
        .route("/api/status", get(api_status))
        .route("/api/config", get(api_config))
        .route("/api/tasks", get(api_tasks).post(api_task_create))
        .route("/api/tasks/:id", get(api_task_show))
        .route("/api/tasks/:id/pause", post(api_task_pause))
        .route("/api/tasks/:id/cancel", post(api_task_cancel))
        .route("/api/tasks/:id/resume", post(api_task_resume))
        .route("/api/memory", get(api_memory).post(api_memory_add))
        .route("/api/skills", get(api_skills))
        .route("/api/skills/:id/test", post(api_skill_test))
        .route("/api/evolution", get(api_evolution))
        .route("/api/evolution/:id/approve", post(api_evolution_approve))
        .route("/api/evolution/:id/reject", post(api_evolution_reject))
        .route("/api/evaluations", get(api_evaluations))
        .route("/api/eval/run", post(api_eval_start))
        .route("/api/audit", get(api_audit))
        .route("/api/schedules", get(api_schedules).post(api_schedule_add))
        .route("/api/schedules/:id/toggle", post(api_schedule_toggle))
        .route("/api/schedules/:id/delete", post(api_schedule_delete))
        .route("/ws", get(ws_handler))
        .layer(middleware::from_fn_with_state(state.clone(), auth))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(format!("{}:{}", host, port)).await?;
    let shown_host = if host == "0.0.0.0" || host == "::" { "127.0.0.1".to_string() } else { host.clone() };
    println!("EVO web dashboard: http://{}:{}/", shown_host, port);
    if !cfg.web_token.trim().is_empty() {
        println!("web token is set: open the URL with ?token=<web_token> or send the x-evo-token header");
    }
    println!("API: /api/status, /api/tasks, /api/memory, /api/skills, /api/evolution, /api/evaluations, /api/audit, /api/schedules");
    println!("WebSocket events: ws://{}:{}/ws", shown_host, port);
    println!("scheduler: running (checks due schedules every 15s)");
    println!("press Ctrl+C to stop");

    {
        let sdir = dir.clone();
        let scfg = cfg.clone();
        let sstore = store.clone();
        let sev = events.clone();
        tokio::spawn(async move {
            crate::sched::run_loop(sdir, scfg, sstore, Some(sev)).await;
        });
    }

    axum::serve(listener, app).await?;
    Ok(())
}

async fn index() -> Html<&'static str> {
    Html(include_str!("dashboard.html"))
}

async fn api_status(State(st): State<AppState>) -> Response {
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    let count = |sql: &str| -> i64 { store.conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
    let cfg = Config::load(&st.dir).unwrap_or_else(|_| st.cfg.clone());
    Json(json!({
        "provider": cfg.provider,
        "model": cfg.model(&cfg.provider),
        "openrouter_mode": cfg.openrouter.model_mode,
        "sandbox": cfg.sandbox,
        "vector_store": cfg.vector_store,
        "embedding_provider": if cfg.embedding_provider.trim().is_empty() { "local" } else { &cfg.embedding_provider },
        "postgres_mirror": !cfg.postgres_url.trim().is_empty(),
        "mcp_servers": cfg.mcp_servers.iter().filter(|m| m.enabled).count(),
        "tasks": count("SELECT COUNT(*) FROM tasks"),
        "tasks_running": count("SELECT COUNT(*) FROM tasks WHERE status='running'"),
        "episodic": count("SELECT COUNT(*) FROM episodic_memories"),
        "semantic": count("SELECT COUNT(*) FROM semantic_memories"),
        "embeddings": count("SELECT COUNT(*) FROM embeddings"),
        "skills": count("SELECT COUNT(*) FROM skills"),
        "skills_active": count("SELECT COUNT(*) FROM skills WHERE status='active'"),
        "proposals_pending": count("SELECT COUNT(*) FROM evolution_proposals WHERE status LIKE 'pending%'"),
        "schedules": count("SELECT COUNT(*) FROM schedules"),
        "data_dir": st.dir.display().to_string(),
    }))
    .into_response()
}

async fn api_config(State(st): State<AppState>) -> Response {
    let cfg = Config::load(&st.dir).unwrap_or(st.cfg.clone());
    Json(json!({
        "provider": cfg.provider,
        "temperature": cfg.temperature,
        "max_steps": cfg.max_steps,
        "require_approval": cfg.require_approval,
        "allow_shell": cfg.allow_shell,
        "allow_python": cfg.allow_python,
        "allow_write": cfg.allow_write,
        "allow_http": cfg.allow_http,
        "allow_browser": cfg.allow_browser,
        "allow_desktop": cfg.allow_desktop,
        "auto_compact": cfg.auto_compact,
        "allow_subagents": cfg.allow_subagents,
        "learning_enabled": cfg.learning_enabled,
        "sandbox": cfg.sandbox,
        "sandbox_image": cfg.sandbox_image,
        "vector_store": cfg.vector_store,
        "embedding_provider": cfg.embedding_provider,
        "embedding_model": cfg.embedding_model,
        "qdrant_url": cfg.qdrant_url,
        "postgres_mirror": !cfg.postgres_url.trim().is_empty(),
        "mcp_servers": cfg.mcp_servers.iter().map(|m| m.name.clone()).collect::<Vec<_>>(),
        "openrouter_mode": cfg.openrouter.model_mode,
    }))
    .into_response()
}

async fn api_tasks(State(st): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let limit: i64 = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(30).clamp(1, 200);
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    match store.list_tasks(limit) {
        Ok(tasks) => Json(json!({"tasks": tasks})).into_response(),
        Err(e) => db_err(e),
    }
}

async fn api_task_show(State(st): State<AppState>, AxPath(id): AxPath<String>) -> Response {
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    let task = match store.get_task(&id) {
        Ok(Some(t)) => t,
        Ok(None) => return fail(StatusCode::NOT_FOUND, format!("task '{}' not found", id)),
        Err(e) => return db_err(e),
    };
    let steps = store.list_steps(&id).unwrap_or_default();
    let calls = store.list_tool_calls(&id).unwrap_or_default();
    let reflection = store.get_reflection_by_task(&id).ok().flatten();
    let proposals: Vec<_> = store
        .list_proposals(500)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.task_id.as_deref() == Some(id.as_str()))
        .collect();
    Json(json!({"task": task, "steps": steps, "tool_calls": calls, "reflection": reflection, "proposals": proposals}))
        .into_response()
}

async fn api_task_create(State(st): State<AppState>, Json(body): Json<Value>) -> Response {
    let objective = body["objective"].as_str().unwrap_or("").trim().to_string();
    if objective.is_empty() {
        return fail(StatusCode::BAD_REQUEST, "objective is required");
    }
    let cfg = Config::load(&st.dir).unwrap_or_else(|_| st.cfg.clone());
    let max_steps = body["max_steps"]
        .as_u64()
        .map(|v| v as i64)
        .unwrap_or(cfg.max_steps as i64)
        .clamp(1, 200);
    let auto_approve = body["auto_approve"].as_bool().unwrap_or(false);
    let learning = body["learning"].as_bool().unwrap_or(cfg.learning_enabled);
    let task = {
        let store = match st.store.lock() {
            Ok(s) => s,
            Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
        };
        match store.ensure_session("web", "EVO web").and_then(|_| store.create_task("web", &objective, max_steps)) {
            Ok(t) => t,
            Err(e) => return db_err(e),
        }
    };
    let id = task.id.clone();
    let st2 = st.clone();
    let id2 = id.clone();
    tokio::spawn(async move {
        run_task_bg(st2, id2, auto_approve, learning, false).await;
    });
    (StatusCode::ACCEPTED, Json(json!({"task_id": id, "status": "queued"}))).into_response()
}

async fn api_task_pause(State(st): State<AppState>, AxPath(id): AxPath<String>) -> Response {
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    match store.get_task(&id) {
        Ok(Some(_)) => {}
        Ok(None) => return fail(StatusCode::NOT_FOUND, format!("task '{}' not found", id)),
        Err(e) => return db_err(e),
    }
    match store.set_task_status(&id, "paused") {
        Ok(_) => {
            let _ = st.events.send(json!({"event": "task.pause_requested", "task_id": id}));
            Json(json!({"task_id": id, "status": "paused"})).into_response()
        }
        Err(e) => db_err(e),
    }
}

async fn api_task_cancel(State(st): State<AppState>, AxPath(id): AxPath<String>) -> Response {
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    match store.get_task(&id) {
        Ok(Some(_)) => {}
        Ok(None) => return fail(StatusCode::NOT_FOUND, format!("task '{}' not found", id)),
        Err(e) => return db_err(e),
    }
    match store.set_task_status(&id, "cancelled") {
        Ok(_) => {
            let _ = st.events.send(json!({"event": "task.cancel_requested", "task_id": id}));
            Json(json!({"task_id": id, "status": "cancelled"})).into_response()
        }
        Err(e) => db_err(e),
    }
}

async fn api_task_resume(State(st): State<AppState>, AxPath(id): AxPath<String>, Json(body): Json<Value>) -> Response {
    {
        let store = match st.store.lock() {
            Ok(s) => s,
            Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
        };
        match store.get_task(&id) {
            Ok(Some(t)) => {
                if t.status == "completed" {
                    return fail(StatusCode::BAD_REQUEST, "task is already completed");
                }
            }
            Ok(None) => return fail(StatusCode::NOT_FOUND, format!("task '{}' not found", id)),
            Err(e) => return db_err(e),
        }
    }
    let cfg = Config::load(&st.dir).unwrap_or_else(|_| st.cfg.clone());
    let auto_approve = body["auto_approve"].as_bool().unwrap_or(false);
    let learning = body["learning"].as_bool().unwrap_or(cfg.learning_enabled);
    let st2 = st.clone();
    let id2 = id.clone();
    tokio::spawn(async move {
        run_task_bg(st2, id2, auto_approve, learning, true).await;
    });
    (StatusCode::ACCEPTED, Json(json!({"task_id": id, "status": "resuming"}))).into_response()
}

async fn run_task_bg(st: AppState, task_id: String, auto_approve: bool, learning: bool, resume: bool) {
    let _guard = st.gate.lock().await;
    let cfg = match Config::load(&st.dir) {
        Ok(c) => c,
        Err(e) => {
            let _ = st.events.send(json!({"event": "task.error", "task_id": task_id, "error": e.to_string()}));
            return;
        }
    };
    let opts = AgentOptions {
        auto_approve,
        interactive: false,
        learning,
        json_events: false,
        quiet: true,
    };
    let mut agent = match build_agent(&st.dir, cfg, opts).await {
        Ok(a) => a,
        Err(e) => {
            let msg = crate::providers::truncate(&e.to_string(), 1000);
            if let Ok(s) = st.store.lock() {
                let _ = s.update_task(&task_id, "failed", 0, None, false, None, Some(&msg), false);
            }
            let _ = st.events.send(json!({"event": "task.error", "task_id": task_id, "error": e.to_string()}));
            return;
        }
    };
    agent.event_tx = Some(st.events.clone());
    let res = if resume {
        agent.resume_task(&task_id, None).await
    } else {
        agent.run_existing(&task_id).await
    };
    crate::browser::shutdown().await;
    if let Err(e) = res {
        let msg = crate::providers::truncate(&e.to_string(), 1000);
        if let Ok(s) = st.store.lock() {
            if let Ok(Some(t)) = s.get_task(&task_id) {
                if !matches!(t.status.as_str(), "completed" | "paused" | "cancelled") {
                    let _ = s.update_task(&task_id, "failed", t.current_step, None, false, None, Some(&msg), false);
                }
            }
        }
        let _ = st.events.send(json!({"event": "task.error", "task_id": task_id, "error": e.to_string()}));
    }
}

async fn api_memory(State(st): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let limit: usize = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(8).clamp(1, 50);
    let query = q.get("q").cloned().unwrap_or_default();
    if !query.trim().is_empty() {
        let cfg = Config::load(&st.dir).unwrap_or_else(|_| st.cfg.clone());
        let r = match memory::retrieve_hybrid(&st.store, &cfg, &st.dir, &query, limit).await {
            Ok(r) => r,
            Err(e) => return db_err(e),
        };
        let skills: Vec<Value> = r
            .skills
            .iter()
            .map(|s| json!({"skill": s.skill, "content": s.content}))
            .collect();
        return Json(json!({"mode": "search", "query": query, "episodic": r.episodic, "semantic": r.semantic, "skills": skills}))
            .into_response();
    }
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    let episodic = store.list_episodic(limit as i64).unwrap_or_default();
    let semantic = store.list_semantic(limit as i64).unwrap_or_default();
    Json(json!({"mode": "list", "episodic": episodic, "semantic": semantic, "skills": []})).into_response()
}

async fn api_memory_add(State(st): State<AppState>, Json(body): Json<Value>) -> Response {
    let kind = body["kind"].as_str().unwrap_or("semantic");
    let content = body["content"].as_str().unwrap_or("").trim().to_string();
    if content.is_empty() {
        return fail(StatusCode::BAD_REQUEST, "content is required");
    }
    let cfg = Config::load(&st.dir).unwrap_or_else(|_| st.cfg.clone());
    let id = {
        let store = match st.store.lock() {
            Ok(s) => s,
            Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
        };
        match kind {
            "semantic" => {
                let subject = crate::providers::truncate(&content, 60);
                store.add_semantic(&subject, &content, 0.9, "user", None)
            }
            "episodic" => store.add_episodic(None, &content, "", "manual", true, ""),
            other => return fail(StatusCode::BAD_REQUEST, format!("unknown memory kind '{}' (use semantic or episodic)", other)),
        }
    };
    let id = match id {
        Ok(i) => i,
        Err(e) => return db_err(e),
    };
    let _ = crate::vectors::sync_index(&st.store, &cfg, &st.dir).await;
    Json(json!({"id": id, "kind": kind})).into_response()
}

async fn api_skills(State(st): State<AppState>) -> Response {
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    match store.list_skills() {
        Ok(skills) => Json(json!({"skills": skills})).into_response(),
        Err(e) => db_err(e),
    }
}

async fn api_skill_test(State(st): State<AppState>, AxPath(id): AxPath<String>) -> Response {
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    let skill = match store.get_skill(&id) {
        Ok(Some(s)) => s,
        Ok(None) => return fail(StatusCode::NOT_FOUND, format!("skill '{}' not found", id)),
        Err(e) => return db_err(e),
    };
    let spath = config::skill_path(&st.dir, &skill.path);
    match learning::validate_skill_dir(&spath) {
        Ok(msg) => {
            if let Err(e) = store.set_skill_status(&id, "active", Some(&msg)) {
                return db_err(e);
            }
            Json(json!({"id": id, "status": "active", "message": msg})).into_response()
        }
        Err(e) => {
            let msg = e.to_string();
            let _ = store.set_skill_status(&id, "rejected", Some(&msg));
            Json(json!({"id": id, "status": "rejected", "message": msg})).into_response()
        }
    }
}

async fn api_evolution(State(st): State<AppState>) -> Response {
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    match store.list_proposals(100) {
        Ok(proposals) => Json(json!({"proposals": proposals})).into_response(),
        Err(e) => db_err(e),
    }
}

async fn api_evolution_approve(State(st): State<AppState>, AxPath(id): AxPath<String>) -> Response {
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    let p = match store.get_proposal(&id) {
        Ok(Some(p)) => p,
        Ok(None) => return fail(StatusCode::NOT_FOUND, format!("proposal '{}' not found", id)),
        Err(e) => return db_err(e),
    };
    match (p.level, p.status.as_str()) {
        (3, "pending_evaluation") | (3, "pending_human_approval") => fail(
            StatusCode::BAD_REQUEST,
            format!(
                "proposal {} is a Level 3 strategy and needs a benchmark gate. Run: evo eval run --proposal {}",
                p.id, p.id
            ),
        ),
        (4, "pending_human_approval") => {
            let res = store.add_version(Some(&p.id), 4, "runtime", &p.payload).and_then(|v| {
                store.set_proposal_status(&p.id, "approved")?;
                Ok(v)
            });
            match res {
                Ok(v) => Json(json!({
                    "id": id, "status": "approved", "version": v,
                    "note": "Level 4 runtime changes are never auto-applied; review and implement them manually."
                }))
                .into_response(),
                Err(e) => db_err(e),
            }
        }
        _ => fail(
            StatusCode::BAD_REQUEST,
            format!("proposal {} (level {}, status '{}') cannot be approved in this state", p.id, p.level, p.status),
        ),
    }
}

async fn api_evolution_reject(State(st): State<AppState>, AxPath(id): AxPath<String>) -> Response {
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    let p = match store.get_proposal(&id) {
        Ok(Some(p)) => p,
        Ok(None) => return fail(StatusCode::NOT_FOUND, format!("proposal '{}' not found", id)),
        Err(e) => return db_err(e),
    };
    if !p.status.starts_with("pending") {
        return fail(StatusCode::BAD_REQUEST, format!("proposal {} is '{}' and cannot be rejected", p.id, p.status));
    }
    match store.set_proposal_status(&id, "rejected") {
        Ok(_) => Json(json!({"id": id, "status": "rejected"})).into_response(),
        Err(e) => db_err(e),
    }
}

async fn api_evaluations(State(st): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let limit: i64 = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(20).clamp(1, 200);
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    match store.list_evaluations(limit) {
        Ok(evals) => Json(json!({"evaluations": evals})).into_response(),
        Err(e) => db_err(e),
    }
}

async fn api_eval_start(State(st): State<AppState>, Json(body): Json<Value>) -> Response {
    let proposal = body["proposal"].as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let limit = body["limit"].as_u64().map(|v| v as usize);
    let st2 = st.clone();
    tokio::spawn(async move {
        let _guard = st2.gate.lock().await;
        let cfg = match Config::load(&st2.dir) {
            Ok(c) => c,
            Err(e) => {
                let _ = st2.events.send(json!({"event": "eval.failed", "error": e.to_string()}));
                return;
            }
        };
        let opts = AgentOptions {
            auto_approve: true,
            interactive: false,
            learning: false,
            json_events: false,
            quiet: true,
        };
        let mut agent = match build_agent(&st2.dir, cfg, opts).await {
            Ok(a) => a,
            Err(e) => {
                let _ = st2.events.send(json!({"event": "eval.failed", "error": e.to_string()}));
                return;
            }
        };
        agent.event_tx = Some(st2.events.clone());
        let prop = match &proposal {
            Some(id) => st2
                .store
                .lock()
                .ok()
                .and_then(|s| s.get_proposal(id).ok().flatten()),
            None => None,
        };
        if proposal.is_some() && prop.is_none() {
            let _ = st2.events.send(json!({"event": "eval.failed", "error": "proposal not found"}));
            return;
        }
        let suite_res = eval::run_suite(&mut agent, prop.as_ref(), limit).await;
        crate::browser::shutdown().await;
        match suite_res {
            Ok(rec) => {
                let _ = st2.events.send(json!({"event": "eval.completed", "evaluation": rec}));
            }
            Err(e) => {
                let _ = st2.events.send(json!({"event": "eval.failed", "error": e.to_string()}));
            }
        }
    });
    (StatusCode::ACCEPTED, Json(json!({"status": "started"}))).into_response()
}

async fn api_audit(State(st): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let limit: i64 = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(50).clamp(1, 500);
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    match store.list_audit(limit) {
        Ok(rows) => {
            let out: Vec<Value> = rows
                .into_iter()
                .map(|(task_id, action, detail, allowed, created_at)| {
                    json!({"task_id": task_id, "action": action, "detail": detail, "allowed": allowed, "created_at": created_at})
                })
                .collect();
            Json(json!({"audit": out})).into_response()
        }
        Err(e) => db_err(e),
    }
}

async fn api_schedules(State(st): State<AppState>) -> Response {
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    match store.list_schedules() {
        Ok(list) => Json(json!({"schedules": list})).into_response(),
        Err(e) => db_err(e),
    }
}

async fn api_schedule_add(State(st): State<AppState>, Json(body): Json<Value>) -> Response {
    let objective = body["objective"].as_str().unwrap_or("").trim().to_string();
    if objective.is_empty() {
        return fail(StatusCode::BAD_REQUEST, "objective is required");
    }
    let kind = body["kind"].as_str().unwrap_or("interval");
    if !matches!(kind, "interval" | "cron") {
        return fail(StatusCode::BAD_REQUEST, "kind must be 'interval' or 'cron'");
    }
    let spec = body["spec"].as_str().unwrap_or("").trim().to_string();
    let next = match crate::sched::compute_next(kind, &spec, chrono::Local::now()) {
        Ok(Some(n)) => n,
        Ok(None) => return fail(StatusCode::BAD_REQUEST, "no next run time for this cron expression"),
        Err(e) => return fail(StatusCode::BAD_REQUEST, e.to_string()),
    };
    let name = body["name"].as_str().unwrap_or("").trim().to_string();
    let name = if name.is_empty() { crate::providers::truncate(&objective, 50) } else { name };
    let auto_approve = body["auto_approve"].as_bool().unwrap_or(false);
    let next_str = next.to_rfc3339();
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    match store.add_schedule(&name, &objective, kind, &spec, auto_approve, Some(&next_str)) {
        Ok(rec) => (StatusCode::CREATED, Json(json!({"schedule": rec}))).into_response(),
        Err(e) => db_err(e),
    }
}

async fn api_schedule_toggle(State(st): State<AppState>, AxPath(id): AxPath<String>) -> Response {
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    let rec = match store.get_schedule(&id) {
        Ok(Some(r)) => r,
        Ok(None) => return fail(StatusCode::NOT_FOUND, format!("schedule '{}' not found", id)),
        Err(e) => return db_err(e),
    };
    let enable = !rec.enabled;
    if let Err(e) = store.set_schedule_enabled(&id, enable) {
        return db_err(e);
    }
    if enable {
        if let Ok(Some(next)) = crate::sched::compute_next(&rec.kind, &rec.spec, chrono::Local::now()) {
            let _ = store.record_schedule_run(&id, rec.last_run.as_deref().unwrap_or(""), Some(&next.to_rfc3339()));
        }
    }
    Json(json!({"id": id, "enabled": enable})).into_response()
}

async fn api_schedule_delete(State(st): State<AppState>, AxPath(id): AxPath<String>) -> Response {
    let store = match st.store.lock() {
        Ok(s) => s,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "store lock poisoned"),
    };
    match store.delete_schedule(&id) {
        Ok(true) => Json(json!({"id": id, "deleted": true})).into_response(),
        Ok(false) => fail(StatusCode::NOT_FOUND, format!("schedule '{}' not found", id)),
        Err(e) => db_err(e),
    }
}

async fn ws_handler(ws: WebSocketUpgrade, State(st): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| ws_loop(socket, st))
}

async fn ws_loop(mut socket: WebSocket, st: AppState) {
    let mut rx = st.events.subscribe();
    let hello = json!({"event": "connected", "ts": crate::db::now()}).to_string();
    if socket.send(WsMessage::Text(hello)).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Ok(v) => {
                    if socket.send(WsMessage::Text(v.to_string())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            msg = socket.recv() => match msg {
                Some(Ok(WsMessage::Close(_))) | None => break,
                Some(Ok(WsMessage::Text(t))) => {
                    if t.trim() == "ping" {
                        let _ = socket.send(WsMessage::Text(json!({"event": "pong"}).to_string())).await;
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(_)) => break,
            }
        }
    }
}
