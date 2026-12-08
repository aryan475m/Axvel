//! Model Context Protocol (MCP) host client supporting `stdio` and Streamable HTTP
//! transports, lazy `describe_tool` schema caching, health pings, and `call_tool` dispatch.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
#[cfg(any(windows, test))]
use std::ffi::{OsStr, OsString};
#[cfg(any(windows, test))]
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use axvel_protocol::jsonrpc::{JsonRpcNotification, JsonRpcRequest, JsonRpcResponse};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;

use crate::error::AgentError;

/// Transport configuration for a managed MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpTransport {
    /// Local child process speaking NDJSON JSON-RPC 2.0 over stdin/stdout.
    Stdio {
        /// Executable path or command name.
        command: String,
        /// Command-line arguments.
        #[serde(default)]
        args: Vec<String>,
        /// Additional environment variables.
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    /// Streamable HTTP endpoint accepting JSON-RPC 2.0 POST requests.
    Http {
        /// Server endpoint URL.
        url: String,
        /// Optional static HTTP headers (e.g. authorization).
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
}

/// Static configuration for one MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    /// Logical server name (used in `describe_tool` / `call_tool`).
    pub name: String,
    /// Transport details.
    pub transport: McpTransport,
    /// Whether this server is enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// Compact 1-line MCP server directory entry for Tier 1 system prompt injection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerDirectoryEntry {
    /// Logical server name.
    pub server: String,
    /// Total cached tool count (0 if not yet fetched).
    pub tool_count: usize,
    /// Up to 3 top tool names (sorted deterministically).
    pub top_tools: Vec<String>,
    /// Whether the server is currently connected.
    pub connected: bool,
}

/// Key/value entry produced by [`parse_mcp_servers_json`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedMcpKeyValue {
    /// Environment variable or HTTP header key.
    pub key: String,
    /// Plaintext value from JSON input.
    pub value: String,
    /// Whether the key looks like a secret (`*_TOKEN`, `*_KEY`, `*_SECRET`, etc.).
    pub is_secret: bool,
}

/// Parsed MCP server entry produced by [`parse_mcp_servers_json`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedMcpServer {
    /// Normalized server name.
    pub name: String,
    /// Transport kind (`"stdio"`, `"http"`, or `"sse"`).
    pub transport: String,
    /// Command executable (for `stdio`).
    pub command: Option<String>,
    /// Command arguments (for `stdio`).
    pub args: Vec<String>,
    /// Environment variables (for `stdio`).
    pub env: Vec<ParsedMcpKeyValue>,
    /// Endpoint URL (for `http` / `sse`).
    pub url: Option<String>,
    /// HTTP headers (for `http` / `sse`).
    pub headers: Vec<ParsedMcpKeyValue>,
    /// Whether the server should be enabled.
    pub enabled: bool,
}

/// 1-line tool pointer included in the Tier 1 Manifest of Pointers once discovered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolPointer {
    /// MCP server name.
    pub server: String,
    /// Tool name on that server.
    pub tool: String,
    /// Concise 1-line description.
    pub description: String,
}

/// Full MCP tool schema cached by version on first `describe_tool`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpToolSchema {
    /// MCP server name.
    pub server: String,
    /// Tool name.
    pub tool: String,
    /// Description reported by `tools/list`.
    pub description: String,
    /// JSON Schema for tool arguments.
    pub input_schema: Value,
    /// Cache version incremented across restarts.
    pub schema_version: u64,
}

/// Runtime status snapshot for an MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerStatus {
    /// Server name.
    pub name: String,
    /// Transport kind (`"stdio"` or `"http"`).
    pub transport_kind: String,
    /// Whether this server is enabled in config.
    pub enabled: bool,
    /// Whether the server has completed `initialize`.
    pub connected: bool,
    /// Schema cache version.
    pub schema_version: u64,
    /// Number of cached tool schemas.
    pub tool_count: usize,
    /// Most recent connection/protocol error, if any.
    pub last_error: Option<String>,
}

struct StdioProcess {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stderr_buf: Arc<Mutex<String>>,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
}

impl StdioProcess {
    async fn shutdown(mut self) {
        let _ = self.child.kill().await;
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
    }

    async fn stderr_tail(&self) -> String {
        self.stderr_buf.lock().await.trim().to_owned()
    }
}

struct ServerEntry {
    config: McpServerConfig,
    connected: bool,
    schema_version: u64,
    schemas_fetched: bool,
    cached_tools: BTreeMap<String, McpToolSchema>,
    last_error: Option<String>,
    stdio: Option<StdioProcess>,
    next_id: AtomicI64,
}

impl ServerEntry {
    fn new(config: McpServerConfig) -> Self {
        Self {
            config,
            connected: false,
            schema_version: 1,
            schemas_fetched: false,
            cached_tools: BTreeMap::new(),
            last_error: None,
            stdio: None,
            next_id: AtomicI64::new(1),
        }
    }

    fn transport_kind(&self) -> &'static str {
        match self.config.transport {
            McpTransport::Stdio { .. } => "stdio",
            McpTransport::Http { .. } => "http",
        }
    }
}

/// Supervised MCP host managing stdio and Streamable HTTP servers with lazy schema caching.
pub struct McpHost {
    servers: Mutex<HashMap<String, Arc<Mutex<ServerEntry>>>>,
    http_client: reqwest::Client,
}

impl Default for McpHost {
    fn default() -> Self {
        Self::new()
    }
}

