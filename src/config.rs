use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    /// Environment variable that holds the API key.
    pub api_key_env: String,
    /// Optional inline key. Prefer `evo config set-key` (stored in secrets.toml) or env vars.
    pub api_key: Option<String>,
    pub base_url: String,
    pub model: String,
    /// OpenRouter only: "free" = zero-price models only, "default" = paid + free mixed pool.
    pub model_mode: String,
    pub free_preferred: Vec<String>,
    pub default_preferred: Vec<String>,
    pub referer: String,
    pub title: String,
    pub timeout_seconds: u64,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            api_key_env: String::new(),
            api_key: None,
            base_url: String::new(),
            model: String::new(),
            model_mode: "free".into(),
            free_preferred: vec![],
            default_preferred: vec![],
            referer: String::new(),
            title: "EVO".into(),
            timeout_seconds: 120,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub enabled: bool,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self { name: String::new(), command: String::new(), args: vec![], env: HashMap::new(), enabled: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub provider: String,
    /// Thinking effort level (minimal, low, medium, high, xhigh, max). Empty = model default.
    pub effort: String,
    pub temperature: f32,
    pub max_steps: u32,
    pub task_timeout_seconds: u64,
    pub tool_timeout_seconds: u64,
    pub max_context_chars: usize,
    /// Summarize older conversation history when the context gets full (auto-compaction).
    pub auto_compact: bool,
    /// Ask before destructive or external tools run.
    pub require_approval: bool,
    /// Permission mode: "ask" (default), "read-only", "workspace-write" or "full-auto".
    pub permission_mode: String,
    /// Tool names the user approved with "always" (persisted across sessions).
    pub allowed_tools: Vec<String>,
    /// Automatically route to other configured providers when the active one is rate-limited.
    pub auto_fallback: bool,
    /// Run detected build/typecheck/test commands after file edits and feed failures back.
    pub auto_build: bool,
    /// Restore the workspace snapshot when verification rejects a completion.
    pub restore_on_unverified: bool,
    pub allow_shell: bool,
    pub allow_write: bool,
    pub allow_python: bool,
    pub allow_http: bool,
    pub learning_enabled: bool,
    pub memory_top_k: usize,
    pub fallback_providers: Vec<String>,
    /// Let the agent start worker agents with a smaller step budget and an isolated workspace.
    pub allow_subagents: bool,
    /// Tool sandbox: "local" (host process) or "docker" (container, workspace mounted at /workspace).
    pub sandbox: String,
    pub sandbox_image: String,
    /// Docker network for sandboxed tools: "none" or "bridge".
    pub sandbox_network: String,
    pub allow_browser: bool,
    pub browser_timeout_seconds: u64,
    /// Let the agent interact with apps on the user's device (Windows desktop tools).
    pub allow_desktop: bool,
    /// Vector memory backend: "local" (SQLite) or "qdrant".
    pub vector_store: String,
    /// "" = local hashing embedder; or an OpenAI-compatible provider name (openai, ollama, ...).
    pub embedding_provider: String,
    pub embedding_model: String,
    pub embedding_dim: usize,
    pub qdrant_url: String,
    pub qdrant_collection: String,
    /// Optional PostgreSQL URL. When set, all records are mirrored to Postgres.
    pub postgres_url: String,
    pub mcp_servers: Vec<McpServerConfig>,
    /// Web dashboard login token. Empty = no auth (use only on localhost).
    pub web_token: String,
    pub openrouter: ProviderConfig,
    pub openai: ProviderConfig,
    pub anthropic: ProviderConfig,
    pub gemini: ProviderConfig,
    pub groq: ProviderConfig,
    pub ollama: ProviderConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            provider: "openrouter".into(),
            effort: String::new(),
            temperature: 0.2,
            max_steps: 30,
            task_timeout_seconds: 900,
            tool_timeout_seconds: 60,
            max_context_chars: 60_000,
            auto_compact: true,
            require_approval: true,
            permission_mode: "ask".into(),
            allowed_tools: vec![],
            auto_fallback: true,
            auto_build: true,
            restore_on_unverified: false,
            allow_shell: true,
            allow_write: true,
            allow_python: true,
            allow_http: true,
            learning_enabled: true,
            memory_top_k: 5,
            fallback_providers: vec![],
            allow_subagents: true,
            sandbox: "local".into(),
            sandbox_image: "python:3.12-alpine".into(),
            sandbox_network: "none".into(),
            allow_browser: true,
            browser_timeout_seconds: 30,
            allow_desktop: true,
            vector_store: "local".into(),
            embedding_provider: String::new(),
            embedding_model: "text-embedding-3-small".into(),
            embedding_dim: 256,
            qdrant_url: "http://localhost:6333".into(),
            qdrant_collection: "evo_memory".into(),
            postgres_url: String::new(),
            mcp_servers: vec![],
            web_token: String::new(),
            openrouter: ProviderConfig {
                api_key_env: "OPENROUTER_API_KEY".into(),
                api_key: None,
                base_url: "https://openrouter.ai/api/v1".into(),
                model: String::new(),
                model_mode: "free".into(),
                free_preferred: vec![
                    "deepseek/deepseek-r1:free".into(),
                    "deepseek/deepseek-chat-v3-0324:free".into(),
                    "meta-llama/llama-3.3-70b-instruct:free".into(),
                    "qwen/qwen-2.5-72b-instruct:free".into(),
                    "google/gemma-3-27b-it:free".into(),
                ],
                default_preferred: vec![
                    "openai/gpt-4o-mini".into(),
                    "anthropic/claude-3.5-haiku".into(),
                    "google/gemini-2.0-flash-001".into(),
                    "deepseek/deepseek-chat-v3-0324:free".into(),
                    "meta-llama/llama-3.3-70b-instruct:free".into(),
                ],
                referer: String::new(),
                title: "EVO Agent".into(),
                timeout_seconds: 120,
            },
            openai: ProviderConfig {
                api_key_env: "OPENAI_API_KEY".into(),
                base_url: "https://api.openai.com/v1".into(),
                model: "gpt-4o-mini".into(),
                model_mode: "default".into(),
                timeout_seconds: 120,
                ..Default::default()
            },
            anthropic: ProviderConfig {
                api_key_env: "ANTHROPIC_API_KEY".into(),
                base_url: "https://api.anthropic.com".into(),
                model: "claude-3-5-haiku-latest".into(),
                model_mode: "default".into(),
                timeout_seconds: 120,
                ..Default::default()
            },
            gemini: ProviderConfig {
                api_key_env: "GEMINI_API_KEY".into(),
                base_url: "https://generativelanguage.googleapis.com".into(),
                model: "gemini-3.8-flash".into(),
                model_mode: "default".into(),
                timeout_seconds: 120,
                ..Default::default()
            },
            groq: ProviderConfig {
                api_key_env: "GROQ_API_KEY".into(),
                base_url: "https://api.groq.com/openai/v1".into(),
                model: "openai/gpt-oss-120b".into(),
                model_mode: "default".into(),
                timeout_seconds: 120,
                ..Default::default()
            },
            ollama: ProviderConfig {
                api_key_env: "OLLAMA_API_KEY".into(),
                base_url: "http://localhost:11434/v1".into(),
                model: "llama3.1".into(),
                model_mode: "default".into(),
                timeout_seconds: 300,
                ..Default::default()
            },
        }
    }
}

