use crate::config::{Config, McpServerConfig};
use crate::providers::ToolSpec;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;

/// Minimal MCP (Model Context Protocol) client over stdio using JSON-RPC 2.0.
pub struct McpClient {
    pub server: String,
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    pub tools: Vec<Value>,
}

impl McpClient {
    pub async fn spawn(cfg: &McpServerConfig) -> Result<McpClient> {
        let mut cmd = Command::new(&cfg.command);
        cmd.args(&cfg.args)
            .envs(&cfg.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .with_context(|| format!("start MCP server '{}' ({})", cfg.name, cfg.command))?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("MCP server has no stdin"))?;
        let stdout = BufReader::new(child.stdout.take().ok_or_else(|| anyhow!("MCP server has no stdout"))?);
        let mut client = McpClient {
            server: cfg.name.clone(),
            _child: child,
            stdin,
            stdout,
            next_id: 1,
            tools: Vec::new(),
        };
        client
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": {"name": "evo", "version": env!("CARGO_PKG_VERSION")}
                }),
            )
            .await
            .with_context(|| format!("MCP initialize failed for '{}'", cfg.name))?;
        client.notify("notifications/initialized", json!({})).await?;

        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let res = client.request("tools/list", params).await?;
            if let Some(arr) = res["tools"].as_array() {
                client.tools.extend(arr.iter().cloned());
            }
            cursor = res["nextCursor"].as_str().map(|s| s.to_string());
            if cursor.is_none() {
                break;
            }
        }
        Ok(client)
    }

    async fn send(&mut self, msg: &Value) -> Result<()> {
        let mut line = serde_json::to_string(msg)?;
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).await?;
        self.stdin.flush().await?;
        Ok(())
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params})).await
    }

    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let server = self.server.clone();
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).await?;
        let fut = async {
            loop {
                let mut line = String::new();
                let n = self.stdout.read_line(&mut line).await?;
                if n == 0 {
                    bail!("MCP server '{}' closed its output", server);
                }
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let v: Value = match serde_json::from_str(line) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                    if let Some(err) = v.get("error") {
                        if !err.is_null() {
                            bail!("MCP error: {}", err);
                        }
                    }
                    return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                }
                // Notifications and replies to other requests are ignored.
            }
        };
        match tokio::time::timeout(Duration::from_secs(60), fut).await {
            Ok(r) => r,
            Err(_) => bail!("MCP request '{}' to '{}' timed out", method, server),
        }
    }

    pub async fn call_tool(&mut self, tool: &str, arguments: Value) -> Result<(String, bool)> {
        let res = self
            .request("tools/call", json!({"name": tool, "arguments": arguments}))
            .await?;
        let mut parts: Vec<String> = Vec::new();
        if let Some(arr) = res["content"].as_array() {
            for c in arr {
                if let Some(t) = c["text"].as_str() {
                    parts.push(t.to_string());
                } else {
                    parts.push(c.to_string());
                }
            }
        }
        if parts.is_empty() {
            parts.push(res.to_string());
        }
        let is_error = res["isError"].as_bool().unwrap_or(false);
        Ok((parts.join("\n"), !is_error))
    }
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

pub fn prefixed_name(server: &str, tool: &str) -> String {
    let name = format!("mcp_{}_{}", sanitize(server), sanitize(tool));
    name.chars().take(64).collect()
}

pub struct McpTool {
    pub full_name: String,
    pub server: String,
    pub tool: String,
    pub description: String,
}

pub struct McpManager {
    clients: Vec<(String, Arc<Mutex<McpClient>>)>,
    tools: Vec<McpTool>,
}

impl McpManager {
    /// Connect to all enabled MCP servers. A failing server is skipped with a warning.
    pub async fn connect_all(cfg: &Config) -> McpManager {
        let mut clients: Vec<(String, Arc<Mutex<McpClient>>)> = Vec::new();
        let mut tools: Vec<McpTool> = Vec::new();
        for s in &cfg.mcp_servers {
            if !s.enabled || s.command.trim().is_empty() {
                continue;
            }
            let server_name = if s.name.trim().is_empty() {
                s.command.clone()
            } else {
                s.name.clone()
            };
            let mut scfg = s.clone();
            scfg.name = server_name.clone();
            match McpClient::spawn(&scfg).await {
                Ok(c) => {
                    for t in &c.tools {
                        let tool_name = t["name"].as_str().unwrap_or_default().to_string();
                        if tool_name.is_empty() {
                            continue;
                        }
                        let description = t["description"].as_str().unwrap_or("MCP tool").to_string();
                        tools.push(McpTool {
                            full_name: prefixed_name(&server_name, &tool_name),
                            server: server_name.clone(),
                            tool: tool_name,
                            description,
                        });
                    }
                    clients.push((server_name, Arc::new(Mutex::new(c))));
                }
                Err(e) => eprintln!("warning: MCP server '{}' skipped: {}", server_name, e),
            }
        }
        McpManager { clients, tools }
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools
            .iter()
            .map(|t| {
                let schema = self
                    .clients
                    .iter()
                    .find(|(n, _)| n == &t.server)
                    .map(|(_, _)| json!({"type": "object", "properties": {}}))
                    .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
                let _ = schema;
                ToolSpec {
                    name: t.full_name.clone(),
                    description: format!("[MCP server {}] {}", t.server, t.description),
                    parameters: json!({"type": "object", "properties": {}}),
                }
            })
            .collect()
    }

    pub fn has(&self, name: &str) -> bool {
        self.tools.iter().any(|t| t.full_name == name)
    }

    pub fn tool_list(&self) -> &[McpTool] {
        &self.tools
    }

    pub fn server_names(&self) -> Vec<String> {
        self.clients.iter().map(|(n, _)| n.clone()).collect()
    }

    pub async fn call(&self, full: &str, args: Value) -> Result<(String, bool)> {
        let t = self
            .tools
            .iter()
            .find(|t| t.full_name == full)
            .ok_or_else(|| anyhow!("unknown MCP tool '{}'", full))?;
        let client = self
            .clients
            .iter()
            .find(|(n, _)| n == &t.server)
            .map(|(_, c)| c.clone())
            .ok_or_else(|| anyhow!("MCP server '{}' is not connected", t.server))?;
        let mut c = client.lock().await;
        c.call_tool(&t.tool, args).await
    }
}