impl McpHost {
    /// Create an empty MCP host.
    #[must_use]
    pub fn new() -> Self {
        Self {
            servers: Mutex::new(HashMap::new()),
            http_client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    /// Register or replace an MCP server configuration, cleanly terminating any prior child process.
    pub async fn add_server(&self, config: McpServerConfig) {
        self.upsert_server(config).await;
    }

    /// Register or replace an MCP server configuration, cleanly terminating any prior child process.
    pub async fn upsert_server(&self, config: McpServerConfig) {
        let name = config.name.clone();
        let new_entry = Arc::new(Mutex::new(ServerEntry::new(config)));
        let old = {
            let mut guard = self.servers.lock().await;
            guard.insert(name, new_entry)
        };
        if let Some(prev) = old {
            let mut g = prev.lock().await;
            if let Some(proc) = g.stdio.take() {
                proc.shutdown().await;
            }
            g.connected = false;
        }
    }

    /// Synchronize the host's configured server map with `configs`, preserving active
    /// connections and cached schemas for servers whose config is unchanged.
    pub async fn sync_servers(&self, configs: Vec<McpServerConfig>) {
        let desired: BTreeMap<String, McpServerConfig> =
            configs.into_iter().map(|c| (c.name.clone(), c)).collect();

        let existing_entries: Vec<(String, Arc<Mutex<ServerEntry>>)> = {
            let guard = self.servers.lock().await;
            guard
                .iter()
                .map(|(k, v)| (k.clone(), Arc::clone(v)))
                .collect()
        };

        let mut to_remove = Vec::new();
        let mut to_upsert = Vec::new();

        for (name, entry) in &existing_entries {
            match desired.get(name) {
                None => to_remove.push(name.clone()),
                Some(new_cfg) => {
                    let g = entry.lock().await;
                    if &g.config != new_cfg {
                        to_upsert.push(new_cfg.clone());
                    }
                }
            }
        }

        let existing_names: std::collections::HashSet<String> =
            existing_entries.into_iter().map(|(k, _)| k).collect();
        for (name, cfg) in desired {
            if !existing_names.contains(&name) {
                to_upsert.push(cfg);
            }
        }

        for name in to_remove {
            let _ = self.remove_server(&name).await;
        }
        for cfg in to_upsert {
            self.upsert_server(cfg).await;
        }
    }

    /// Remove a server from the host, terminating any active stdio child process.
    pub async fn remove_server(&self, server: &str) -> bool {
        let removed = {
            let mut guard = self.servers.lock().await;
            guard.remove(server)
        };
        if let Some(entry) = removed {
            let mut g = entry.lock().await;
            if let Some(proc) = g.stdio.take() {
                proc.shutdown().await;
            }
            g.connected = false;
            true
        } else {
            false
        }
    }

    /// Disconnect a server if running without removing its configuration.
    pub async fn disconnect_server(&self, server: &str) {
        if let Ok(entry) = self.get_entry(server).await {
            let mut g = entry.lock().await;
            if let Some(proc) = g.stdio.take() {
                proc.shutdown().await;
            }
            g.connected = false;
        }
    }

    /// List status of all configured MCP servers.
    pub async fn list_servers(&self) -> Vec<McpServerStatus> {
        self.list_server_snapshots()
            .await
            .into_iter()
            .map(|(status, _)| status)
            .collect()
    }

    /// List status and cached tool schemas for all configured MCP servers.
    pub async fn list_server_snapshots(&self) -> Vec<(McpServerStatus, Vec<McpToolSchema>)> {
        let entries: Vec<Arc<Mutex<ServerEntry>>> = {
            let guard = self.servers.lock().await;
            guard.values().cloned().collect()
        };
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let g = entry.lock().await;
            out.push(entry_snapshot(&g));
        }
        out.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        out
    }

    /// Get status and cached tool schemas for a single configured MCP server.
    pub async fn get_server_snapshot(
        &self,
        server: &str,
    ) -> Option<(McpServerStatus, Vec<McpToolSchema>)> {
        let entry = self.get_entry(server).await.ok()?;
        let g = entry.lock().await;
        Some(entry_snapshot(&g))
    }

    /// Return all currently cached 1-line tool pointers for enabled servers, sorted by `(server, tool)`.
    pub async fn list_pointers(&self) -> Vec<McpToolPointer> {
        let entries: Vec<Arc<Mutex<ServerEntry>>> = {
            let guard = self.servers.lock().await;
            guard.values().cloned().collect()
        };
        let mut out = Vec::new();
        for entry in entries {
            let g = entry.lock().await;
            if !g.config.enabled {
                continue;
            }
            for schema in g.cached_tools.values() {
                out.push(McpToolPointer {
                    server: schema.server.clone(),
                    tool: schema.tool.clone(),
                    description: schema.description.lines().next().unwrap_or("").to_owned(),
                });
            }
        }
        out.sort_by(|a, b| a.server.cmp(&b.server).then_with(|| a.tool.cmp(&b.tool)));
        out
    }

    /// Return a deterministic, compact 1-line directory of enabled MCP servers for Tier 1.
    pub async fn list_directory(&self) -> Vec<McpServerDirectoryEntry> {
        let entries: Vec<Arc<Mutex<ServerEntry>>> = {
            let guard = self.servers.lock().await;
            guard.values().cloned().collect()
        };
        let mut out = Vec::new();
        for entry in entries {
            let g = entry.lock().await;
            if !g.config.enabled {
                continue;
            }
            let top_tools: Vec<String> = g.cached_tools.keys().take(3).cloned().collect();
            out.push(McpServerDirectoryEntry {
                server: g.config.name.clone(),
                tool_count: g.cached_tools.len(),
                top_tools,
                connected: g.connected,
            });
        }
        out.sort_by(|a, b| a.server.cmp(&b.server));
        out
    }

    /// Return enabled server names sorted deterministically.
    pub async fn enabled_server_names(&self) -> Vec<String> {
        let entries: Vec<Arc<Mutex<ServerEntry>>> = {
            let guard = self.servers.lock().await;
            guard.values().cloned().collect()
        };
        let mut names = Vec::new();
        for entry in entries {
            let g = entry.lock().await;
            if g.config.enabled {
                names.push(g.config.name.clone());
            }
        }
        names.sort();
        names
    }

    /// Return all cached tool schemas for `server`, lazily running `tools/list` on first request.
    pub async fn server_tool_schemas(
        &self,
        server: &str,
    ) -> Result<Vec<McpToolSchema>, AgentError> {
        let entry = self.get_entry(server).await?;
        let mut g = entry.lock().await;
        if !g.config.enabled {
            return Err(AgentError::Mcp(format!(
                "MCP server '{server}' is disabled"
            )));
        }
        if !g.schemas_fetched {
            self.fetch_and_cache_tools(&mut g).await?;
        }
        Ok(g.cached_tools.values().cloned().collect())
    }

    /// Return cached schemas for enabled servers that expose `1..=max_tools` tools, sorted by server.
    pub async fn small_server_schemas(
        &self,
        max_tools: usize,
    ) -> Vec<(String, Vec<McpToolSchema>)> {
        let entries: Vec<Arc<Mutex<ServerEntry>>> = {
            let guard = self.servers.lock().await;
            guard.values().cloned().collect()
        };
        let mut out = Vec::new();
        for entry in entries {
            let g = entry.lock().await;
            if !g.config.enabled {
                continue;
            }
            let count = g.cached_tools.len();
            if count > 0 && count <= max_tools {
                out.push((
                    g.config.name.clone(),
                    g.cached_tools.values().cloned().collect(),
                ));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Pre-populate cached tool schemas for `server` (primarily for unit tests).
    pub async fn register_cached_tools(
        &self,
        server: &str,
        tools: Vec<McpToolSchema>,
    ) -> Result<(), AgentError> {
        let entry = self.get_entry(server).await?;
        let mut g = entry.lock().await;
        let version = g.schema_version;
        g.cached_tools.clear();
        for mut t in tools {
            t.server = server.to_owned();
            t.schema_version = version;
            g.cached_tools.insert(t.tool.clone(), t);
        }
        g.schemas_fetched = true;
        g.connected = true;
        Ok(())
    }

    /// Search enabled MCP tools by keyword across `tool`, `server`, `description`, and top-level
    /// parameter names, lazily fetching schemas when needed and returning at most `limit` matches.
    pub async fn search_tools(
        &self,
        query: &str,
        server: Option<&str>,
        limit: usize,
    ) -> Result<Vec<McpToolSchema>, AgentError> {
        let max_results = limit.clamp(1, 10);
        let mut candidates = Vec::new();

        if let Some(srv) = server.map(str::trim).filter(|s| !s.is_empty()) {
            let entry = self.get_entry(srv).await?;
            let mut g = entry.lock().await;
            if !g.config.enabled {
                return Err(AgentError::Mcp(format!("MCP server '{srv}' is disabled")));
            }
            if !g.schemas_fetched {
                self.fetch_and_cache_tools(&mut g).await?;
            }
            candidates.extend(g.cached_tools.values().cloned());
        } else {
            let entries: Vec<Arc<Mutex<ServerEntry>>> = {
                let guard = self.servers.lock().await;
                guard.values().cloned().collect()
            };
            let mut any_fetched = false;
            for entry in &entries {
                let g = entry.lock().await;
                if g.config.enabled && g.schemas_fetched {
                    any_fetched = true;
                    break;
                }
            }
            for entry in entries {
                let mut g = entry.lock().await;
                if !g.config.enabled {
                    continue;
                }
                if !g.schemas_fetched && !any_fetched {
                    // Best-effort lazy discovery with a short timeout so offline servers don't block search.
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        self.fetch_and_cache_tools(&mut g),
                    )
                    .await;
                }
                candidates.extend(g.cached_tools.values().cloned());
            }
        }

        let tokens: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect();

        let mut scored: Vec<(usize, McpToolSchema)> = candidates
            .into_iter()
            .filter_map(|schema| {
                let score = if tokens.is_empty() {
                    1
                } else {
                    score_tool_match(&schema, &tokens)
                };
                if score > 0 {
                    Some((score, schema))
                } else {
                    None
                }
            })
            .collect();

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.server.cmp(&b.1.server))
                .then_with(|| a.1.tool.cmp(&b.1.tool))
        });

        Ok(scored
            .into_iter()
            .take(max_results)
            .map(|(_, schema)| schema)
            .collect())
    }

