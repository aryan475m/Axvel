//! Model Context Protocol (MCP) host client supporting `stdio` and Streamable HTTP
//! transports, lazy `describe_tool` schema caching, health pings, and `call_tool` dispatch.

use std::collections::{BTreeMap, HashMap};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use axvel_protocol::jsonrpc::{JsonRpcNotification, JsonRpcRequest, JsonRpcResponse};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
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

    /// Register or replace an MCP server configuration.
    pub async fn add_server(&self, config: McpServerConfig) {
        let name = config.name.clone();
        let entry = Arc::new(Mutex::new(ServerEntry::new(config)));
        let mut guard = self.servers.lock().await;
        guard.insert(name, entry);
    }

    /// List status of all configured MCP servers.
    pub async fn list_servers(&self) -> Vec<McpServerStatus> {
        let entries: Vec<Arc<Mutex<ServerEntry>>> = {
            let guard = self.servers.lock().await;
            guard.values().cloned().collect()
        };
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let g = entry.lock().await;
            out.push(McpServerStatus {
                name: g.config.name.clone(),
                transport_kind: g.transport_kind().to_owned(),
                connected: g.connected,
                schema_version: g.schema_version,
                tool_count: g.cached_tools.len(),
                last_error: g.last_error.clone(),
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// Return all currently cached 1-line tool pointers sorted by `(server, tool)`.
    pub async fn list_pointers(&self) -> Vec<McpToolPointer> {
        let entries: Vec<Arc<Mutex<ServerEntry>>> = {
            let guard = self.servers.lock().await;
            guard.values().cloned().collect()
        };
        let mut out = Vec::new();
        for entry in entries {
            let g = entry.lock().await;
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

    /// Fetch (and cache) the full schema for `server.tool` lazily on first request.
    pub async fn describe_tool(
        &self,
        server: &str,
        tool: &str,
    ) -> Result<McpToolSchema, AgentError> {
        let entry = self.get_entry(server).await?;
        let mut g = entry.lock().await;

        if !g.schemas_fetched {
            self.ensure_connected(&mut g).await?;
            let resp = self.send_rpc(&mut g, "tools/list", Some(json!({}))).await?;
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
                        server: server.to_owned(),
                        tool: name.to_owned(),
                        description,
                        input_schema,
                        schema_version: version,
                    },
                );
            }
            g.schemas_fetched = true;
        }

        g.cached_tools.get(tool).cloned().ok_or_else(|| {
            AgentError::Mcp(format!("tool '{tool}' not found on MCP server '{server}'"))
        })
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
        if let Some(mut proc) = g.stdio.take() {
            let _ = proc.child.kill().await;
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
            if let Some(mut proc) = g.stdio.take() {
                let _ = proc.child.kill().await;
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
            let mut cmd = Command::new(command);
            cmd.args(args)
                .envs(env)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);

            let mut child = cmd.spawn().map_err(|err| {
                let msg = format!(
                    "failed to spawn MCP stdio server '{}': {err}",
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
            g.stdio = Some(StdioProcess {
                child,
                stdin,
                stdout: BufReader::new(stdout),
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
            g.last_error = Some(err.to_string());
            g.stdio = None;
            return Err(err);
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
                        g.connected = false;
                        return Err(AgentError::Mcp(format!(
                            "MCP stdio server '{}' closed stdout",
                            g.config.name
                        )));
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
