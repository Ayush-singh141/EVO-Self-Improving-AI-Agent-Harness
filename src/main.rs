use anyhow::{anyhow, bail, Result};
use clap::{Parser, Subcommand};
use evo::config::{self, Config, PROVIDER_NAMES};
use evo::db::{self, Store};
use evo::eval;
use evo::learning;
use evo::memory;
use evo::providers::{http_client, truncate, Message};
use evo::sched;
use chrono::Local;
use evo::router;
use evo::runtime::{Agent, AgentOptions, RunOptions};
use evo::tools;
use evo::ui;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Parser)]
#[command(name = "evo", version, about = "EVO - self-improving AI agent runtime (Rust)")]
struct Cli {
    /// Data directory (default: .evo or $EVO_HOME)
    #[arg(long, global = true)]
    dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Create the data directory, default config and database
    Init,
    /// Show or change configuration
    Config {
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
    /// Select or test model providers
    Provider {
        #[command(subcommand)]
        cmd: ProviderCmd,
    },
    /// List models from an OpenRouter-compatible catalog
    Models {
        #[arg(long, default_value = "openrouter")]
        provider: String,
        /// Show only free (zero-price) models
        #[arg(long)]
        free: bool,
        /// Show only tool-capable models
        #[arg(long)]
        tools_only: bool,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// List available tools and their permission class
    Tools,
    /// Run a task with the agent
    Run(RunArgs),
    /// Interactive chat session
    Chat {
        /// Auto-approve destructive/external tools
        #[arg(long)]
        yes: bool,
        /// Choose a saved session and continue it
        #[arg(long)]
        resume: bool,
    },
    /// Inspect, pause, resume or cancel tasks
    Tasks {
        #[command(subcommand)]
        cmd: TasksCmd,
    },
    /// Search and add memories
    Memory {
        #[command(subcommand)]
        cmd: MemoryCmd,
    },
    /// List, show and test skills
    Skills {
        #[command(subcommand)]
        cmd: SkillsCmd,
    },
    /// Evolution proposals, approvals and rollback
    Evolution {
        #[command(subcommand)]
        cmd: EvoCmd,
    },
    /// Benchmarks and evaluation runs
    Eval {
        #[command(subcommand)]
        cmd: EvalCmd,
    },
    /// Show runtime status
    Status,
    /// Show the audit log
    Audit {
        #[arg(long, default_value_t = 20)]
        limit: i64,
    },
    /// Run one tool directly, for testing: evo tool browser_open '{"url":"https://example.com"}'
    Tool {
        name: String,
        #[arg(default_value = "{}")]
        args: String,
    },
    /// Start the web dashboard, REST API, WebSocket events and scheduler
    Serve {
        #[arg(long, default_value_t = 8787)]
        port: u16,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
    },
    /// Test the tool sandbox (local or Docker)
    Sandbox {
        #[command(subcommand)]
        cmd: SandboxCmd,
    },
    /// MCP servers: list tools and call them
    Mcp {
        #[command(subcommand)]
        cmd: McpCmd,
    },
    /// Scheduled tasks (interval or cron)
    Schedule {
        #[command(subcommand)]
        cmd: ScheduleCmd,
    },
    /// Database tools (PostgreSQL mirror sync)
    Db {
        #[command(subcommand)]
        cmd: DbCmd,
    },
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Print the effective configuration (keys are masked)
    Show,
    /// Set a value, e.g. `evo config set provider openai`, `evo config set openrouter.mode default`
    Set { key: String, value: String },
    /// Store an API key in the local secrets file (never commit it)
    SetKey { provider: String, key: String },
}

#[derive(Subcommand)]
enum ProviderCmd {
    /// List all providers and their configuration
    List,
    /// Change the active provider
    Use { provider: String },
    /// Check connectivity and list candidate models
    Test { provider: Option<String> },
}

#[derive(Parser, Debug)]
struct RunArgs {
    /// The objective for the agent
    objective: Vec<String>,
    #[arg(long)]
    session: Option<String>,
    #[arg(long)]
    max_steps: Option<u32>,
    /// Auto-approve destructive/external tools
    #[arg(long)]
    yes: bool,
    /// Print events and the final result as JSON
    #[arg(long)]
    json: bool,
    /// Skip the learning loop after the task
    #[arg(long)]
    no_learn: bool,
    /// Override the provider for this run
    #[arg(long)]
    provider: Option<String>,
    /// Override the model for this run
    #[arg(long)]
    model: Option<String>,
    /// OpenRouter model mode: free | default
    #[arg(long)]
    model_mode: Option<String>,
}

#[derive(Subcommand)]
enum TasksCmd {
    List {
        #[arg(long, default_value_t = 20)]
        limit: i64,
    },
    Show { id: String },
    Pause { id: String },
    Cancel { id: String },
    /// Resume an interrupted or paused task
    Resume {
        id: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        max_steps: Option<u32>,
        /// Wait until the recorded quota reset time (resume_after) before resuming
        #[arg(long)]
        wait: bool,
    },
    /// Show workspace changes made by a task relative to its snapshot
    Diff {
        /// Task id (default: latest task)
        id: Option<String>,
    },
    /// Restore the workspace to the snapshot taken before a task's edits
    Undo {
        /// Task id (default: latest task)
        id: Option<String>,
    },
}

#[derive(Subcommand)]
enum MemoryCmd {
    Search {
        query: Vec<String>,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    List {
        #[arg(long, default_value_t = 20)]
        limit: i64,
    },
    Add {
        /// semantic | episodic
        #[arg(long, default_value = "semantic")]
        kind: String,
        content: Vec<String>,
    },
    /// Build or refresh vector embeddings for all memories (local or Qdrant)
    Reindex,
}

#[derive(Subcommand)]
enum SkillsCmd {
    List,
    Show { id: String },
    /// Validate a skill and promote it from candidate to active on success
    Test { id: String },
}

#[derive(Subcommand)]
enum EvoCmd {
    List {
        #[arg(long, default_value_t = 30)]
        limit: i64,
    },
    Show { id: String },
    Approve { id: String },
    Reject { id: String },
    /// Roll back the active version of a kind (default: strategy)
    Rollback {
        #[arg(long, default_value = "strategy")]
        kind: String,
    },
}

#[derive(Subcommand)]
enum EvalCmd {
    /// Run the benchmark suite (optionally gating a strategy proposal)
    Run {
        #[arg(long)]
        proposal: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
    },
    List {
        #[arg(long, default_value_t = 20)]
        limit: i64,
    },
}

#[derive(Subcommand)]
enum SandboxCmd {
    /// Run a shell command and a Python snippet in the configured sandbox
    Test,
}

#[derive(Subcommand)]
enum McpCmd {
    /// Connect to the configured MCP servers and list their tools
    List,
    /// Call an MCP tool: evo mcp call mcp_<server>_<tool> '{"arg":"value"}'
    Call {
        tool: String,
        #[arg(default_value = "{}")]
        args: String,
    },
    /// Add (or replace) a stdio MCP server: evo mcp add <name> <command> [args...]
    Add {
        name: String,
        command: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Remove an MCP server by name
    Remove { name: String },
}

#[derive(Subcommand)]
enum ScheduleCmd {
    /// List schedules
    List,
    /// Add a schedule: --every 30m | --every 2h | --every 1d  or  --cron "0 9 * * *"
    Add {
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        every: Option<String>,
        #[arg(long)]
        cron: Option<String>,
        /// Approve tools that need approval without asking
        #[arg(long)]
        yes: bool,
        objective: Vec<String>,
    },
    Remove { id: String },
    Enable { id: String },
    Disable { id: String },
    /// Run a schedule once now
    Run { id: String },
    /// Run the scheduler loop in the foreground
    Start,
}

#[derive(Subcommand)]
enum DbCmd {
    /// Copy all SQLite records into the configured PostgreSQL database
    Sync,
}

fn resolve_dir(cli_dir: &Option<PathBuf>) -> PathBuf {
    if let Some(d) = cli_dir {
        return d.clone();
    }
    if let Ok(home) = std::env::var("EVO_HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home);
        }
    }
    PathBuf::from(".evo")
}

/// Split the primary route into (model pool preview, openrouter mode).
fn route_parts(cfg: &Config, router: Option<&router::Router>) -> (String, String) {
    let mode = if cfg.provider == "openrouter" {
        cfg.provider_cfg(&cfg.provider).map(|c| c.model_mode.clone()).unwrap_or_default()
    } else {
        String::new()
    };
    let models = router
        .and_then(|r| r.describe().into_iter().next())
        .and_then(|d| d.split('[').nth(1).map(|s| s.trim_end_matches(']').to_string()))
        .unwrap_or_default();
    let models = if models.chars().count() > 96 {
        let mut s: String = models.chars().take(96).collect();
        s.push_str("…");
        s
    } else {
        models
    };
    (models, mode)
}

fn choose_session(sessions: &[db::SessionSummary]) -> Result<Option<db::SessionSummary>> {
    println!("  {}", ui::dim("Saved sessions"));
    println!(
        "  {:<3} {:<19} {:<5} {:<14} {}",
        "#",
        "UPDATED",
        "TURNS",
        "SESSION",
        "TITLE"
    );
    for (i, s) in sessions.iter().enumerate() {
        let updated = s.updated_at.replace('T', " ");
        let updated: String = updated.chars().take(19).collect();
        println!(
            "  {:<3} {:<19} {:<5} {:<14} {}",
            i + 1,
            updated,
            s.turns,
            s.id,
            truncate(&s.title, 60)
        );
    }
    println!();
    loop {
        print!("  Select session number or ID (q to cancel): ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let n = std::io::stdin().read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let choice = line.trim();
        if choice.is_empty() || choice.eq_ignore_ascii_case("q") {
            return Ok(None);
        }
        if let Ok(idx) = choice.parse::<usize>() {
            if idx >= 1 && idx <= sessions.len() {
                return Ok(Some(sessions[idx - 1].clone()));
            }
        }
        if let Some(s) = sessions.iter().find(|s| s.id == choice) {
            return Ok(Some(s.clone()));
        }
        println!(
            "  {} Enter a number from 1 to {}, a session ID, or q.",
            ui::warn("⚠"),
            sessions.len()
        );
    }
}

async fn change_provider_chat(agent: &mut Agent, cfg: &mut Config, dir: &Path) -> Result<()> {
    println!("  {}", ui::dim("Choose a provider"));
    for (i, name) in PROVIDER_NAMES.iter().enumerate() {
        let p = cfg.provider_cfg(name).unwrap();
        let active = if *name == cfg.provider { "(active)" } else { "" };
        let key_state = if *name == "ollama" {
            "key: not needed"
        } else if cfg.api_key(dir, name).is_some() {
            "key: set"
        } else {
            "key: missing"
        };
        let model = if p.model.is_empty() { "(auto)" } else { p.model.as_str() };
        println!(
            "    {}. {:<11} {:<9} mode: {:<8} model: {:<28} {}",
            i + 1,
            name,
            active,
            if *name == "openrouter" { p.model_mode.as_str() } else { "-" },
            model,
            key_state
        );
    }
    print!("  Provider number or name (empty to cancel): ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let n = std::io::stdin().read_line(&mut line)?;
    if n == 0 {
        return Ok(());
    }
    let choice = line.trim();
    if choice.is_empty() {
        return Ok(());
    }
    let provider = if let Ok(idx) = choice.parse::<usize>() {
        if idx >= 1 && idx <= PROVIDER_NAMES.len() {
            PROVIDER_NAMES[idx - 1].to_string()
        } else {
            println!("  {} Invalid provider selection.", ui::warn("⚠"));
            return Ok(());
        }
    } else if PROVIDER_NAMES.contains(&choice) {
        choice.to_string()
    } else {
        println!("  {} Unknown provider '{}'.", ui::warn("⚠"), choice);
        return Ok(());
    };
    if provider != "ollama" {
        print!("  API key for {} (empty keeps current): ", provider);
        let _ = std::io::stdout().flush();
        let mut key_line = String::new();
        let n = std::io::stdin().read_line(&mut key_line)?;
        if n == 0 {
            return Ok(());
        }
        let key = key_line.trim();
        if !key.is_empty() {
            config::set_secret(dir, &provider, key)?;
            println!(
                "  {} stored API key for '{}' in {}",
                ui::ok("✔"),
                provider,
                dir.join("secrets.toml").display()
            );
        } else if cfg.api_key(dir, &provider).is_none() {
            println!(
                "  {} No API key for '{}'. Run /change-provider again or: evo config set-key {} <key>",
                ui::warn("⚠"),
                provider,
                provider
            );
            return Ok(());
        }
    }
    let mut new_cfg = cfg.clone();
    new_cfg.provider = provider.clone();
    // Effort is model-specific. Reset it when the new model does not support the level.
    let new_model = new_cfg.model(&provider);
    let skip_effort_check = provider == "openrouter" && new_model.trim().is_empty();
    if !new_cfg.effort.is_empty() && !skip_effort_check {
        let supported = evo::effort::resolve(&new_cfg, dir, &provider, &new_model)
            .await
            .unwrap_or_default();
        if !supported.iter().any(|l| l == &new_cfg.effort) {
            println!(
                "  {} effort '{}' is not supported by {}; reset to default",
                ui::warn("⚠"),
                new_cfg.effort,
                if new_model.trim().is_empty() { provider.as_str() } else { new_model.as_str() }
            );
            new_cfg.effort.clear();
        }
    }
    match agent.apply_config(new_cfg.clone()).await {
        Ok(()) => {
            new_cfg.save(dir)?;
            *cfg = new_cfg;
            let (models, mode) = route_parts(cfg, agent.router.as_ref());
            println!(
                "  {} switched provider to {}{}",
                ui::ok("✔"),
                ui::accent(&provider),
                if mode.is_empty() { String::new() } else { format!(" · mode {}", mode) }
            );
            if !models.is_empty() {
                println!("  {} {}", ui::dim("models"), ui::dim(&models));
            }
            println!("  {}", ui::dim("use /models to choose another model"));
        }
        Err(e) => {
            println!(
                "  {} could not switch to '{}': {:#}",
                ui::err("✘"),
                provider,
                e
            );
        }
    }
    Ok(())
}

/// `/models` chat command: list models for the current provider and switch model.
async fn models_chat(agent: &mut Agent, cfg: &mut Config, dir: &Path, arg: &str) -> Result<()> {
    let provider = cfg.provider.clone();
    let current = cfg.model(&provider);
    let current_label = if current.trim().is_empty() { "(auto)".to_string() } else { current.clone() };
    let arg = arg.trim();
    let models = if arg.is_empty() {
        print!("  {} Loading models for {}... ", ui::dim("…"), provider);
        let _ = std::io::stdout().flush();
        router::fetch_provider_models(cfg, dir, &provider).await?
    } else {
        router::fetch_provider_models(cfg, dir, &provider).await?
    };
    if models.is_empty() {
        println!("no models returned by {}", provider);
        return Ok(());
    }
    let shown = models.len().min(40);
    let pick = if arg.is_empty() {
        println!("{} available · current: {}", models.len(), ui::accent(&current_label));
        for (i, m) in models.iter().take(shown).enumerate() {
            let mark = if *m == current { "  (current)" } else { "" };
            println!("    {}. {}{}", i + 1, m, mark);
        }
        if models.len() > shown {
            println!(
                "    … and {} more; type a full model name, or: /models <name>",
                models.len() - shown
            );
        }
        if current.trim().is_empty() && provider == "openrouter" {
            println!("    {}", ui::dim("current: (auto) — EVO picks a model from this list"));
        }
        print!("  Model number or name (empty keeps current): ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let n = std::io::stdin().read_line(&mut line)?;
        if n == 0 {
            return Ok(());
        }
        line.trim().to_string()
    } else {
        arg.to_string()
    };
    if pick.is_empty() {
        return Ok(());
    }
    let chosen = if let Ok(idx) = pick.parse::<usize>() {
        if arg.is_empty() && idx >= 1 && idx <= shown {
            Some(models[idx - 1].clone())
        } else {
            None
        }
    } else {
        models.iter().find(|m| m.as_str() == pick).cloned()
    };
    let chosen = match chosen {
        Some(m) => m,
        None => {
            println!(
                "  {} Unknown model '{}' for {}. Nothing changed.",
                ui::warn("⚠"),
                pick,
                provider
            );
            return Ok(());
        }
    };
    if chosen == current {
        println!("  {} {} already uses {}", ui::ok("✔"), provider, ui::accent(&chosen));
        return Ok(());
    }
    let mut new_cfg = cfg.clone();
    if let Some(c) = new_cfg.provider_cfg_mut(&provider) {
        c.model = chosen.clone();
    }
    if !new_cfg.effort.is_empty() {
        let supported = evo::effort::resolve(&new_cfg, dir, &provider, &chosen)
            .await
            .unwrap_or_default();
        if !supported.iter().any(|l| l == &new_cfg.effort) {
            println!(
                "  {} effort '{}' is not supported by {}; reset to default",
                ui::warn("⚠"),
                new_cfg.effort,
                chosen
            );
            new_cfg.effort.clear();
        }
    }
    match agent.apply_config(new_cfg.clone()).await {
        Ok(()) => {
            new_cfg.save(dir)?;
            *cfg = new_cfg;
            println!(
                "  {} switched model to {} for {}",
                ui::ok("✔"),
                ui::accent(&chosen),
                provider
            );
        }
        Err(e) => {
            println!("  {} could not switch model: {:#}", ui::err("✘"), e);
        }
    }
    Ok(())
}

async fn openrouter_live_quota(cfg: &Config, dir: &Path) -> Option<serde_json::Value> {
    let key = cfg.api_key(dir, "openrouter")?;
    let client = http_client(15).ok()?;
    let resp = client
        .get("https://openrouter.ai/api/v1/auth/key")
        .bearer_auth(key)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<serde_json::Value>().await.ok()
}

/// `/usage` chat command: show current configuration and provider usage.
async fn usage_chat(agent: &mut Agent, cfg: &mut Config, dir: &Path) -> Result<()> {
    let provider = cfg.provider.clone();
    let model = active_model_for(cfg, agent, &provider);
    let model_label = if model.trim().is_empty() { "(auto)".to_string() } else { model.clone() };
    let pcfg = cfg.provider_cfg(&provider).cloned().unwrap_or_default();
    let key_state = if provider == "ollama" {
        "not needed"
    } else if cfg.api_key(dir, &provider).is_some() {
        "set"
    } else {
        "missing"
    };
    let effort = if cfg.effort.is_empty() { "default".to_string() } else { cfg.effort.clone() };
    println!();
    println!(
        "  {} {} · {} · {}",
        ui::accent("✻ usage"),
        ui::accent(&provider),
        model_label,
        ui::dim(&format!("effort {}", effort))
    );
    println!("  {}", ui::dim("configuration"));
    println!("    {:<12} {}", "provider", provider);
    println!("    {:<12} {}", "model", model_label);
    println!("    {:<12} {}", "effort", effort);
    println!("    {:<12} {}", "api key", key_state);
    println!("    {:<12} {}", "base url", pcfg.base_url);
    println!("    {:<12} {}", "workspace", agent.workspace.display());
    println!("    {:<12} {}", "data dir", dir.display());
    println!("    {:<12} temperature {} · max steps {}", "limits", cfg.temperature, cfg.max_steps);
    println!(
        "    {:<12} approvals {} · auto-compact {} · learning {}",
        "features",
        if cfg.require_approval { "on" } else { "off" },
        if cfg.auto_compact { "on" } else { "off" },
        if cfg.learning_enabled { "on" } else { "off" }
    );
    println!(
        "    {:<12} {} · image {} · network {}",
        "sandbox", cfg.sandbox, cfg.sandbox_image, cfg.sandbox_network
    );
    println!(
        "    {:<12} {} · embeddings {}",
        "memory",
        cfg.vector_store,
        if cfg.embedding_provider.is_empty() {
            "local".to_string()
        } else {
            format!("{} / {}", cfg.embedding_provider, cfg.embedding_model)
        }
    );
    println!(
        "    {:<12} {}",
        "fallback",
        if cfg.fallback_providers.is_empty() {
            "(none)".to_string()
        } else {
            cfg.fallback_providers.join(", ")
        }
    );

    let store = Store::open(&config::db_path(dir))?;
    let today = chrono::Utc::now().format("%Y-%m-%dT00:00:00").to_string();
    let day = store.usage_totals(&provider, Some(&today))?;
    let all = store.usage_totals(&provider, None)?;
    let fmt_totals = |t: &evo::db::UsageTotals| {
        format!(
            "{} calls · {} in + {} out = {} tokens",
            t.requests, t.prompt_tokens, t.completion_tokens, t.total_tokens
        )
    };
    println!("  {}", ui::dim(&format!("usage for {} (tracked by EVO)", provider)));
    println!("    {:<12} {}", "today", fmt_totals(&day));
    println!("    {:<12} {}", "all time", fmt_totals(&all));
    if all.requests > 0 {
        println!("    {}", ui::dim("by model"));
        for m in store.usage_by_model(&provider, None)?.into_iter().take(8) {
            println!(
                "      {:<36} {:>6} calls   {:>10} tokens",
                m.model, m.requests, m.total_tokens
            );
        }
    } else {
        println!(
            "    {}",
            ui::dim("no model calls recorded yet; tracking starts with the next model call")
        );
    }
    println!(
        "    {}",
        ui::dim("tokens = units of text the model reads (in) and writes (out)")
    );

    if provider == "openrouter" {
        println!("  {}", ui::dim("openrouter live quota"));
        match openrouter_live_quota(cfg, dir).await {
            Some(v) => {
                let d = &v["data"];
                if let Some(f) = d.get("free_model_daily_requests").filter(|f| f.is_object()) {
                    println!(
                        "    free requests today  {} used · {} limit · {} left",
                        f["used"], f["limit"], f["remaining"]
                    );
                }
                if let Some(u) = d.get("usage").and_then(|x| x.as_f64()) {
                    let limit = d.get("limit").and_then(|x| x.as_f64());
                    let remaining = d.get("limit_remaining").and_then(|x| x.as_f64());
                    let tail = match (limit, remaining) {
                        (Some(l), Some(r)) => format!(" · limit ${:.2} · remaining ${:.2}", l, r),
                        _ => String::new(),
                    };
                    println!("    key usage            ${:.4}{}", u, tail);
                }
            }
            None => println!("    {}", ui::dim("could not read live quota from OpenRouter")),
        }
    } else if provider != "ollama" {
        println!(
            "  {}",
            ui::dim("live quota is shown only for OpenRouter; usage above is tracked locally by EVO")
        );
    }
    println!();
    Ok(())
}

fn active_model_for(cfg: &Config, agent: &Agent, provider: &str) -> String {
    let m = cfg.model(provider);
    if !m.trim().is_empty() {
        return m;
    }
    if provider == "openrouter" {
        if let Some(r) = agent.router.as_ref() {
            if let Some(route) = r.routes.iter().find(|rt| rt.provider_name == "openrouter") {
                if let Some(first) = route.candidates.first() {
                    return first.clone();
                }
            }
        }
    }
    m
}

/// `/effort` chat command: show or set the thinking effort for the active model.
async fn effort_chat(agent: &mut Agent, cfg: &mut Config, dir: &Path, arg: &str) -> Result<()> {
    let provider = cfg.provider.clone();
    let model = active_model_for(cfg, agent, &provider);
    let supported = evo::effort::resolve(cfg, dir, &provider, &model).await?;
    let model_label = if model.trim().is_empty() { "(auto)".to_string() } else { model.clone() };
    let arg = arg.trim();
    if arg.is_empty() {
        println!(
            "  {} {} model {} · effort",
            ui::dim("✻"),
            ui::accent(&provider),
            ui::dim(&model_label)
        );
        if supported.is_empty() {
            println!(
                "  {} effort is not available for this model.",
                ui::warn("⚠")
            );
            if !cfg.effort.is_empty() {
                println!(
                    "  {}",
                    ui::dim(&format!(
                        "saved effort '{}' is ignored for this model; /effort default clears it",
                        cfg.effort
                    ))
                );
            }
            return Ok(());
        }
        let current = if cfg.effort.is_empty() { "default".to_string() } else { cfg.effort.clone() };
        println!("  current  {}", ui::accent(&current));
        let levels: Vec<String> = supported
            .iter()
            .map(|l| if *l == current { format!("{} (current)", l) } else { l.clone() })
            .collect();
        println!("  levels   {}", levels.join(", "));
        println!(
            "  {}",
            ui::dim("usage: /effort <level>  ·  /effort default (use the model default)")
        );
        return Ok(());
    }
    if matches!(arg.to_lowercase().as_str(), "default" | "auto" | "off" | "reset" | "clear") {
        cfg.effort.clear();
        agent.cfg.effort.clear();
        cfg.save(dir)?;
        println!("  {} effort reset to the model default", ui::ok("✔"));
        return Ok(());
    }
    if supported.is_empty() {
        println!(
            "  {} effort is not supported by {} model {}. Nothing changed.",
            ui::warn("⚠"),
            provider,
            model_label
        );
        return Ok(());
    }
    let wanted = arg.to_lowercase();
    if !supported.iter().any(|l| l == &wanted) {
        println!(
            "  {} '{}' is not supported by {} model {}. Valid levels: {}",
            ui::warn("⚠"),
            arg,
            provider,
            model_label,
            supported.join(", ")
        );
        return Ok(());
    }
    cfg.effort = wanted.clone();
    agent.cfg.effort = wanted.clone();
    cfg.save(dir)?;
    println!(
        "  {} effort set to {} for {} · {}",
        ui::ok("✔"),
        ui::accent(&wanted),
        provider,
        model_label
    );
    Ok(())
}

fn mask_key(k: &Option<String>) -> Option<String> {
    k.as_ref().map(|v| {
        if v.len() <= 6 {
            "***".to_string()
        } else {
            format!("{}...{}", &v[..3], &v[v.len() - 3..])
        }
    })
}

fn redacted(cfg: &Config) -> Config {
    let mut c = cfg.clone();
    for name in PROVIDER_NAMES {
        if let Some(p) = c.provider_cfg_mut(name) {
            p.api_key = mask_key(&p.api_key);
        }
    }
    c
}

fn apply_overrides(mut cfg: Config, args: &RunArgs) -> Result<Config> {
    if let Some(p) = &args.provider {
        if !PROVIDER_NAMES.contains(&p.as_str()) {
            bail!("unknown provider '{}'. Valid: {}", p, PROVIDER_NAMES.join(", "));
        }
        cfg.provider = p.clone();
    }
    if let Some(m) = &args.model {
        let p = cfg.provider.clone();
        if let Some(c) = cfg.provider_cfg_mut(&p) {
            c.model = m.clone();
        }
    }
    if let Some(mode) = &args.model_mode {
        if !matches!(mode.as_str(), "free" | "default") {
            bail!("--model-mode must be 'free' or 'default'");
        }
        let p = cfg.provider.clone();
        if let Some(c) = cfg.provider_cfg_mut(&p) {
            c.model_mode = mode.clone();
        }
    }
    Ok(cfg)
}

/// Resolve an optional task id to a task record (default: most recent task).
fn resolve_task(store: &Store, id: Option<&str>) -> Result<db::TaskRecord> {
    match id {
        Some(id) => store
            .get_task(id)?
            .ok_or_else(|| anyhow!("task '{}' not found", id)),
        None => store
            .latest_task_any()?
            .ok_or_else(|| anyhow!("no tasks found yet")),
    }
}

/// `/cost` chat command: token usage per provider for today and all time.
fn cost_chat(store: &Store) -> Result<()> {
    let all = store.usage_by_provider(None)?;
    let today_key = chrono::Utc::now().format("%Y-%m-%dT00:00:00").to_string();
    let day = store.usage_by_provider(Some(&today_key))?;
    println!();
    println!("  {} {}", ui::accent("✻ cost"), ui::dim("(tokens tracked by EVO)"));
    if all.is_empty() {
        println!("    {}", ui::dim("no model calls recorded yet; tracking starts with the next model call"));
        println!();
        return Ok(());
    }
    let mut t_calls = 0u64;
    let mut t_in = 0u64;
    let mut t_out = 0u64;
    let mut t_total = 0u64;
    let mut d_calls = 0u64;
    let mut d_total = 0u64;
    for a in &all {
        let day_row = day.iter().find(|d| d.0 == a.0);
        let (_, dc, din, dout, dt) = day_row.cloned().unwrap_or((a.0.clone(), 0, 0, 0, 0));
        println!(
            "    {:<12} today {:>5} calls {:>10} tokens ({} in + {} out) · all {:>5} calls {:>10} tokens ({} in + {} out)",
            a.0, dc, dt, din, dout, a.1, a.4, a.2, a.3
        );
        t_calls += a.1;
        t_in += a.2;
        t_out += a.3;
        t_total += a.4;
        d_calls += dc;
        d_total += dt;
    }
    println!(
        "    {:<12} today {:>5} calls {:>10} tokens · all {:>5} calls {:>10} tokens ({} in + {} out)",
        "TOTAL", d_calls, d_total, t_calls, t_total, t_in, t_out
    );
    println!();
    Ok(())
}

/// `/status` chat command: compact view of the active session and permissions.
fn status_chat(agent: &Agent, cfg: &Config, dir: &Path, store: &Store, session: &str, uptime_secs: f64) {
    let provider = cfg.provider.clone();
    let model = active_model_for(cfg, agent, &provider);
    let model_label = if model.trim().is_empty() { "(auto)".to_string() } else { model };
    let routes = agent.router.as_ref().map(|r| r.describe().join(" | ")).unwrap_or_else(|| "(none)".into());
    let allowed = if cfg.allowed_tools.is_empty() {
        "(none)".to_string()
    } else {
        cfg.allowed_tools.join(", ")
    };
    println!();
    println!("  {} {}", ui::accent("✻ status"), ui::dim(&format!("uptime {:.0}s", uptime_secs)));
    println!("    {:<13} {} · {}", "session", session, dir.display());
    println!("    {:<13} {} · {}", "provider", provider, model_label);
    println!("    {:<13} {}", "routes", truncate(&routes, 200));
    println!("    {:<13} {}", "workspace", agent.workspace.display());
    println!(
        "    {:<13} mode={} · require_approval={} · auto_approve={}",
        "permissions",
        cfg.permission_mode,
        if cfg.require_approval { "on" } else { "off" },
        if agent.auto_approve { "on" } else { "off" }
    );
    println!("    {:<13} {}", "allowed_tools", truncate(&allowed, 160));
    println!(
        "    {:<13} auto_build={} · auto_fallback={} · restore_on_unverified={} · auto_compact={}",
        "automation",
        if cfg.auto_build { "on" } else { "off" },
        if cfg.auto_fallback { "on" } else { "off" },
        if cfg.restore_on_unverified { "on" } else { "off" },
        if cfg.auto_compact { "on" } else { "off" }
    );
    match store.latest_task(session) {
        Ok(Some(t)) => {
            let err = t.error.as_deref().filter(|e| !e.trim().is_empty());
            println!(
                "    {:<13} {} · {} · verified={} · {}",
                "latest task",
                t.id,
                t.status,
                t.verified,
                truncate(&t.objective, 70)
            );
            if let Some(e) = err {
                println!("    {:<13} {}", "", ui::dim(&truncate(e, 160)));
            }
        }
        Ok(None) => println!("    {:<13} {}", "latest task", "(none yet in this session)"),
        Err(e) => println!("    {:<13} error: {}", "latest task", e),
    }
    println!();
}

/// Expand `@path` mentions in chat input into attached workspace file contents.
fn expand_file_mentions(workspace: &Path, input: &str) -> String {
    const PER_FILE: usize = 4000;
    const TOTAL: usize = 12000;
    const MAX_FILES: usize = 4;
    let mut attachments = String::new();
    let mut total = 0usize;
    let mut count = 0usize;
    let ws_canon = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    for raw in input.split_whitespace() {
        if count >= MAX_FILES || total >= TOTAL {
            break;
        }
        let mut p = match raw.strip_prefix('@') {
            Some(p) if !p.is_empty() => p,
            _ => continue,
        };
        p = p.trim_matches(|c| c == '"' || c == '\'' || c == ',' || c == ';' || c == ')' || c == ']' || c == '}');
        if p.is_empty() {
            continue;
        }
        let rel = Path::new(p);
        if rel.is_absolute() || p.contains("..") {
            continue;
        }
        let file_name = rel.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        if evo::checkpoint::is_secret_name(&file_name) || tools::is_secret_path(p) {
            continue;
        }
        let full = workspace.join(rel);
        let canon = match std::fs::canonicalize(&full) {
            Ok(c) => c,
            Err(_) => continue,
        };
        if !canon.starts_with(&ws_canon) || !canon.is_file() {
            continue;
        }
        let text = match std::fs::read_to_string(&canon) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let cap = PER_FILE.min(TOTAL - total);
        let clipped = truncate(&text, cap);
        total += clipped.chars().count();
        count += 1;
        attachments.push_str(&format!("\n\n[Attached file: {}]\n```\n{}\n```", p, clipped));
    }
    if attachments.is_empty() {
        input.to_string()
    } else {
        format!("{}{}", input, attachments)
    }
}

async fn make_agent(dir: &Path, cfg: Config, opts: AgentOptions) -> Result<Agent> {
    evo::runtime::build_agent(dir, cfg, opts).await
}

#[tokio::main]
async fn main() {
    ui::init_terminal();
    let cli = Cli::parse();
    let dir = resolve_dir(&cli.dir);
    if let Err(e) = run(cli, &dir).await {
        eprintln!("error: {:#}", e);
        std::process::exit(1);
    }
}

async fn run(cli: Cli, dir: &Path) -> Result<()> {
    match cli.cmd {
        Commands::Init => {
            std::fs::create_dir_all(dir)?;
            let path = dir.join("config.toml");
            if !path.exists() {
                Config::default().save(dir)?;
            }
            let _ = Store::open(&config::db_path(dir))?;
            std::fs::create_dir_all(config::workspace_dir(dir))?;
            std::fs::create_dir_all(config::skills_dir(dir))?;
            println!("initialized EVO in {}", std::fs::canonicalize(dir)?.display());
            println!("config: {}", path.display());
            println!("next: evo config set-key openrouter <key>   (or export OPENROUTER_API_KEY)");
            println!("      evo config set openrouter.mode free    # free models only");
            println!("      evo config set openrouter.mode default # paid + free mix");
            println!("      evo serve                              # web dashboard + API + scheduler on http://127.0.0.1:8787");
        }
        Commands::Config { cmd } => {
            let mut cfg = Config::load(dir)?;
            match cmd {
                ConfigCmd::Show => {
                    println!("# data dir: {}", dir.display());
                    println!("{}", toml::to_string_pretty(&redacted(&cfg))?);
                }
                ConfigCmd::Set { key, value } => {
                    cfg.set_value(&key, &value)?;
                    cfg.save(dir)?;
                    println!("set {} = {}", key, value);
                }
                ConfigCmd::SetKey { provider, key } => {
                    config::set_secret(dir, &provider, &key)?;
                    println!("stored API key for '{}' in {}", provider, dir.join("secrets.toml").display());
                }
            }
        }
        Commands::Provider { cmd } => {
            let mut cfg = Config::load(dir)?;
            match cmd {
                ProviderCmd::List => {
                    println!("active provider: {}", cfg.provider);
                    for name in PROVIDER_NAMES {
                        let p = cfg.provider_cfg(name).unwrap();
                        let key_state = if cfg.api_key(dir, name).is_some() { "key: set" } else if name == "ollama" { "key: not needed" } else { "key: missing" };
                        let mode = if name == "openrouter" { p.model_mode.clone() } else { "-".into() };
                        let model = if p.model.is_empty() { "(auto)".to_string() } else { p.model.clone() };
                        println!("{:<11} {:<14} mode: {:<8} model: {}", name, key_state, mode, model);
                    }
                }
                ProviderCmd::Use { provider } => {
                    if !PROVIDER_NAMES.contains(&provider.as_str()) {
                        bail!("unknown provider '{}'. Valid: {}", provider, PROVIDER_NAMES.join(", "));
                    }
                    cfg.provider = provider.clone();
                    cfg.save(dir)?;
                    println!("active provider set to {}", provider);
                }
                ProviderCmd::Test { provider } => {
                    let name = provider.unwrap_or_else(|| cfg.provider.clone());
                    let route = router::build_route(&cfg, dir, &name).await?;
                    println!("provider: {}", route.provider_name);
                    println!("mode: {}", route.mode);
                    println!("candidate models: {}", route.candidates.join(", "));
                    let health = route.provider.health_check(&route.candidates[0]).await?;
                    println!("health: {}", health);
                }
            }
        }
        Commands::Models { provider, free, tools_only, limit } => {
            let cfg = Config::load(dir)?;
            if provider != "openrouter" {
                let ids = router::fetch_provider_models(&cfg, dir, &provider).await?;
                let current = cfg.model(&provider);
                println!(
                    "{} models for {} (configured: {})",
                    ids.len(),
                    provider,
                    if current.is_empty() { "(auto)" } else { current.as_str() }
                );
                for id in ids.iter().take(limit) {
                    let mark = if *id == current { "  (current)" } else { "" };
                    println!("{}{}", id, mark);
                }
                return Ok(());
            }
            let p = &cfg.openrouter;
            let client = http_client(60)?;
            let mut models = evo::providers::openrouter::fetch_models(&client, &p.base_url).await?;
            models.retain(|m| (!free || m.is_free()) && (!tools_only || m.supports_tools));
            models.sort_by(|a, b| a.id.cmp(&b.id));
            println!("{} models (mode: {})", models.len(), p.model_mode);
            for m in models.iter().take(limit) {
                let price = if m.is_free() {
                    "free".to_string()
                } else {
                    format!("${:.4}/${:.4} per 1M", m.prompt_price * 1_000_000.0, m.completion_price * 1_000_000.0)
                };
                println!(
                    "{:<60} ctx={:<8} tools={:<5} {}",
                    m.id,
                    m.context_length,
                    if m.supports_tools { "yes" } else { "no" },
                    price
                );
            }
            if let Ok(rt) = router::build_route(&cfg, dir, "openrouter").await {
                let chosen = rt.candidates.join(", ");
                println!("\nEVO would try (in order): {}", chosen);
            }
        }
        Commands::Tools => {
            println!("{:<11} {:<12} {:<10} {}", "TOOL", "PERMISSION", "APPROVAL", "DESCRIPTION");
            for d in tools::tool_defs() {
                let perm = match d.permission {
                    tools::Permission::ReadOnly => "read-only",
                    tools::Permission::Write => "write",
                    tools::Permission::Execute => "execute",
                    tools::Permission::External => "external",
                };
                println!(
                    "{:<11} {:<12} {:<10} {}",
                    d.spec.name,
                    perm,
                    if d.destructive { "required" } else { "no" },
                    truncate(&d.spec.description, 90)
                );
            }
        }
        Commands::Run(args) => {
            let objective = args.objective.join(" ");
            if objective.trim().is_empty() {
                bail!("give an objective, e.g. evo run \"list the files in the workspace\"");
            }
            let cfg = apply_overrides(Config::load(dir)?, &args)?;
            let opts = AgentOptions {
                auto_approve: args.yes,
                interactive: !args.yes && !args.json,
                learning: !args.no_learn,
                json_events: args.json,
                quiet: false,
            };
            let mut agent = make_agent(dir, cfg.clone(), opts).await?;
            if !args.json {
                let (models, mode) = route_parts(&cfg, agent.router.as_ref());
                ui::header(&cfg.provider, &mode, &models);
            }
            let started = std::time::Instant::now();
            let task_res = {
                let _esc = evo::cancel::begin();
                agent
                    .run_task(&objective, RunOptions { session_id: args.session, max_steps: args.max_steps })
                    .await
            };
            agent.wait_background().await;
            tools::stop_all_background();
            evo::browser::shutdown().await;
            let task = task_res?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&task)?);
            } else if task.status == "paused" {
                println!();
                println!(
                    "  {} {} {}",
                    ui::warn("⏸"),
                    ui::warn("task paused"),
                    ui::dim(&format!("({:.1}s · {})", started.elapsed().as_secs_f64(), task.id))
                );
                if let Some(e) = &task.error {
                    println!("  {}", ui::dim(e));
                }
                println!();
            } else if task.status == "cancelled" {
                println!();
                println!(
                    "  {} {} {}",
                    ui::warn("⏹"),
                    ui::warn("task cancelled"),
                    ui::dim(&format!("({:.1}s · {})", started.elapsed().as_secs_f64(), task.id))
                );
                if let Some(e) = &task.error {
                    println!("  {}", ui::dim(e));
                }
                println!("  {}", ui::dim(&format!("Resume with 'evo tasks resume {}' or '/continue' in chat.", task.id)));
                println!();
            } else {
                ui::answer(
                    &task.result.clone().unwrap_or_default(),
                    task.verified,
                    started.elapsed().as_secs_f64(),
                    &task.id,
                );
                if let Some(e) = &task.error {
                    println!("  {} {}", ui::warn("⚠"), ui::dim(e));
                    println!();
                }
            }
        }
        Commands::Chat { yes, resume } => {
            let mut cfg = Config::load(dir)?;
            ui::load_history(&dir.join("history.txt"));
            let learning = cfg.learning_enabled;
            let opts = AgentOptions {
                auto_approve: yes,
                interactive: !yes,
                learning,
                json_events: false,
                quiet: false,
            };
            let mut agent = make_agent(dir, cfg.clone(), opts).await?;
            agent.keep_history = true;
            let (models, mode) = route_parts(&cfg, agent.router.as_ref());
            let workspace = std::fs::canonicalize(&agent.workspace)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| agent.workspace.display().to_string())
                .trim_start_matches("\\\\?\\")
                .to_string();
            ui::banner(&cfg.provider, &mode, &models, &workspace);
            let mut session = db::new_id("sess");
            let mut resume_info: Option<(usize, usize, String)> = None;
            if resume {
                let store = Store::open(&config::db_path(dir))?;
                let sessions = store.list_sessions(30)?;
                if sessions.is_empty() {
                    println!("  {}", ui::dim("No saved sessions yet. Starting a new chat."));
                } else if let Some(chosen) = choose_session(&sessions)? {
                    let msgs = store.load_session_messages(&chosen.id)?;
                    let turns = msgs.len();
                    for (objective, answer) in msgs {
                        agent.chat_history.push(Message::user(objective));
                        if !answer.trim().is_empty() {
                            agent.chat_history.push(Message::assistant(answer));
                        }
                    }
                    let (unfinished, notes) = store.load_session_resume_notes(&chosen.id)?;
                    if !notes.is_empty() {
                        agent.chat_history.push(Message::user(format!(
                            "[Prior unfinished attempts in this resumed session]\n{}\n[Use `fs_list` once if you need to check existing files, then proceed directly.]",
                            notes.join("\n")
                        )));
                    }
                    session = chosen.id.clone();
                    resume_info = Some((turns, unfinished, chosen.title.clone()));
                } else {
                    println!("  {}", ui::dim("No session selected. Starting a new chat."));
                }
            }
            ui::chat_header(&session, agent.auto_approve, resume_info.clone());
            let chat_store = Store::open(&config::db_path(dir))?;
            let chat_started = std::time::Instant::now();
            loop {
                let line = match ui::read_chat_input()? {
                    Some(line) => line,
                    None => {
                        println!("  {}", ui::dim("Bye. Session saved."));
                        break;
                    }
                };
                if line.is_empty() {
                    continue;
                }
                if line == "/exit" || line == "/quit" {
                    println!("  {}", ui::dim("Bye. Session saved."));
                    break;
                }
                if line == "/continue" || line == "/retry" {
                    match chat_store.latest_resumable_task(&session)? {
                        Some(t) => {
                            println!(
                                "  {} {} {}",
                                ui::accent("▶"),
                                ui::dim("continuing"),
                                ui::dim(&format!("{} · {}", t.id, truncate(&t.objective, 70)))
                            );
                            println!();
                            let started = std::time::Instant::now();
                            let resume_res = {
                                let _esc = evo::cancel::begin();
                                agent.resume_task(&t.id, None).await
                            };
                            match resume_res {
                                Ok(task) if task.status == "paused" => {
                                    println!();
                                    println!(
                                        "  {} {} {}",
                                        ui::warn("⏸"),
                                        ui::warn("task paused"),
                                        ui::dim(&format!(
                                            "({:.1}s · {})",
                                            started.elapsed().as_secs_f64(),
                                            task.id
                                        ))
                                    );
                                    if let Some(note) = &task.error {
                                        println!("  {}", ui::dim(note));
                                    }
                                    println!();
                                }
                                Ok(task) if task.status == "cancelled" => {
                                    println!();
                                    println!(
                                        "  {} {} {}",
                                        ui::warn("⏹"),
                                        ui::warn("task cancelled"),
                                        ui::dim(&format!(
                                            "({:.1}s · {})",
                                            started.elapsed().as_secs_f64(),
                                            task.id
                                        ))
                                    );
                                    if let Some(note) = &task.error {
                                        println!("  {}", ui::dim(note));
                                    }
                                    println!("  {}", ui::dim("Type /continue to resume this task."));
                                    println!();
                                }
                                Ok(task) => ui::answer(
                                    &task.result.clone().unwrap_or_default(),
                                    task.verified,
                                    started.elapsed().as_secs_f64(),
                                    &task.id,
                                ),
                                Err(e) => {
                                    println!("  {} {} {:#}", ui::err("✘"), ui::err("error"), e);
                                    println!();
                                }
                            }
                        }
                        None => {
                            println!(
                                "  {} {}",
                                ui::warn("⚠"),
                                ui::dim("no paused, failed or cancelled task in this session to continue")
                            );
                        }
                    }
                    continue;
                }
                if line == "/yes" {
                    agent.auto_approve = !agent.auto_approve;
                    println!(
                        "  {} {}",
                        ui::accent("auto-approve"),
                        if agent.auto_approve { ui::ok("on") } else { ui::warn("off") }
                    );
                    continue;
                }
                if line == "/help" {
                    ui::help();
                    continue;
                }
                if line == "/clear" {
                    print!("\x1b[2J\x1b[3J\x1b[H");
                    agent.clear_history();
                    println!("  {}", ui::dim("Cleared conversation history."));
                    let _ = std::io::stdout().flush();
                    continue;
                }
                if line == "/change-provider" {
                    if let Err(e) = change_provider_chat(&mut agent, &mut cfg, dir).await {
                        println!("  {} {:#}", ui::err("✘"), e);
                    }
                    continue;
                }
                if line == "/models" || line.starts_with("/models ") {
                    let arg = line["/models".len()..].trim().to_string();
                    if let Err(e) = models_chat(&mut agent, &mut cfg, dir, &arg).await {
                        println!("  {} {:#}", ui::err("✘"), e);
                    }
                    continue;
                }
                if line == "/effort" || line.starts_with("/effort ") {
                    let arg = line["/effort".len()..].trim().to_string();
                    if let Err(e) = effort_chat(&mut agent, &mut cfg, dir, &arg).await {
                        println!("  {} {:#}", ui::err("✘"), e);
                    }
                    continue;
                }
                if line == "/usage" {
                    if let Err(e) = usage_chat(&mut agent, &mut cfg, dir).await {
                        println!("  {} {:#}", ui::err("✘"), e);
                    }
                    continue;
                }
                if line == "/plan" {
                    match chat_store.latest_task(&session) {
                        Ok(Some(t)) => {
                            let steps = chat_store.list_steps(&t.id).unwrap_or_default();
                            println!();
                            println!(
                                "  {} {} {}",
                                ui::accent("#"),
                                ui::accent("plan"),
                                ui::dim(&format!("task {} · status {}", t.id, t.status))
                            );
                            if steps.is_empty() {
                                println!("    {}", ui::dim("(no plan steps recorded for this task)"));
                            }
                            for s in steps {
                                let mark = match s.status.as_str() {
                                    "completed" => ui::ok("✔"),
                                    "in_progress" => ui::warn("▸"),
                                    "skipped" => ui::dim("–"),
                                    _ => ui::dim("○"),
                                };
                                println!("    {} {} {}", mark, ui::dim(&format!("[{}]", s.status)), s.description);
                            }
                            println!();
                        }
                        Ok(None) => println!("  {} {}", ui::warn("⚠"), ui::dim("no task in this session yet")),
                        Err(e) => println!("  {} {:#}", ui::err("✘"), e),
                    }
                    continue;
                }
                if line == "/diff" {
                    match chat_store.latest_task(&session) {
                        Ok(Some(t)) => {
                            if !evo::checkpoint::exists(dir, &t.id) {
                                println!("  {} {}", ui::warn("⚠"), ui::dim(&format!("no workspace snapshot exists for task {}", t.id)));
                            } else {
                                match evo::checkpoint::diff(dir, &agent.workspace, &t.id) {
                                    Ok(d) if d.trim().is_empty() => println!(
                                        "  {} {}",
                                        ui::accent("diff"),
                                        ui::dim(&format!("no workspace changes relative to the snapshot for task {}", t.id))
                                    ),
                                    Ok(d) => {
                                        println!();
                                        println!("  {} {}", ui::accent("diff"), ui::dim(&format!("task {} (snapshot -> current workspace)", t.id)));
                                        for l in d.lines() {
                                            let styled = if l.starts_with('+') {
                                                ui::ok(l)
                                            } else if l.starts_with('-') {
                                                ui::err(l)
                                            } else if l.starts_with("---") || l.starts_with("+++") {
                                                ui::accent(l)
                                            } else {
                                                ui::dim(l)
                                            };
                                            println!("{}", styled);
                                        }
                                        println!();
                                    }
                                    Err(e) => println!("  {} {:#}", ui::err("✘"), e),
                                }
                            }
                        }
                        Ok(None) => println!("  {} {}", ui::warn("⚠"), ui::dim("no task in this session yet")),
                        Err(e) => println!("  {} {:#}", ui::err("✘"), e),
                    }
                    continue;
                }
                if line == "/undo" {
                    match chat_store.latest_task(&session) {
                        Ok(Some(t)) => {
                            if !evo::checkpoint::exists(dir, &t.id) {
                                println!("  {} {}", ui::warn("⚠"), ui::dim(&format!("no workspace snapshot exists for task {}", t.id)));
                            } else {
                                match evo::checkpoint::restore(dir, &agent.workspace, &t.id) {
                                    Ok(summary) => println!(
                                        "  {} {} {}",
                                        ui::accent("↺"),
                                        ui::ok("workspace restored"),
                                        ui::dim(&format!("task {} · {}", t.id, summary))
                                    ),
                                    Err(e) => println!("  {} {:#}", ui::err("✘"), e),
                                }
                            }
                        }
                        Ok(None) => println!("  {} {}", ui::warn("⚠"), ui::dim("no task in this session yet")),
                        Err(e) => println!("  {} {:#}", ui::err("✘"), e),
                    }
                    continue;
                }
                if line == "/cost" {
                    if let Err(e) = cost_chat(&chat_store) {
                        println!("  {} {:#}", ui::err("✘"), e);
                    }
                    continue;
                }
                if line == "/status" {
                    status_chat(&agent, &cfg, dir, &chat_store, &session, chat_started.elapsed().as_secs_f64());
                    continue;
                }
                if line == "/compact" {
                    let before = agent.chat_history.len();
                    match agent.compact_chat_history().await {
                        Ok(Some((removed, before_chars, after_chars))) => {
                            println!(
                                "  {} {}",
                                ui::accent("✻ compacted"),
                                ui::dim(&format!(
                                    "{} earlier messages summarized ({} total -> {} remaining, {} -> {} chars)",
                                    removed,
                                    before,
                                    agent.chat_history.len(),
                                    before_chars,
                                    after_chars
                                ))
                            );
                        }
                        Ok(None) => println!(
                            "  {} {}",
                            ui::accent("✻"),
                            ui::dim(&format!("chat history is still small ({} messages); nothing to compact yet", before))
                        ),
                        Err(e) => println!("  {} {:#}", ui::err("✘"), e),
                    }
                    continue;
                }
                if line.starts_with('/') {
                    println!("  {} unknown command {} — try /help", ui::warn("⚠"), ui::dim(&line));
                    continue;
                }
                println!();
                let expanded_line = expand_file_mentions(&agent.workspace, &line);
                let started = std::time::Instant::now();
                let run_res = {
                    let _esc = evo::cancel::begin();
                    agent
                        .run_task(&expanded_line, RunOptions { session_id: Some(session.clone()), max_steps: None })
                        .await
                };
                match run_res {
                    Ok(task) => {
                        if task.status == "paused" {
                            println!();
                            println!(
                                "  {} {} {}",
                                ui::warn("⏸"),
                                ui::warn("task paused"),
                                ui::dim(&format!(
                                    "({:.1}s · {})",
                                    started.elapsed().as_secs_f64(),
                                    task.id
                                ))
                            );
                            if let Some(note) = &task.error {
                                println!("  {}", ui::dim(note));
                            }
                            println!("  {}", ui::dim("Type /continue to resume this task."));
                            println!();
                        } else if task.status == "cancelled" {
                            println!();
                            println!(
                                "  {} {} {}",
                                ui::warn("⏹"),
                                ui::warn("task cancelled"),
                                ui::dim(&format!(
                                    "({:.1}s · {})",
                                    started.elapsed().as_secs_f64(),
                                    task.id
                                ))
                            );
                            if let Some(note) = &task.error {
                                println!("  {}", ui::dim(note));
                            }
                            println!("  {}", ui::dim("Type /continue to resume this task."));
                            println!();
                        } else {
                            ui::answer(
                                &task.result.clone().unwrap_or_default(),
                                task.verified,
                                started.elapsed().as_secs_f64(),
                                &task.id,
                            );
                        }
                    }
                    Err(e) => {
                        println!("  {} {} {:#}", ui::err("✘"), ui::err("error"), ui::dim(""));
                        println!("  {}", e);
                        println!();
                    }
                }
            }
            agent.wait_background().await;
            tools::stop_all_background();
            evo::browser::shutdown().await;
        }
        Commands::Tasks { cmd } => {
            let store = Store::open(&config::db_path(dir))?;
            // Recover tasks whose process died while they were running.
            let _ = store.mark_stale_tasks(10);
            match cmd {
                TasksCmd::List { limit } => {
                    let tasks = store.list_tasks(limit)?;
                    if tasks.is_empty() {
                        println!("no tasks yet");
                    }
                    for t in tasks {
                        println!(
                            "{}  {:<10} verified={:<5} {:<28} {}",
                            t.id,
                            t.status,
                            t.verified,
                            t.created_at,
                            truncate(&t.objective, 70)
                        );
                    }
                }
                TasksCmd::Show { id } => show_task(&store, &id)?,
                TasksCmd::Pause { id } => {
                    let t = store.get_task(&id)?.ok_or_else(|| anyhow!("task '{}' not found", id))?;
                    store.set_task_status(&id, "paused")?;
                    println!("task {} was '{}' -> now 'paused' (checked before the next model step)", id, t.status);
                }
                TasksCmd::Cancel { id } => {
                    let t = store.get_task(&id)?.ok_or_else(|| anyhow!("task '{}' not found", id))?;
                    store.set_task_status(&id, "cancelled")?;
                    println!("task {} was '{}' -> now 'cancelled'", id, t.status);
                }
                TasksCmd::Resume { id, yes, json, max_steps, wait } => {
                    if wait {
                        let task = store
                            .get_task(&id)?
                            .ok_or_else(|| anyhow!("task '{}' not found", id))?;
                        if task.status == "completed" {
                            if json {
                                println!("{}", serde_json::to_string_pretty(&task)?);
                            } else {
                                println!("task {} is already completed; nothing to resume", id);
                            }
                            return Ok(());
                        }
                        let ra = task.resume_after.clone().ok_or_else(|| {
                            anyhow!(
                                "task '{}' has no scheduled resume_after time; run without --wait to resume now",
                                id
                            )
                        })?;
                        let due = chrono::DateTime::parse_from_rfc3339(&ra)
                            .map(|d| d.with_timezone(&chrono::Utc))
                            .map_err(|e| anyhow!("invalid resume_after '{}': {}", ra, e))?;
                        let now = chrono::Utc::now();
                        if due > now {
                            let dur = (due - now).to_std().unwrap_or_default();
                            let msg = format!(
                                "task {} is waiting for quota reset at {} (about {}m); sleeping...",
                                id,
                                ra,
                                (dur.as_secs() + 59) / 60
                            );
                            if json {
                                eprintln!("{}", msg);
                            } else {
                                println!("{}", msg);
                            }
                            tokio::time::sleep(dur).await;
                        }
                    }
                    let cfg = Config::load(dir)?;
                    let opts = AgentOptions {
                        auto_approve: yes,
                        interactive: !yes && !json,
                        learning: cfg.learning_enabled,
                        json_events: json,
                        quiet: false,
                    };
                    let mut agent = make_agent(dir, cfg, opts).await?;
                    let task_res = {
                        let _esc = evo::cancel::begin();
                        agent.resume_task(&id, max_steps).await
                    };
                    agent.wait_background().await;
                    tools::stop_all_background();
                    evo::browser::shutdown().await;
                    let task = task_res?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&task)?);
                    } else {
                        println!("\n=== Result (task {}) ===", task.id);
                        println!("status: {} | verified: {}", task.status, task.verified);
                        if let Some(r) = &task.result {
                            println!("{}", r);
                        }
                        if let Some(e) = &task.error {
                            println!("note: {}", e);
                        }
                        if task.status == "cancelled" {
                            println!("resume again with: evo tasks resume {}", task.id);
                        }
                    }
                }
                TasksCmd::Diff { id } => {
                    let task = resolve_task(&store, id.as_deref())?;
                    if !evo::checkpoint::exists(dir, &task.id) {
                        println!("no workspace snapshot exists for task {}", task.id);
                    } else {
                        let d = evo::checkpoint::diff(dir, &config::workspace_dir(dir), &task.id)?;
                        if d.trim().is_empty() {
                            println!("no workspace changes relative to the snapshot for task {}", task.id);
                        } else {
                            println!("{}", d);
                        }
                    }
                }
                TasksCmd::Undo { id } => {
                    let task = resolve_task(&store, id.as_deref())?;
                    let summary = evo::checkpoint::restore(dir, &config::workspace_dir(dir), &task.id)?;
                    println!("restored workspace for task {}: {}", task.id, summary);
                }
            }
        }
        Commands::Memory { cmd } => {
            let store = Store::open(&config::db_path(dir))?;
            match cmd {
                MemoryCmd::Search { query, limit } => {
                    let q = query.join(" ");
                    let cfg = Config::load(dir)?;
                    let st = Arc::new(Mutex::new(store));
                    let r = memory::retrieve_hybrid(&st, &cfg, dir, &q, limit).await?;
                    if r.episodic.is_empty() && r.semantic.is_empty() && r.skills.is_empty() {
                        println!("no memories matched '{}'", q);
                    }
                    if !r.episodic.is_empty() {
                        println!("Episodic ({}):", r.episodic.len());
                        for e in &r.episodic {
                            println!("  {}  {}  {}", e.id, e.created_at, truncate(&e.objective, 70));
                            if !e.lessons.is_empty() {
                                println!("      lessons: {}", truncate(&e.lessons, 160));
                            }
                        }
                    }
                    if !r.semantic.is_empty() {
                        println!("Semantic ({}):", r.semantic.len());
                        for f in &r.semantic {
                            println!("  {}  [{:.2}] {}", f.id, f.confidence, truncate(&f.fact, 120));
                        }
                    }
                    if !r.skills.is_empty() {
                        println!("Skills ({}):", r.skills.len());
                        for s in &r.skills {
                            println!("  {}  v{}  uses={}  {}", s.skill.id, s.skill.current_version, s.skill.uses, truncate(&s.skill.description, 80));
                        }
                    }
                }
                MemoryCmd::List { limit } => {
                    let eps = store.list_episodic(limit)?;
                    let sems = store.list_semantic(limit)?;
                    println!("Episodic ({}):", eps.len());
                    for e in &eps {
                        println!("  {}  {:<9} success={:<5} {}  {}", e.id, e.created_at, e.success, truncate(&e.objective, 60), truncate(&e.lessons, 80));
                    }
                    println!("Semantic ({}):", sems.len());
                    for f in &sems {
                        println!("  {}  [{:.2}] {}  ({})", f.id, f.confidence, truncate(&f.fact, 100), f.provenance);
                    }
                }
                MemoryCmd::Add { kind, content } => {
                    let text = content.join(" ");
                    if text.trim().is_empty() {
                        bail!("give memory content");
                    }
                    match kind.as_str() {
                        "semantic" => {
                            let subject = truncate(&text, 60);
                            let id = store.add_semantic(&subject, &text, 0.9, "user", None)?;
                            println!("added semantic memory {}", id);
                        }
                        "episodic" => {
                            let id = store.add_episodic(None, &text, "", "manual", true, "")?;
                            println!("added episodic memory {}", id);
                        }
                        other => bail!("unknown memory kind '{}' (use semantic or episodic)", other),
                    }
                    let cfg = Config::load(dir)?;
                    let st = Arc::new(Mutex::new(Store::open(&config::db_path(dir))?));
                    if let Ok(n) = evo::vectors::sync_index(&st, &cfg, dir).await {
                        if n > 0 {
                            println!("indexed {} record(s) for vector search", n);
                        }
                    }
                }
                MemoryCmd::Reindex => {
                    let cfg = Config::load(dir)?;
                    let st = Arc::new(Mutex::new(store));
                    match evo::vectors::sync_index(&st, &cfg, dir).await {
                        Ok(n) => {
                            let total: i64 = st
                                .lock()
                                .map(|s| s.conn.query_row("SELECT COUNT(*) FROM embeddings", [], |r| r.get(0)).unwrap_or(0))
                                .unwrap_or(0);
                            println!("indexed {} new record(s); total vectors: {} (store: {})", n, total, cfg.vector_store);
                        }
                        Err(e) => bail!("vector indexing failed: {:#}", e),
                    }
                }
            }
        }
        Commands::Skills { cmd } => {
            let store = Store::open(&config::db_path(dir))?;
            match cmd {
                SkillsCmd::List => {
                    let skills = store.list_skills()?;
                    if skills.is_empty() {
                        println!("no skills yet (skills are created from successful reusable tasks)");
                    }
                    for s in skills {
                        println!(
                            "{}  {:<10} v{:<3} uses={:<3} {}",
                            s.id,
                            s.status,
                            s.current_version,
                            s.uses,
                            truncate(&s.description, 80)
                        );
                    }
                }
                SkillsCmd::Show { id } => {
                    let s = store.get_skill(&id)?.ok_or_else(|| anyhow!("skill '{}' not found", id))?;
                    let spath = config::skill_path(dir, &s.path);
                    println!("id: {} | status: {} | version: {} | uses: {}", s.id, s.status, s.current_version, s.uses);
                    println!("path: {}", spath.display());
                    if let Some(t) = &s.test_result {
                        println!("test: {}", t);
                    }
                    println!("\n{}", std::fs::read_to_string(spath.join("SKILL.md")).unwrap_or_else(|e| format!("(cannot read SKILL.md: {})", e)));
                }
                SkillsCmd::Test { id } => {
                    let s = store.get_skill(&id)?.ok_or_else(|| anyhow!("skill '{}' not found", id))?;
                    let spath = config::skill_path(dir, &s.path);
                    match learning::validate_skill_dir(&spath) {
                        Ok(msg) => {
                            store.set_skill_status(&id, "active", Some(&msg))?;
                            println!("skill {} test {}: {}", id, msg, "-> active");
                        }
                        Err(e) => {
                            store.set_skill_status(&id, "rejected", Some(&e.to_string()))?;
                            println!("skill {} test FAILED: {} -> rejected", id, e);
                        }
                    }
                }
            }
        }
        Commands::Evolution { cmd } => {
            let store = Store::open(&config::db_path(dir))?;
            match cmd {
                EvoCmd::List { limit } => {
                    let props = store.list_proposals(limit)?;
                    if props.is_empty() {
                        println!("no evolution proposals yet");
                    }
                    for p in props {
                        println!(
                            "{}  L{} {:<9} {:<24} {}",
                            p.id,
                            p.level,
                            p.kind,
                            p.status,
                            truncate(&p.title, 70)
                        );
                    }
                }
                EvoCmd::Show { id } => {
                    let p = store.get_proposal(&id)?.ok_or_else(|| anyhow!("proposal '{}' not found", id))?;
                    println!("id: {}", p.id);
                    println!("level: {} | kind: {} | status: {}", p.level, p.kind, p.status);
                    println!("title: {}", p.title);
                    println!("rationale: {}", p.rationale);
                    println!("task: {} | reflection: {}", p.task_id.unwrap_or_default(), p.reflection_id.unwrap_or_default());
                    println!("payload: {}", p.payload);
                    println!("evidence: {}", truncate(&p.evidence, 1200));
                    if p.status == "pending_evaluation" {
                        println!("\nNext: evo eval run --proposal {}   (benchmark gate)", p.id);
                    }
                }
                EvoCmd::Approve { id } => {
                    let p = store.get_proposal(&id)?.ok_or_else(|| anyhow!("proposal '{}' not found", id))?;
                    match (p.level, p.status.as_str()) {
                        (3, "pending_evaluation") | (3, "pending_human_approval") => {
                            bail!(
                                "proposal {} is a Level 3 strategy and needs a benchmark gate. Run: evo eval run --proposal {}",
                                p.id, p.id
                            );
                        }
                        (4, "pending_human_approval") => {
                            let v = store.add_version(Some(&p.id), 4, "runtime", &p.payload)?;
                            store.set_proposal_status(&p.id, "approved")?;
                            println!(
                                "approved Level 4 runtime proposal {} (runtime version {}). Runtime source changes are never auto-applied; implement and review them manually.",
                                p.id, v
                            );
                        }
                        _ => bail!(
                            "proposal {} (level {}, status '{}') cannot be approved in this state",
                            p.id,
                            p.level,
                            p.status
                        ),
                    }
                }
                EvoCmd::Reject { id } => {
                    let p = store.get_proposal(&id)?.ok_or_else(|| anyhow!("proposal '{}' not found", id))?;
                    if !p.status.starts_with("pending") {
                        bail!("proposal {} is '{}' and cannot be rejected", p.id, p.status);
                    }
                    store.set_proposal_status(&id, "rejected")?;
                    println!("rejected proposal {}", id);
                }
                EvoCmd::Rollback { kind } => {
                    let msg = store.rollback_kind(&kind)?;
                    println!("{}", msg);
                }
            }
        }
        Commands::Eval { cmd } => {
            let store = Store::open(&config::db_path(dir))?;
            match cmd {
                EvalCmd::Run { proposal, limit } => {
                    let cfg = Config::load(dir)?;
                    let opts = AgentOptions {
                        auto_approve: true,
                        interactive: false,
                        learning: false,
                        json_events: false,
                        quiet: true,
                    };
                    let mut agent = make_agent(dir, cfg, opts).await?;
                    let prop = match proposal.as_deref() {
                        Some(id) => Some(store.get_proposal(id)?.ok_or_else(|| anyhow!("proposal '{}' not found", id))?),
                        None => None,
                    };
                    println!("running benchmark suite (isolated workspaces under {})...", dir.join("eval").display());
                    let rec_res = eval::run_suite(&mut agent, prop.as_ref(), limit).await;
                    evo::browser::shutdown().await;
                    let rec = rec_res?;
                    println!("evaluation {}", rec.id);
                    println!("  baseline score:  {:.2}", rec.baseline_score);
                    println!("  candidate score: {:.2}", rec.candidate_score);
                    println!("  regression rate: {:.2}", rec.regression_rate);
                    println!("  passed: {}", rec.passed);
                    println!("  metrics: {}", rec.metrics);
                    let full_suite = serde_json::from_str::<serde_json::Value>(&rec.metrics)
                        .ok()
                        .and_then(|v| v.get("full_suite").and_then(|x| x.as_bool()))
                        .unwrap_or(false);
                    if !full_suite {
                        println!("  note: partial suite (--limit). A proposal is promoted or rejected only on the full suite.");
                    }
                    if let Some(p) = prop {
                        if full_suite {
                            println!(
                                "  proposal {} -> {}",
                                p.id,
                                if rec.passed { "promoted (strategy version active)" } else { "rejected" }
                            );
                        } else {
                            println!("  proposal {} -> pending (partial suite)", p.id);
                        }
                    }
                }
                EvalCmd::List { limit } => {
                    let evals = store.list_evaluations(limit)?;
                    if evals.is_empty() {
                        println!("no evaluations yet");
                    }
                    for e in evals {
                        println!(
                            "{}  {}  base={:.2} cand={:.2} reg={:.2} passed={}  {}",
                            e.id,
                            e.created_at,
                            e.baseline_score,
                            e.candidate_score,
                            e.regression_rate,
                            e.passed,
                            truncate(&e.candidate, 60)
                        );
                    }
                }
            }
        }
        Commands::Status => {
            let cfg = Config::load(dir)?;
            let store = Store::open(&config::db_path(dir))?;
            let count = |sql: &str| -> i64 { store.conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
            println!("data dir: {}", std::fs::canonicalize(dir).map(|p| p.display().to_string()).unwrap_or_else(|_| format!("{} (not initialized; run `evo init`)", dir.display())));
            println!("provider: {} | model: {}", cfg.provider, if cfg.model(&cfg.provider).is_empty() { "(auto)".into() } else { cfg.model(&cfg.provider) });
            if cfg.provider == "openrouter" {
                println!("openrouter mode: {} ({})", cfg.openrouter.model_mode, if cfg.openrouter.model_mode == "free" { "free models only" } else { "paid + free mixed pool" });
            }
            println!("tasks: {}", count("SELECT COUNT(*) FROM tasks"));
            println!("episodic memories: {}", count("SELECT COUNT(*) FROM episodic_memories"));
            println!("semantic memories: {}", count("SELECT COUNT(*) FROM semantic_memories"));
            println!("skills: {} (active: {})", count("SELECT COUNT(*) FROM skills"), count("SELECT COUNT(*) FROM skills WHERE status='active'"));
            println!("proposals: {} (pending: {})", count("SELECT COUNT(*) FROM evolution_proposals"), count("SELECT COUNT(*) FROM evolution_proposals WHERE status LIKE 'pending%'"));
            println!("evaluations: {}", count("SELECT COUNT(*) FROM evaluations"));
            println!("active strategy versions: {}", count("SELECT COUNT(*) FROM evolution_versions WHERE kind='strategy' AND active=1"));
            println!(
                "sandbox: {} | vector store: {} | embedding: {}",
                cfg.sandbox,
                cfg.vector_store,
                if cfg.embedding_provider.trim().is_empty() { "local" } else { cfg.embedding_provider.as_str() }
            );
            println!(
                "postgres mirror: {} | mcp servers: {} | schedules: {}",
                if cfg.postgres_url.trim().is_empty() { "off" } else { "on" },
                cfg.mcp_servers.iter().filter(|m| m.enabled).count(),
                count("SELECT COUNT(*) FROM schedules")
            );
            println!("vectors indexed: {}", count("SELECT COUNT(*) FROM embeddings"));
        }
        Commands::Audit { limit } => {
            let store = Store::open(&config::db_path(dir))?;
            for (task, action, detail, allowed, at) in store.list_audit(limit)? {
                println!("{}  {:<22} allowed={:<5} task={}  {}", at, action, allowed, task, truncate(&detail, 80));
            }
        }
        Commands::Serve { port, host } => {
            evo::server::serve(dir.to_path_buf(), port, host).await?;
        }
        Commands::Tool { name, args } => {
            let cfg = Config::load(dir)?;
            let ws = config::workspace_dir(dir);
            std::fs::create_dir_all(&ws)?;
            let parsed: serde_json::Value =
                serde_json::from_str(&args).map_err(|e| anyhow!("invalid JSON arguments: {}", e))?;
            let policy = tools::check_policy(&cfg, &name);
            if !policy.allowed {
                bail!("tool '{}' is disabled by policy: {}", name, policy.reason);
            }
            let ctx = tools::ToolContext {
                workspace: ws,
                timeout: std::time::Duration::from_secs(cfg.tool_timeout_seconds),
                max_output_chars: 8000,
                sandbox: tools::Sandbox::from_config(&cfg),
                browser_timeout: std::time::Duration::from_secs(cfg.browser_timeout_seconds),
                outside_read_approved: false,
            };
            let r = tools::execute(&name, &parsed, &ctx).await;
            evo::browser::shutdown().await;
            println!("success: {}\n{}", r.success, r.output);
            if !r.success {
                bail!("tool '{}' failed", name);
            }
        }
        Commands::Sandbox { cmd } => match cmd {
            SandboxCmd::Test => {
                let cfg = Config::load(dir)?;
                let ws = config::workspace_dir(dir);
                std::fs::create_dir_all(&ws)?;
                let ctx = tools::ToolContext {
                    workspace: ws,
                    timeout: std::time::Duration::from_secs(cfg.tool_timeout_seconds),
                    max_output_chars: 4000,
                    sandbox: tools::Sandbox::from_config(&cfg),
                    browser_timeout: std::time::Duration::from_secs(cfg.browser_timeout_seconds),
                    outside_read_approved: false,
                };
                println!("sandbox mode: {}", cfg.sandbox);
                let r1 = tools::execute("shell", &serde_json::json!({"command": "echo hello-from-sandbox"}), &ctx).await;
                println!("shell: success={}\n{}", r1.success, r1.output);
                let r2 = tools::execute(
                    "python",
                    &serde_json::json!({"code": "import os, sys; print('python', sys.version.split()[0], 'cwd', os.getcwd())"}),
                    &ctx,
                )
                .await;
                println!("python: success={}\n{}", r2.success, r2.output);
                if !r1.success || !r2.success {
                    bail!("sandbox test failed");
                }
                println!("sandbox test passed");
            }
        },
        Commands::Mcp { cmd } => {
            let mut cfg = Config::load(dir)?;
            match cmd {
                McpCmd::Add { name, command, args } => {
                    if name.trim().is_empty() || command.trim().is_empty() {
                        bail!("give a server name and a command");
                    }
                    cfg.mcp_servers.retain(|s| s.name != name);
                    cfg.mcp_servers.push(config::McpServerConfig {
                        name: name.clone(),
                        command,
                        args,
                        env: std::collections::HashMap::new(),
                        enabled: true,
                    });
                    cfg.save(dir)?;
                    println!("added MCP server '{}' to {}", name, dir.join("config.toml").display());
                    println!("check it with: evo mcp list");
                }
                McpCmd::Remove { name } => {
                    let before = cfg.mcp_servers.len();
                    cfg.mcp_servers.retain(|s| s.name != name);
                    if cfg.mcp_servers.len() == before {
                        bail!("MCP server '{}' not found", name);
                    }
                    cfg.save(dir)?;
                    println!("removed MCP server '{}'", name);
                }
                McpCmd::List => {
                    let mgr = evo::mcp::McpManager::connect_all(&cfg).await;
                    if mgr.server_names().is_empty() {
                        println!("no MCP servers connected. Add one with: evo mcp add <name> <command> [args...]");
                    } else {
                        println!("connected MCP servers: {}", mgr.server_names().join(", "));
                    }
                    if mgr.tool_list().is_empty() {
                        println!("no MCP tools available");
                    }
                    for t in mgr.tool_list() {
                        println!("{:<40} server={:<12} {}", t.full_name, t.server, truncate(&t.description, 80));
                    }
                    println!("MCP tool calls follow the normal approval policy (use --yes with run/chat to auto-approve).");
                }
                McpCmd::Call { tool, args } => {
                    let mgr = evo::mcp::McpManager::connect_all(&cfg).await;
                    let parsed: serde_json::Value =
                        serde_json::from_str(&args).map_err(|e| anyhow!("invalid JSON arguments: {}", e))?;
                    let (out, ok) = mgr.call(&tool, parsed).await?;
                    println!("success: {}\n{}", ok, out);
                    if !ok {
                        bail!("MCP tool reported an error");
                    }
                }
            }
        }
        Commands::Schedule { cmd } => {
            let store = Store::open(&config::db_path(dir))?;
            let cfg = Config::load(dir)?;
            match cmd {
                ScheduleCmd::List => {
                    let list = store.list_schedules()?;
                    if list.is_empty() {
                        println!("no schedules yet (add one with: evo schedule add --every 1h \"check the workspace\")");
                    }
                    for s in list {
                        println!(
                            "{}  {:<7} {:<8} {:<5} {:<14} spec={:<16} last={} next={}  {}",
                            s.id,
                            if s.enabled { "enabled" } else { "paused" },
                            s.kind,
                            if s.auto_approve { "auto" } else { "ask" },
                            s.name,
                            s.spec,
                            s.last_run.clone().unwrap_or_else(|| "-".into()),
                            s.next_run.clone().unwrap_or_else(|| "-".into()),
                            truncate(&s.objective, 50)
                        );
                    }
                }
                ScheduleCmd::Add { name, every, cron, yes, objective } => {
                    let objective = objective.join(" ");
                    if objective.trim().is_empty() {
                        bail!("give an objective, e.g. evo schedule add --every 1h \"tidy the workspace\"");
                    }
                    let (kind, spec) = match (every, cron) {
                        (Some(e), None) => ("interval", e),
                        (None, Some(c)) => ("cron", c),
                        _ => bail!("give exactly one of --every <interval> or --cron \"<5-field cron>\""),
                    };
                    let now = Local::now();
                    let next = sched::compute_next(kind, &spec, now)?
                        .ok_or_else(|| anyhow!("no next run time for this cron expression"))?;
                    let name = name.unwrap_or_else(|| truncate(&objective, 50));
                    let rec = store.add_schedule(&name, &objective, kind, &spec, yes, Some(&next.to_rfc3339()))?;
                    println!("added schedule {} ({})", rec.id, rec.name);
                    println!("  kind: {} | spec: {} | auto_approve: {}", rec.kind, rec.spec, rec.auto_approve);
                    println!("  next run: {}", next.to_rfc3339());
                    println!("schedules run while `evo serve` or `evo schedule start` is running");
                }
                ScheduleCmd::Remove { id } => {
                    if store.delete_schedule(&id)? {
                        println!("removed schedule {}", id);
                    } else {
                        bail!("schedule '{}' not found", id);
                    }
                }
                ScheduleCmd::Enable { id } => {
                    let s = store.get_schedule(&id)?.ok_or_else(|| anyhow!("schedule '{}' not found", id))?;
                    store.set_schedule_enabled(&id, true)?;
                    if let Ok(Some(next)) = sched::compute_next(&s.kind, &s.spec, Local::now()) {
                        store.record_schedule_run(&id, s.last_run.as_deref().unwrap_or(""), Some(&next.to_rfc3339()))?;
                    }
                    println!("enabled schedule {}", id);
                }
                ScheduleCmd::Disable { id } => {
                    store.set_schedule_enabled(&id, false)?;
                    println!("disabled schedule {}", id);
                }
                ScheduleCmd::Run { id } => {
                    let s = store.get_schedule(&id)?.ok_or_else(|| anyhow!("schedule '{}' not found", id))?;
                    let opts = AgentOptions {
                        auto_approve: s.auto_approve,
                        interactive: false,
                        learning: cfg.learning_enabled,
                        json_events: false,
                        quiet: false,
                    };
                    let mut agent = make_agent(dir, cfg, opts).await?;
                    let task = agent
                        .run_task(&s.objective, RunOptions { session_id: Some(format!("sched:{}", s.id)), max_steps: None })
                        .await?;
                    println!("schedule {} ran task {} -> status {}, verified {}", s.id, task.id, task.status, task.verified);
                    if let Some(r) = task.result {
                        println!("{}", r);
                    }
                }
                ScheduleCmd::Start => {
                    println!("scheduler running (Ctrl+C to stop). next due times:");
                    for s in store.list_schedules()? {
                        println!("  {} next={}", s.id, s.next_run.clone().unwrap_or_else(|| "-".into()));
                    }
                    let store = Arc::new(Mutex::new(store));
                    sched::run_loop(dir.to_path_buf(), cfg, store, None).await;
                }
            }
        }
        Commands::Db { cmd } => match cmd {
            DbCmd::Sync => {
                let cfg = Config::load(dir)?;
                if cfg.postgres_url.trim().is_empty() {
                    bail!("set postgres_url first: evo config set postgres_url postgres://user:pass@localhost:5432/evo");
                }
                let store = Arc::new(Mutex::new(Store::open(&config::db_path(dir))?));
                let url = cfg.postgres_url.clone();
                let rep = tokio::task::spawn_blocking(move || {
                    let g = store.lock().map_err(|_| anyhow!("store lock poisoned"))?;
                    evo::pg::sync_from_store(&g, &url)
                })
                .await
                .map_err(|e| anyhow!("sync task failed: {}", e))??;
                println!("synced {} rows from {} tables to PostgreSQL (table evo_records)", rep.rows, rep.tables);
            }
        },
    }
    Ok(())
}