    /// Fetch (and cache) the full schema for `server.tool` lazily on first request.
    pub async fn describe_tool(
        &self,
        server: &str,
        tool: &str,
    ) -> Result<McpToolSchema, AgentError> {
        let entry = self.get_entry(server).await?;
        let mut g = entry.lock().await;

        if !g.schemas_fetched {
            self.fetch_and_cache_tools(&mut g).await?;
        }

        g.cached_tools.get(tool).cloned().ok_or_else(|| {
            AgentError::Mcp(format!("tool '{tool}' not found on MCP server '{server}'"))
        })
    }

    /// Connect (or reconnect) to `server`, run `tools/list` with a bounded timeout,
    /// update cached tool schemas, and return the discovered tools.
    pub async fn test_server(
        &self,
        server: &str,
        timeout: std::time::Duration,
    ) -> Result<Vec<McpToolSchema>, AgentError> {
        let entry = self.get_entry(server).await?;
        let mut g = entry.lock().await;

        if let Some(proc) = g.stdio.take() {
            proc.shutdown().await;
        }
        g.connected = false;
        g.schemas_fetched = false;
        g.cached_tools.clear();
        g.schema_version = g.schema_version.saturating_add(1);
        g.last_error = None;

        match tokio::time::timeout(timeout, self.fetch_and_cache_tools(&mut g)).await {
            Ok(Ok(())) => Ok(g.cached_tools.values().cloned().collect()),
            Ok(Err(err)) => {
                if let Some(proc) = g.stdio.take() {
                    proc.shutdown().await;
                }
                g.connected = false;
                g.last_error = Some(err.to_string());
                Err(err)
            }
            Err(_) => {
                let stderr_tail = if let Some(proc) = g.stdio.take() {
                    let tail = proc.stderr_tail().await;
                    proc.shutdown().await;
                    tail
                } else {
                    String::new()
                };
                g.connected = false;
                let msg = if stderr_tail.is_empty() {
                    format!(
                        "MCP server '{server}' timed out after {}s during handshake/tools discovery",
                        timeout.as_secs()
                    )
                } else {
                    format!(
                        "MCP server '{server}' timed out after {}s (stderr: {stderr_tail})",
                        timeout.as_secs()
                    )
                };
                g.last_error = Some(msg.clone());
                Err(AgentError::Mcp(msg))
            }
        }
    }