pub const PROVIDER_NAMES: [&str; 6] = ["openrouter", "openai", "anthropic", "gemini", "groq", "ollama"];


impl Config {
    pub fn load(dir: &Path) -> Result<Config> {
        let path = dir.join("config.toml");
        if !path.exists() {
            return Ok(Config::default());
        }
        let raw = std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        let cfg: Config = toml::from_str(&raw).with_context(|| format!("parse {}", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("config.toml");
        std::fs::write(&path, toml::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        if !PROVIDER_NAMES.contains(&self.provider.as_str()) {
            bail!("unknown provider '{}'. Valid: {}", self.provider, PROVIDER_NAMES.join(", "));
        }
        Ok(())
    }

    pub fn provider_cfg(&self, name: &str) -> Option<&ProviderConfig> {
        match name {
            "openrouter" => Some(&self.openrouter),
            "openai" => Some(&self.openai),
            "anthropic" => Some(&self.anthropic),
            "gemini" => Some(&self.gemini),
            "groq" => Some(&self.groq),
            "ollama" => Some(&self.ollama),
            _ => None,
        }
    }

    pub fn provider_cfg_mut(&mut self, name: &str) -> Option<&mut ProviderConfig> {
        match name {
            "openrouter" => Some(&mut self.openrouter),
            "openai" => Some(&mut self.openai),
            "anthropic" => Some(&mut self.anthropic),
            "gemini" => Some(&mut self.gemini),
            "groq" => Some(&mut self.groq),
            "ollama" => Some(&mut self.ollama),
            _ => None,
        }
    }

    /// Resolve the API key for a provider: env var > secrets.toml > inline config value.
    pub fn api_key(&self, dir: &Path, provider: &str) -> Option<String> {
        let cfg = self.provider_cfg(provider)?;
        let env_name = if cfg.api_key_env.is_empty() {
            format!("{}_API_KEY", provider.to_uppercase())
        } else {
            cfg.api_key_env.clone()
        };
        if let Ok(v) = std::env::var(&env_name) {
            if !v.trim().is_empty() {
                return Some(v.trim().to_string());
            }
        }
        let mut candidates = vec![dir.to_path_buf()];
        if let Ok(home) = std::env::var("EVO_HOME") {
            let p = PathBuf::from(home);
            if !p.as_os_str().is_empty() && p != dir {
                candidates.push(p);
            }
        }
        if let Ok(profile) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
            let p = PathBuf::from(profile).join(".evo");
            if p != dir && !candidates.contains(&p) {
                candidates.push(p);
            }
        }
        for d in candidates {
            if let Ok(secrets) = load_secrets(&d) {
                if let Some(v) = secrets.keys.get(provider) {
                    if !v.trim().is_empty() {
                        return Some(v.trim().to_string());
                    }
                }
            }
        }
        cfg.api_key.clone().filter(|k| !k.trim().is_empty())
    }

    pub fn model(&self, provider: &str) -> String {
        self.provider_cfg(provider).map(|c| c.model.clone()).unwrap_or_default()
    }

    pub fn set_value(&mut self, key: &str, value: &str) -> Result<()> {
        let key = key.trim();
        let (scope, field) = match key.split_once('.') {
            Some((a, b)) => (Some(a), b),
            None => (None, key),
        };
        if let Some(scope) = scope {
            let pcfg = self
                .provider_cfg_mut(scope)
                .ok_or_else(|| anyhow!("unknown provider scope '{}'", scope))?;
            match field {
                "model" => pcfg.model = value.to_string(),
                "mode" | "model_mode" => {
                    if !matches!(value, "free" | "default") {
                        bail!("value for {}.mode must be 'free' or 'default'", scope);
                    }
                    pcfg.model_mode = value.to_string();
                }
                "base_url" => pcfg.base_url = value.to_string(),
                "api_key_env" => pcfg.api_key_env = value.to_string(),
                "timeout_seconds" => pcfg.timeout_seconds = parse_num(value)?,
                "referer" => pcfg.referer = value.to_string(),
                "title" => pcfg.title = value.to_string(),
                other => bail!("unknown key '{}.{}'", scope, other),
            }
            return Ok(());
        }
        match field {
            "provider" | "model" => {
                if field == "provider" {
                    if !PROVIDER_NAMES.contains(&value) {
                        bail!("unknown provider '{}'. Valid: {}", value, PROVIDER_NAMES.join(", "));
                    }
                    self.provider = value.to_string();
                } else {
                    let p = self.provider.clone();
                    if let Some(pcfg) = self.provider_cfg_mut(&p) {
                        pcfg.model = value.to_string();
                    }
                }
            }
            "effort" => {
                let v = value.trim().to_lowercase();
                if matches!(v.as_str(), "" | "default" | "auto" | "off" | "reset" | "none") {
                    self.effort.clear();
                } else if crate::effort::LEVELS.contains(&v.as_str()) {
                    self.effort = v;
                } else {
                    bail!(
                        "effort must be one of: {} (or 'default')",
                        crate::effort::LEVELS.join(", ")
                    );
                }
            }
            "temperature" => self.temperature = parse_num(value)?,
            "max_steps" => self.max_steps = parse_num(value)?,
            "task_timeout_seconds" => self.task_timeout_seconds = parse_num(value)?,
            "tool_timeout_seconds" => self.tool_timeout_seconds = parse_num(value)?,
            "max_context_chars" => self.max_context_chars = parse_num(value)?,
            "auto_compact" => self.auto_compact = parse_bool(value)?,
            "memory_top_k" => self.memory_top_k = parse_num(value)?,
            "require_approval" => self.require_approval = parse_bool(value)?,
            "permission_mode" => {
                let v = value.trim().to_lowercase();
                if !matches!(v.as_str(), "ask" | "read-only" | "readonly" | "workspace-write" | "workspace_write" | "full-auto" | "full_auto" | "auto") {
                    bail!("permission_mode must be one of: ask, read-only, workspace-write, full-auto");
                }
                self.permission_mode = match v.as_str() {
                    "readonly" => "read-only".into(),
                    "workspace_write" => "workspace-write".into(),
                    "full_auto" | "auto" => "full-auto".into(),
                    other => other.to_string(),
                };
            }
            "allowed_tools" => {
                let v = value.trim();
                self.allowed_tools = if v.is_empty() || v.eq_ignore_ascii_case("none") {
                    vec![]
                } else {
                    v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
                };
            }
            "auto_fallback" => self.auto_fallback = parse_bool(value)?,
            "auto_build" => self.auto_build = parse_bool(value)?,
            "restore_on_unverified" => self.restore_on_unverified = parse_bool(value)?,
            "allow_shell" => self.allow_shell = parse_bool(value)?,
            "allow_write" => self.allow_write = parse_bool(value)?,
            "allow_python" => self.allow_python = parse_bool(value)?,
            "allow_http" => self.allow_http = parse_bool(value)?,
            "learning_enabled" => self.learning_enabled = parse_bool(value)?,
            "allow_subagents" => self.allow_subagents = parse_bool(value)?,
            "allow_browser" => self.allow_browser = parse_bool(value)?,
            "browser_timeout_seconds" => self.browser_timeout_seconds = parse_num(value)?,
            "allow_desktop" => self.allow_desktop = parse_bool(value)?,
            "sandbox" => {
                if !matches!(value, "local" | "docker") {
                    bail!("value for sandbox must be 'local' or 'docker'");
                }
                self.sandbox = value.to_string();
            }
            "sandbox_image" => self.sandbox_image = value.to_string(),
            "sandbox_network" => {
                if !matches!(value, "none" | "bridge") {
                    bail!("value for sandbox_network must be 'none' or 'bridge'");
                }
                self.sandbox_network = value.to_string();
            }
            "vector_store" => {
                if !matches!(value, "local" | "qdrant") {
                    bail!("value for vector_store must be 'local' or 'qdrant'");
                }
                self.vector_store = value.to_string();
            }
            "embedding_provider" => self.embedding_provider = value.to_string(),
            "embedding_model" => self.embedding_model = value.to_string(),
            "embedding_dim" => self.embedding_dim = parse_num(value)?,
            "qdrant_url" => self.qdrant_url = value.to_string(),
            "qdrant_collection" => self.qdrant_collection = value.to_string(),
            "postgres_url" => self.postgres_url = value.to_string(),
            "web_token" => self.web_token = value.to_string(),
            other => bail!("unknown config key '{}'", other),
        }
        Ok(())
    }
}

fn parse_num<T: std::str::FromStr>(value: &str) -> Result<T> {
    value.parse::<T>().map_err(|_| anyhow!("invalid number '{}'", value))
}

fn parse_bool(value: &str) -> Result<bool> {
    match value.to_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => bail!("invalid boolean '{}'", value),
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Secrets {
    #[serde(flatten)]
    pub keys: HashMap<String, String>,
}

pub fn load_secrets(dir: &Path) -> Result<Secrets> {
    let path = dir.join("secrets.toml");
    if !path.exists() {
        return Ok(Secrets::default());
    }
    let raw = std::fs::read_to_string(&path)?;
    Ok(toml::from_str(&raw)?)
}

pub fn set_secret(dir: &Path, provider: &str, key: &str) -> Result<()> {
    if !PROVIDER_NAMES.contains(&provider) {
        bail!("unknown provider '{}'. Valid: {}", provider, PROVIDER_NAMES.join(", "));
    }
    std::fs::create_dir_all(dir)?;
    let mut secrets = load_secrets(dir)?;
    secrets.keys.insert(provider.to_string(), key.to_string());
    std::fs::write(dir.join("secrets.toml"), toml::to_string_pretty(&secrets)?)?;
    Ok(())
}

/// Workspace root for file and shell tools.
/// Order: $EVO_WORKSPACE, then (when data lives in a global $EVO_HOME) the current
/// folder, else `<dir>/workspace`.
pub fn workspace_dir(dir: &Path) -> PathBuf {
    if let Ok(ws) = std::env::var("EVO_WORKSPACE") {
        if !ws.trim().is_empty() {
            return PathBuf::from(ws);
        }
    }
    if let Ok(home) = std::env::var("EVO_HOME") {
        if !home.trim().is_empty() {
            if let Ok(cwd) = std::env::current_dir() {
                return cwd;
            }
        }
    }
    dir.join("workspace")
}

pub fn skills_dir(dir: &Path) -> PathBuf {
    dir.join("skills")
}

/// Resolve a stored skill path. New records store a path relative to the data
/// directory, so copying the data folder keeps skills working. Old absolute
/// paths are still accepted.
pub fn skill_path(dir: &Path, stored: &str) -> PathBuf {
    let p = Path::new(stored);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        dir.join(p)
    }
}

/// Convert a skill directory path to the stored form: relative to the data
/// directory when possible, with forward slashes.
pub fn stored_skill_path(dir: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(dir).unwrap_or(path);
    rel.to_string_lossy().replace('\\', "/")
}

pub fn db_path(dir: &Path) -> PathBuf {
    dir.join("evo.db")
}