fn show_task(store: &Store, id: &str) -> Result<()> {
    let t = store.get_task(id)?.ok_or_else(|| anyhow!("task '{}' not found", id))?;
    println!("task: {}", t.id);
    println!("session: {}", t.session_id);
    println!("objective: {}", t.objective);
    println!("status: {} | verified: {} | learning: {}", t.status, t.verified, t.learning_status);
    println!("steps: {}/{} | created: {} | updated: {}", t.current_step, t.max_steps, t.created_at, t.updated_at);
    if let Some(e) = &t.error {
        println!("error/note: {}", e);
    }
    if let Some(r) = &t.result {
        println!("\nresult:\n{}", truncate(r, 2000));
    }
    let steps = store.list_steps(id)?;
    if !steps.is_empty() {
        println!("\nplan:");
        for s in steps {
            println!("  {}. [{}] {}", s.idx + 1, s.status, s.description);
        }
    }
    let calls = store.list_tool_calls(id)?;
    if !calls.is_empty() {
        println!("\ntool calls:");
        for c in calls {
            println!("  {:<10} success={:<5} {}ms  args={}", c.tool, c.success, c.duration_ms, truncate(&c.arguments, 80));
        }
    }
    if let Some(r) = store.get_reflection_by_task(id)? {
        println!("\nreflection:");
        println!("  success={} verified={} reusable={}", r.success, r.verified, r.reusable_experience);
        for o in &r.observations {
            println!("  observation: {}", o);
        }
        for f in &r.failure_patterns {
            println!("  failure: {}", f);
        }
        for c in &r.improvement_candidates {
            println!("  candidate: {}", c);
        }
        for f in &r.semantic_facts {
            println!("  fact: {}", f);
        }
    }
    let all = store.list_proposals(200)?;
    let mine: Vec<_> = all.into_iter().filter(|p| p.task_id.as_deref() == Some(id)).collect();
    if !mine.is_empty() {
        println!("\nproposals:");
        for p in mine {
            println!("  {} L{} {:<9} {:<24} {}", p.id, p.level, p.kind, p.status, p.title);
        }
    }
    Ok(())
}