    async fn fetch_and_cache_tools(&self, g: &mut ServerEntry) -> Result<(), AgentError> {
        let server = g.config.name.clone();
        self.ensure_connected(g).await?;
        let resp = self.send_rpc(g, "tools/list", Some(json!({}))).await?;
        let tools_arr = resp
            .get("tools")
            .and_then(|v| v.as_array())
            .ok_or_else(|| {
                AgentError::Mcp(format!(
                    "server '{server}' tools/list missing 'tools' array"
                ))
            })?;

        let version = g.schema_version;
        g.cached_tools.clear();
        for item in tools_arr {
            let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let description = item
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            let input_schema = item
                .get("inputSchema")
                .or_else(|| item.get("input_schema"))
                .cloned()
                .unwrap_or_else(|| json!({"type": "object"}));
            g.cached_tools.insert(
                name.to_owned(),
                McpToolSchema {
                    server: server.clone(),
                    tool: name.to_owned(),
                    description,
                    input_schema,
                    schema_version: version,
                },
            );
        }
        g.schemas_fetched = true;
        Ok(())
    }

    /// Execute an MCP tool (`tools/call`) on `server`.
    pub async fn call_tool(
        &self,
        server: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<String, AgentError> {
        let entry = self.get_entry(server).await?;
        let mut g = entry.lock().await;
        self.ensure_connected(&mut g).await?;

        let params = json!({
            "name": tool,
            "arguments": arguments,
        });
        let result = self.send_rpc(&mut g, "tools/call", Some(params)).await?;
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let text = extract_mcp_content(&result);

        if is_error {
            return Err(AgentError::Mcp(format!(
                "MCP tool '{server}.{tool}' returned error: {text}"
            )));
        }
        Ok(text)
    }

    /// Ping an MCP server to verify health.
    pub async fn ping(&self, server: &str) -> Result<(), AgentError> {
        let entry = self.get_entry(server).await?;
        let mut g = entry.lock().await;
        self.ensure_connected(&mut g).await?;
        let _ = self.send_rpc(&mut g, "ping", Some(json!({}))).await?;
        Ok(())
    }

    /// Restart an MCP server, clearing its cached schemas and bumping `schema_version`.
    pub async fn restart(&self, server: &str) -> Result<(), AgentError> {
        let entry = self.get_entry(server).await?;
        let mut g = entry.lock().await;
        if let Some(proc) = g.stdio.take() {
            proc.shutdown().await;
        }
        g.connected = false;
        g.schemas_fetched = false;
        g.cached_tools.clear();
        g.schema_version = g.schema_version.saturating_add(1);
        g.last_error = None;
        self.ensure_connected(&mut g).await
    }

    /// Stop all stdio child processes cleanly.
    pub async fn shutdown_all(&self) {
        let entries: Vec<Arc<Mutex<ServerEntry>>> = {
            let guard = self.servers.lock().await;
            guard.values().cloned().collect()
        };
        for entry in entries {
            let mut g = entry.lock().await;
            if let Some(proc) = g.stdio.take() {
                proc.shutdown().await;
            }
            g.connected = false;
        }
    }

    async fn get_entry(&self, server: &str) -> Result<Arc<Mutex<ServerEntry>>, AgentError> {
        let guard = self.servers.lock().await;
        guard
            .get(server)
            .cloned()
            .ok_or_else(|| AgentError::Mcp(format!("MCP server '{server}' is not configured")))
    }

    async fn ensure_connected(&self, g: &mut ServerEntry) -> Result<(), AgentError> {
        if !g.config.enabled {
            return Err(AgentError::Mcp(format!(
                "MCP server '{}' is disabled",
                g.config.name
            )));
        }
        if g.connected {
            return Ok(());
        }

        if let McpTransport::Stdio { command, args, env } = &g.config.transport {
            let mut cmd = build_stdio_command(command, args, env);
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);

            let mut child = cmd.spawn().map_err(|err| {
                let msg = format!(
                    "failed to spawn MCP stdio server '{}' ({command}): {err}",
                    g.config.name
                );
                g.last_error = Some(msg.clone());
                AgentError::Mcp(msg)
            })?;

            let stdin = child.stdin.take().ok_or_else(|| {
                AgentError::Mcp(format!("MCP server '{}' missing stdin pipe", g.config.name))
            })?;
            let stdout = child.stdout.take().ok_or_else(|| {
                AgentError::Mcp(format!(
                    "MCP server '{}' missing stdout pipe",
                    g.config.name
                ))
            })?;
            let stderr_buf = Arc::new(Mutex::new(String::new()));
            let stderr_task = child.stderr.take().map(|mut stderr| {
                let buf = Arc::clone(&stderr_buf);
                tokio::spawn(async move {
                    let mut chunk = [0_u8; 1024];
                    while let Ok(n) = stderr.read(&mut chunk).await {
                        if n == 0 {
                            break;
                        }
                        let text = String::from_utf8_lossy(&chunk[..n]);
                        let mut guard = buf.lock().await;
                        guard.push_str(&text);
                        if guard.len() > 4096 {
                            let trim_at = guard.len() - 4096;
                            let safe_idx = guard
                                .char_indices()
                                .find(|(i, _)| *i >= trim_at)
                                .map_or(guard.len(), |(i, _)| i);
                            guard.drain(..safe_idx);
                        }
                    }
                })
            });

            g.stdio = Some(StdioProcess {
                child,
                stdin,
                stdout: BufReader::new(stdout),
                stderr_buf,
                stderr_task,
            });
        }

        let init_params = json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {
                "name": "axvel",
                "version": env!("CARGO_PKG_VERSION")
            }
        });
        if let Err(err) = self.send_rpc(g, "initialize", Some(init_params)).await {
            let stderr_tail = if let Some(proc) = g.stdio.take() {
                let tail = proc.stderr_tail().await;
                proc.shutdown().await;
                tail
            } else {
                String::new()
            };
            let msg = if stderr_tail.is_empty() {
                err.to_string()
            } else {
                format!("{err} (stderr: {stderr_tail})")
            };
            g.last_error = Some(msg.clone());
            return Err(AgentError::Mcp(msg));
        }
        let _ = self
            .send_notification(g, "notifications/initialized", Some(json!({})))
            .await;

        g.connected = true;
        g.last_error = None;
        Ok(())
    }

    async fn send_rpc(
        &self,
        g: &mut ServerEntry,
        method: &str,
        params: Option<Value>,
    ) -> Result<Value, AgentError> {
        let id = g.next_id.fetch_add(1, Ordering::Relaxed);
        let req = JsonRpcRequest::new(id, method, params);

        let resp: JsonRpcResponse = match &g.config.transport {
            McpTransport::Stdio { .. } => {
                let proc = g.stdio.as_mut().ok_or_else(|| {
                    AgentError::Mcp(format!("MCP stdio server '{}' not running", g.config.name))
                })?;
                let mut line = serde_json::to_string(&req)?;
                line.push('\n');
                proc.stdin.write_all(line.as_bytes()).await.map_err(|err| {
                    AgentError::Mcp(format!("stdio write failed for '{}': {err}", g.config.name))
                })?;
                proc.stdin.flush().await.map_err(|err| {
                    AgentError::Mcp(format!("stdio flush failed for '{}': {err}", g.config.name))
                })?;

                let mut resp_line = String::new();
                loop {
                    resp_line.clear();
                    let read = proc.stdout.read_line(&mut resp_line).await.map_err(|err| {
                        AgentError::Mcp(format!("stdio read failed for '{}': {err}", g.config.name))
                    })?;
                    if read == 0 {
                        let tail = proc.stderr_tail().await;
                        g.connected = false;
                        let msg = if tail.is_empty() {
                            format!("MCP stdio server '{}' closed stdout", g.config.name)
                        } else {
                            format!(
                                "MCP stdio server '{}' closed stdout (stderr: {tail})",
                                g.config.name
                            )
                        };
                        return Err(AgentError::Mcp(msg));
                    }
                    let trimmed = resp_line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(parsed) = serde_json::from_str::<JsonRpcResponse>(trimmed)
                        && parsed.id.is_some()
                    {
                        break parsed;
                    }
                }
            }
            McpTransport::Http { url, headers } => {
                let mut builder = self
                    .http_client
                    .post(url)
                    .header("content-type", "application/json")
                    .header("accept", "application/json, text/event-stream");
                for (k, v) in headers {
                    builder = builder.header(k, v);
                }
                let http_resp = builder.json(&req).send().await.map_err(|err| {
                    AgentError::Mcp(format!("HTTP request to '{url}' failed: {err}"))
                })?;

                if !http_resp.status().is_success() {
                    let status = http_resp.status();
                    let body = http_resp.text().await.unwrap_or_default();
                    return Err(AgentError::Mcp(format!(
                        "MCP HTTP server '{}' returned {status}: {body}",
                        g.config.name
                    )));
                }

                let content_type = http_resp
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_owned();
                let body = http_resp.text().await.map_err(|err| {
                    AgentError::Mcp(format!("reading MCP HTTP body failed: {err}"))
                })?;

                if content_type.contains("text/event-stream") {
                    parse_sse_jsonrpc_response(&body)?
                } else {
                    serde_json::from_str::<JsonRpcResponse>(&body).map_err(|err| {
                        AgentError::Mcp(format!("invalid JSON-RPC response from '{url}': {err}"))
                    })?
                }
            }
        };

        if let Some(err) = resp.error {
            return Err(AgentError::Mcp(format!(
                "MCP error {} from '{}': {}",
                err.code, g.config.name, err.message
            )));
        }

        Ok(resp.result.unwrap_or(Value::Null))
    }

    async fn send_notification(
        &self,
        g: &mut ServerEntry,
        method: &str,
        params: Option<Value>,
    ) -> Result<(), AgentError> {
        let notif = JsonRpcNotification::new(method, params);
        match &g.config.transport {
            McpTransport::Stdio { .. } => {
                if let Some(proc) = g.stdio.as_mut() {
                    let mut line = serde_json::to_string(&notif)?;
                    line.push('\n');
                    let _ = proc.stdin.write_all(line.as_bytes()).await;
                    let _ = proc.stdin.flush().await;
                }
                Ok(())
            }
            McpTransport::Http { url, headers } => {
                let mut builder = self
                    .http_client
                    .post(url)
                    .header("content-type", "application/json");
                for (k, v) in headers {
                    builder = builder.header(k, v);
                }
                let _ = builder.json(&notif).send().await;
                Ok(())
            }
        }
    }
}

fn entry_snapshot(g: &ServerEntry) -> (McpServerStatus, Vec<McpToolSchema>) {
    let status = McpServerStatus {
        name: g.config.name.clone(),
        transport_kind: g.transport_kind().to_owned(),
        enabled: g.config.enabled,
        connected: g.connected,
        schema_version: g.schema_version,
        tool_count: g.cached_tools.len(),
        last_error: g.last_error.clone(),
    };
    let tools = g.cached_tools.values().cloned().collect();
    (status, tools)
}

fn parse_sse_jsonrpc_response(body: &str) -> Result<JsonRpcResponse, AgentError> {
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(data) = trimmed.strip_prefix("data:") {
            let json_str = data.trim();
            if json_str.is_empty() || json_str == "[DONE]" {
                continue;
            }
            if let Ok(resp) = serde_json::from_str::<JsonRpcResponse>(json_str)
                && resp.id.is_some()
            {
                return Ok(resp);
            }
        }
    }
    Err(AgentError::Mcp(
        "SSE MCP response did not contain a JSON-RPC response frame".into(),
    ))
}

fn extract_mcp_content(result: &Value) -> String {
    if let Some(arr) = result.get("content").and_then(Value::as_array) {
        let mut parts = Vec::new();
        for item in arr {
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                parts.push(text.to_owned());
            } else {
                parts.push(item.to_string());
            }
        }
        return parts.join("\n");
    }
    serde_json::to_string_pretty(result).unwrap_or_else(|_| result.to_string())
}

fn score_tool_match(schema: &McpToolSchema, tokens: &[String]) -> usize {
    let tool_l = schema.tool.to_ascii_lowercase();
    let server_l = schema.server.to_ascii_lowercase();
    let desc_l = schema.description.to_ascii_lowercase();
    let prop_keys: Vec<String> = schema
        .input_schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|obj| obj.keys().map(|k| k.to_ascii_lowercase()).collect())
        .unwrap_or_default();

    let mut score = 0_usize;
    for tok in tokens {
        if tool_l == *tok {
            score += 10;
        } else if tool_l.contains(tok) {
            score += 6;
        }
        if server_l.contains(tok) {
            score += 3;
        }
        if desc_l.contains(tok) {
            score += 2;
        }
        if prop_keys.iter().any(|k| k.contains(tok)) {
            score += 2;
        }
    }
    score
}

/// Strip verbose JSON Schema boilerplate from an [`McpToolSchema`] for token-efficient injection.
#[must_use]
pub fn compact_tool_schema(schema: &McpToolSchema) -> Value {
    let first_line = schema
        .description
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let desc = truncate_chars(&first_line, 160);
    let compact_params = strip_schema_boilerplate(&schema.input_schema);
    json!({
        "server": schema.server,
        "tool": schema.tool,
        "description": desc,
        "parameters": compact_params,
    })
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let prefix: String = text.chars().take(max_chars.saturating_sub(3)).collect();
    format!("{prefix}...")
}

fn strip_schema_boilerplate(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if matches!(
                    k.as_str(),
                    "$schema"
                        | "$id"
                        | "$comment"
                        | "title"
                        | "examples"
                        | "default"
                        | "additionalProperties"
                ) {
                    continue;
                }
                if k == "description" {
                    if let Some(s) = v.as_str() {
                        let compact = s.split_whitespace().collect::<Vec<_>>().join(" ");
                        if !compact.is_empty() {
                            out.insert(k.clone(), Value::String(truncate_chars(&compact, 120)));
                        }
                    }
                    continue;
                }
                out.insert(k.clone(), strip_schema_boilerplate(v));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(strip_schema_boilerplate).collect()),
        other => other.clone(),
    }
}

/// Extract deduplicated MCP server names referenced via `@mcp:<server>` or `@<known_server>`.
#[must_use]
pub fn extract_mcp_mentions(text: &str, known_servers: &[String]) -> Vec<String> {
    let known: HashSet<&str> = known_servers.iter().map(String::as_str).collect();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();

    for raw_token in text.split_whitespace() {
        let trimmed = raw_token.trim_start_matches(['(', '[', '"', '\'']);
        let Some(after_at) = trimmed.strip_prefix('@') else {
            continue;
        };
        let clean = after_at.trim_end_matches([',', '.', ':', ';', ')', ']', '!', '?', '"', '\'']);
        let candidate = if let Some(rest) = clean.strip_prefix("mcp:") {
            rest
        } else if let Some(rest) = clean.strip_prefix("MCP:") {
            rest
        } else if known.contains(clean) {
            clean
        } else {
            continue;
        };
        if !candidate.is_empty() && seen.insert(candidate.to_owned()) {
            out.push(candidate.to_owned());
        }
    }
    out
}

/// Return `true` when an environment variable or HTTP header key looks like a credential.
#[must_use]
pub fn is_secret_env_or_header_key(key: &str) -> bool {
    let upper = key.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return false;
    }
    upper.ends_with("_TOKEN")
        || upper.ends_with("_KEY")
        || upper.ends_with("_SECRET")
        || upper.ends_with("_PASSWORD")
        || upper.ends_with("_AUTH")
        || matches!(
            upper.as_str(),
            "TOKEN" | "SECRET" | "PASSWORD" | "AUTHORIZATION" | "X-API-KEY" | "APIKEY"
        )
}

/// Parse standard MCP JSON snippets (`{"mcpServers": {...}}`, VS Code `{"servers": {...}}`,
/// single server objects, or `{ "<name>": { ... } }` maps) into normalized [`ParsedMcpServer`] entries.
pub fn parse_mcp_servers_json(raw: &str) -> Result<Vec<ParsedMcpServer>, AgentError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AgentError::Mcp("MCP JSON input is empty".into()));
    }
    let root: Value = serde_json::from_str(trimmed)
        .map_err(|e| AgentError::Mcp(format!("invalid MCP JSON: {e}")))?;
    let obj = root
        .as_object()
        .ok_or_else(|| AgentError::Mcp("MCP JSON must be a JSON object".into()))?;

    let mut out = Vec::new();
    if let Some(servers) = obj.get("mcpServers").and_then(Value::as_object) {
        for (name, val) in servers {
            out.push(parse_single_server_entry(Some(name), val)?);
        }
    } else if let Some(servers) = obj.get("servers").and_then(Value::as_object) {
        for (name, val) in servers {
            out.push(parse_single_server_entry(Some(name), val)?);
        }
    } else if looks_like_server_spec(obj) {
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        out.push(parse_single_server_entry(name, &root)?);
    } else {
        for (name, val) in obj {
            if val.is_object() {
                out.push(parse_single_server_entry(Some(name), val)?);
            }
        }
    }

    if out.is_empty() {
        return Err(AgentError::Mcp(
            "no MCP server entries found in JSON payload".into(),
        ));
    }

    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn looks_like_server_spec(obj: &serde_json::Map<String, Value>) -> bool {
    obj.contains_key("command") || obj.contains_key("url") || obj.contains_key("serverUrl")
}

fn parse_single_server_entry(
    explicit_name: Option<&str>,
    val: &Value,
) -> Result<ParsedMcpServer, AgentError> {
    let obj = val
        .as_object()
        .ok_or_else(|| AgentError::Mcp("MCP server entry must be a JSON object".into()))?;

    let command = obj
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let url = obj
        .get("url")
        .or_else(|| obj.get("serverUrl"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let raw_type = obj
        .get("type")
        .or_else(|| obj.get("transport"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());

    let transport = match raw_type.as_deref() {
        Some("sse") => "sse".to_owned(),
        Some("http" | "streamable-http" | "streamable_http") => "http".to_owned(),
        Some("stdio") => "stdio".to_owned(),
        _ if url.is_some() && command.is_none() => "http".to_owned(),
        _ => "stdio".to_owned(),
    };

    if transport == "stdio" && command.is_none() {
        return Err(AgentError::Mcp(
            "stdio MCP server entry is missing 'command'".into(),
        ));
    }
    if transport != "stdio" && url.is_none() {
        return Err(AgentError::Mcp(
            "http/sse MCP server entry is missing 'url'".into(),
        ));
    }

    let name = explicit_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            obj.get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| infer_server_name(command.as_deref(), url.as_deref()));

    let args: Vec<String> = obj
        .get("args")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    Value::Bool(b) => Some(b.to_string()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();

    let env = parse_kv_object(obj.get("env"));
    let headers = parse_kv_object(obj.get("headers"));
    let enabled = !obj
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && obj.get("enabled").and_then(Value::as_bool).unwrap_or(true);

    Ok(ParsedMcpServer {
        name,
        transport,
        command,
        args,
        env,
        url,
        headers,
        enabled,
    })
}

fn parse_kv_object(val: Option<&Value>) -> Vec<ParsedMcpKeyValue> {
    let Some(obj) = val.and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut rows = Vec::with_capacity(obj.len());
    for (k, v) in obj {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let value = match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            _ => continue,
        };
        rows.push(ParsedMcpKeyValue {
            key: key.to_owned(),
            value,
            is_secret: is_secret_env_or_header_key(key),
        });
    }
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    rows
}

fn infer_server_name(command: Option<&str>, url: Option<&str>) -> String {
    if let Some(u) = url
        && let Ok(parsed) = reqwest::Url::parse(u)
        && let Some(host) = parsed.host_str()
    {
        return sanitize_server_slug(host);
    }
    if let Some(cmd) = command {
        let stem = std::path::Path::new(cmd)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(cmd);
        let cleaned = sanitize_server_slug(stem);
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    "mcp-server".to_owned()
}

fn sanitize_server_slug(raw: &str) -> String {
    let out: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = out.trim_matches(['-', '.']);
    if trimmed.is_empty() {
        "mcp-server".to_owned()
    } else {
        trimmed.chars().take(64).collect()
    }
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedStdioCommand {
    program: OsString,
    args: Vec<OsString>,
}

#[cfg(any(windows, test))]
fn parse_pathext(pathext: Option<&OsStr>) -> Vec<String> {
    let default_exts = [".exe", ".cmd", ".bat", ".com"];
    let Some(raw) = pathext.and_then(OsStr::to_str) else {
        return default_exts.iter().map(|s| (*s).to_owned()).collect();
    };
    let exts: Vec<String> = raw
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let lower = s.to_ascii_lowercase();
            if lower.starts_with('.') {
                lower
            } else {
                format!(".{lower}")
            }
        })
        .collect();
    if exts.is_empty() {
        default_exts.iter().map(|s| (*s).to_owned()).collect()
    } else {
        exts
    }
}

#[cfg(any(windows, test))]
fn is_windows_batch_path(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

#[cfg(any(windows, test))]
fn resolve_windows_executable(
    command: &str,
    path_var: Option<&OsStr>,
    pathext_var: Option<&OsStr>,
) -> PathBuf {
    let has_separator = command.contains('\\') || command.contains('/');
    let has_extension = Path::new(command).extension().is_some();
    let exts = parse_pathext(pathext_var);

    if has_separator {
        let direct = PathBuf::from(command);
        if has_extension {
            return direct;
        }
        for ext in &exts {
            let candidate = PathBuf::from(format!("{command}{ext}"));
            if candidate.is_file() {
                return candidate;
            }
        }
        return direct;
    }

    if let Some(paths) = path_var {
        for dir in std::env::split_paths(paths) {
            if has_extension {
                let candidate = dir.join(command);
                if candidate.is_file() {
                    return candidate;
                }
            } else {
                for ext in &exts {
                    let candidate = dir.join(format!("{command}{ext}"));
                    if candidate.is_file() {
                        return candidate;
                    }
                }
            }
        }
    }

    PathBuf::from(command)
}

#[cfg(any(windows, test))]
fn resolve_windows_stdio_command(
    command: &str,
    args: &[String],
    path_var: Option<&OsStr>,
    pathext_var: Option<&OsStr>,
) -> ResolvedStdioCommand {
    let resolved = resolve_windows_executable(command, path_var, pathext_var);
    if is_windows_batch_path(&resolved) {
        let mut wrapped_args = Vec::with_capacity(args.len() + 2);
        wrapped_args.push(OsString::from("/C"));
        wrapped_args.push(resolved.into_os_string());
        wrapped_args.extend(args.iter().map(OsString::from));
        ResolvedStdioCommand {
            program: OsString::from("cmd.exe"),
            args: wrapped_args,
        }
    } else {
        ResolvedStdioCommand {
            program: resolved.into_os_string(),
            args: args.iter().map(OsString::from).collect(),
        }
    }
}

#[cfg(windows)]
fn env_lookup_ci<'a>(env: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    env.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

fn build_stdio_command(command: &str, args: &[String], env: &BTreeMap<String, String>) -> Command {
    #[cfg(windows)]
    {
        let path_var = env_lookup_ci(env, "PATH")
            .map(OsString::from)
            .or_else(|| std::env::var_os("PATH"));
        let pathext_var = env_lookup_ci(env, "PATHEXT")
            .map(OsString::from)
            .or_else(|| std::env::var_os("PATHEXT"));
        let resolved = resolve_windows_stdio_command(
            command,
            args,
            path_var.as_deref(),
            pathext_var.as_deref(),
        );
        let mut cmd = Command::new(&resolved.program);
        cmd.args(&resolved.args)
            .envs(env)
            .creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new(command);
        cmd.args(args).envs(env);
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_resolves_bare_npx_to_cmd_and_wraps_in_cmd_exe() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Simulate Windows Node/npm layout where both extensionless `npx` and `npx.cmd` exist.
        std::fs::write(dir.path().join("npx"), "#!/bin/sh\n").expect("write shim");
        let cmd_path = dir.path().join("npx.cmd");
        std::fs::write(&cmd_path, "@echo off\r\n").expect("write cmd");

        let path_var = std::env::join_paths([dir.path()]).expect("join PATH");
        let pathext = OsStr::new(".COM;.EXE;.BAT;.CMD");
        let args = vec![
            "-y".to_owned(),
            "@modelcontextprotocol/server-filesystem".to_owned(),
        ];

        let resolved = resolve_windows_stdio_command("npx", &args, Some(&path_var), Some(pathext));
        assert_eq!(resolved.program, OsString::from("cmd.exe"));
        assert_eq!(
            resolved.args,
            vec![
                OsString::from("/C"),
                cmd_path.into_os_string(),
                OsString::from("-y"),
                OsString::from("@modelcontextprotocol/server-filesystem"),
            ]
        );
    }

    #[test]
    fn windows_wraps_explicit_bat_path_in_cmd_exe() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bat_path = dir.path().join("server.bat");
        std::fs::write(&bat_path, "@echo off\r\n").expect("write bat");
        let bat_str = bat_path.to_string_lossy().into_owned();
        let args = vec!["--stdio".to_owned()];

        let resolved = resolve_windows_stdio_command(&bat_str, &args, None, None);
        assert_eq!(resolved.program, OsString::from("cmd.exe"));
        assert_eq!(
            resolved.args,
            vec![
                OsString::from("/C"),
                bat_path.into_os_string(),
                OsString::from("--stdio"),
            ]
        );
    }

    #[test]
    fn windows_does_not_wrap_resolved_or_explicit_exe_in_cmd_exe() {
        let dir = tempfile::tempdir().expect("tempdir");
        let uvx_exe = dir.path().join("uvx.exe");
        std::fs::write(&uvx_exe, b"MZ").expect("write exe");

        let path_var = std::env::join_paths([dir.path()]).expect("join PATH");
        let args = vec!["mcp-server-fetch".to_owned()];

        let resolved_bare = resolve_windows_stdio_command("uvx", &args, Some(&path_var), None);
        assert_eq!(resolved_bare.program, uvx_exe.into_os_string());
        assert_eq!(resolved_bare.args, vec![OsString::from("mcp-server-fetch")]);

        let resolved_explicit =
            resolve_windows_stdio_command("node.exe", &["server.js".to_owned()], None, None);
        assert_eq!(resolved_explicit.program, OsString::from("node.exe"));
        assert_eq!(resolved_explicit.args, vec![OsString::from("server.js")]);
    }

    #[test]
    fn windows_missing_bare_command_falls_back_directly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path_var = std::env::join_paths([dir.path()]).expect("join PATH");
        let resolved =
            resolve_windows_stdio_command("definitely-missing-mcp", &[], Some(&path_var), None);
        assert_eq!(resolved.program, OsString::from("definitely-missing-mcp"));
        assert!(resolved.args.is_empty());
    }
}
