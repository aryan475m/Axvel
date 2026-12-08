//! Strongly typed RPC DTOs and method definitions for `mcp.*` and `skills.*`.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::jsonrpc::RpcMethod;
use crate::methods::AckResult;

const fn default_true() -> bool {
    true
}

/// Configuration persistence scope for MCP servers and progressive skills.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConfigScope {
    /// User-global configuration under `~/.axvel/`.
    #[default]
    Global,
    /// Project-local configuration under `<workspace>/.axvel/`.
    Workspace,
}

/// Transport protocol for a managed MCP server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum McpTransportKind {
    /// Local child process speaking NDJSON JSON-RPC 2.0 over stdin/stdout.
    #[default]
    Stdio,
    /// Streamable HTTP endpoint accepting JSON-RPC 2.0 POST requests.
    Http,
    /// Server-Sent Events / Streamable HTTP endpoint alias.
    Sse,
}

impl McpTransportKind {
    /// Canonical string representation used in config and UI badges.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
        }
    }
}

/// Runtime lifecycle status for an MCP server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum McpServerState {
    /// Initialized and ready for `tools/call`.
    Connected,
    /// Not currently connected (idle or disabled).
    #[default]
    Disconnected,
    /// Failed to start, connect, or respond within timeout.
    Error,
}

/// Key-value metadata returned by `mcp.list` (secret values are always masked/omitted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct McpKeyValueDto {
    /// Environment variable or HTTP header name.
    pub key: String,
    /// Plaintext value when `is_secret == false`; always `None` when `is_secret == true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Whether this entry is stored in the OS keyring rather than plaintext config.
    #[serde(default)]
    pub is_secret: bool,
    /// Whether a secret value is currently stored in the keyring for this key.
    #[serde(default)]
    pub has_secret: bool,
}

/// Key-value entry submitted to `mcp.upsert`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct McpKeyValueInput {
    /// Environment variable or HTTP header name.
    pub key: String,
    /// Value to persist; when `is_secret == true` and `None` or empty, an existing secret is preserved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Store the value in the OS keyring (`SecretStore`) instead of plaintext TOML config.
    #[serde(default)]
    pub is_secret: bool,
}

/// Discovered MCP tool summary returned inside [`McpServerDto`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpToolSummaryDto {
    /// Tool name reported by `tools/list`.
    pub name: String,
    /// Tool description reported by `tools/list`.
    pub description: String,
    /// JSON Schema for tool arguments.
    pub input_schema: Value,
    /// Concise human-readable summary of input schema parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_summary: Option<String>,
}

/// Configured MCP server entry and runtime state returned by `mcp.list` and mutations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpServerDto {
    /// Server identifier.
    pub name: String,
    /// Configuration scope (`global` or `workspace`).
    pub scope: ConfigScope,
    /// Transport protocol (`stdio`, `http`, or `sse`).
    pub transport: McpTransportKind,
    /// Legacy string transport kind (`"stdio"` or `"http"`/`"sse"`).
    pub transport_kind: String,
    /// Executable command (present for `stdio` transport).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Command-line arguments (present for `stdio` transport).
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment variables (secret entries have `value: None`).
    #[serde(default)]
    pub env: Vec<McpKeyValueDto>,
    /// Endpoint URL (present for `http`/`sse` transport).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// HTTP headers (secret entries have `value: None`).
    #[serde(default)]
    pub headers: Vec<McpKeyValueDto>,
    /// Whether the server is enabled.
    pub enabled: bool,
    /// Normalized lifecycle status (`connected`, `disconnected`, `error`).
    pub status: McpServerState,
    /// Whether the server is currently connected/initialized.
    pub connected: bool,
    /// Current schema cache version.
    pub schema_version: u64,
    /// Discovered/cached tool count.
    pub tool_count: usize,
    /// Discovered tools with descriptions and schemas.
    #[serde(default)]
    pub tools: Vec<McpToolSummaryDto>,
    /// Last startup/connection error, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// `mcp.list` RPC method.
pub struct McpList;

/// Parameters for `mcp.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct McpListParams {
    /// Optional workspace root to include `<workspace>/.axvel/config.toml` servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

/// Result of `mcp.list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpListResult {
    /// Configured MCP servers.
    pub servers: Vec<McpServerDto>,
}

impl RpcMethod for McpList {
    const METHOD: &'static str = "mcp.list";
    type Params = McpListParams;
    type Result = McpListResult;
}

/// `mcp.upsert` RPC method.
pub struct McpUpsert;

/// Parameters for `mcp.upsert`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct McpUpsertParams {
    /// Unique server name.
    pub name: String,
    /// Target persistence scope (`global` or `workspace`).
    #[serde(default)]
    pub scope: ConfigScope,
    /// Workspace root required when `scope == ConfigScope::Workspace`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// Transport protocol (`stdio`, `http`, or `sse`).
    pub transport: McpTransportKind,
    /// Executable command for `stdio` servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Command-line arguments for `stdio` servers.
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment variable entries (supports keyring secret refs).
    #[serde(default)]
    pub env: Vec<McpKeyValueInput>,
    /// Endpoint URL for `http`/`sse` servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// HTTP headers (supports keyring secret refs).
    #[serde(default)]
    pub headers: Vec<McpKeyValueInput>,
    /// Whether the server is enabled (defaults to `true`).
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl RpcMethod for McpUpsert {
    const METHOD: &'static str = "mcp.upsert";
    type Params = McpUpsertParams;
    type Result = McpServerDto;
}

/// `mcp.remove` RPC method.
pub struct McpRemove;

/// Parameters for `mcp.remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct McpRemoveParams {
    /// Server name to remove.
    pub name: String,
    /// Optional explicit scope; if omitted removes from workspace (if present) or global.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ConfigScope>,
    /// Workspace root for workspace-scoped servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

impl RpcMethod for McpRemove {
    const METHOD: &'static str = "mcp.remove";
    type Params = McpRemoveParams;
    type Result = AckResult;
}

/// `mcp.toggle` RPC method.
pub struct McpToggle;

/// Parameters for `mcp.toggle`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct McpToggleParams {
    /// Server name to enable or disable.
    pub name: String,
    /// Target enabled state.
    pub enabled: bool,
    /// Optional explicit scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ConfigScope>,
    /// Workspace root for workspace-scoped servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

impl RpcMethod for McpToggle {
    const METHOD: &'static str = "mcp.toggle";
    type Params = McpToggleParams;
    type Result = McpServerDto;
}

/// `mcp.test` RPC method.
pub struct McpTest;

/// Parameters for `mcp.test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct McpTestParams {
    /// Name of the MCP server to connect and probe via `tools/list`.
    #[serde(alias = "name")]
    pub server: String,
    /// Optional workspace root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

/// Result of `mcp.test`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpTestResult {
    /// Updated server snapshot including discovered tools and status.
    pub server: McpServerDto,
    /// Whether the probe succeeded.
    pub ok: bool,
    /// Probe duration in milliseconds.
    pub latency_ms: u64,
    /// Actionable error message if the probe failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl RpcMethod for McpTest {
    const METHOD: &'static str = "mcp.test";
    type Params = McpTestParams;
    type Result = McpTestResult;
}

/// `mcp.reload` RPC method.
pub struct McpReload;

/// Parameters for `mcp.reload`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct McpReloadParams {
    /// Optional single server name to reload; when omitted reloads all enabled servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// Optional workspace root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

/// Result of `mcp.reload`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpReloadResult {
    /// Updated server snapshots.
    pub servers: Vec<McpServerDto>,
}

impl RpcMethod for McpReload {
    const METHOD: &'static str = "mcp.reload";
    type Params = McpReloadParams;
    type Result = McpReloadResult;
}

/// `mcp.restart` RPC method (legacy alias for restarting a single MCP server).
pub struct McpRestart;

/// Parameters for `mcp.restart`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct McpRestartParams {
    /// Name of the MCP server to restart.
    pub server: String,
}

impl RpcMethod for McpRestart {
    const METHOD: &'static str = "mcp.restart";
    type Params = McpRestartParams;
    type Result = AckResult;
}

// ---------------------------------------------------------------------------
// skills.*
// ---------------------------------------------------------------------------

/// Discovered progressive skill descriptor returned by `skills.list` and mutations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillDto {
    /// Stable directory slug identifier (e.g. `"rust-lint"`).
    pub id: String,
    /// Human-readable skill name.
    pub name: String,
    /// Short description / trigger condition.
    pub description: String,
    /// Legacy alias for `description`.
    pub trigger: String,
    /// Discovery scope (`global` or `workspace`).
    pub scope: ConfigScope,
    /// Source `SKILL.md` path.
    pub path: PathBuf,
    /// Legacy alias for `path`.
    pub source_path: PathBuf,
    /// Whether this skill is enabled in active agent context.
    pub enabled: bool,
    /// Trigger keywords or tags from frontmatter.
    #[serde(default)]
    pub triggers: Vec<String>,
    /// Full Markdown instruction body (excluding frontmatter).
    pub body: String,
    /// Short single-line or excerpt preview of the body.
    pub preview: String,
}

/// Backwards-compatible type alias for [`SkillDto`].
pub type SkillPointerDto = SkillDto;

/// `skills.list` RPC method.
pub struct SkillsList;

/// Parameters for `skills.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillsListParams {
    /// Optional workspace root to include `<workspace>/.axvel/skills/*/SKILL.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

/// Result of `skills.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillsListResult {
    /// Discovered skills across global and workspace scopes.
    pub skills: Vec<SkillDto>,
}

impl RpcMethod for SkillsList {
    const METHOD: &'static str = "skills.list";
    type Params = SkillsListParams;
    type Result = SkillsListResult;
}

/// `skills.upsert` RPC method.
pub struct SkillsUpsert;

/// Parameters for `skills.upsert`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillsUpsertParams {
    /// Optional skill slug ID; if omitted derived from `name` and validated for safe paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Display name for the skill.
    pub name: String,
    /// Short description / trigger summary.
    pub description: String,
    /// Target scope (`global` or `workspace`).
    #[serde(default)]
    pub scope: ConfigScope,
    /// Workspace root required when `scope == ConfigScope::Workspace`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// Optional trigger keywords / tags.
    #[serde(default)]
    pub triggers: Vec<String>,
    /// Markdown instruction body.
    pub body: String,
    /// Whether the skill is enabled (defaults to `true`).
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl RpcMethod for SkillsUpsert {
    const METHOD: &'static str = "skills.upsert";
    type Params = SkillsUpsertParams;
    type Result = SkillDto;
}

/// `skills.toggle` RPC method.
pub struct SkillsToggle;

/// Parameters for `skills.toggle`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillsToggleParams {
    /// Skill identifier (directory slug or name).
    pub id: String,
    /// Target enabled state.
    pub enabled: bool,
    /// Target scope (`global` or `workspace`).
    #[serde(default)]
    pub scope: ConfigScope,
    /// Workspace root for workspace-scoped skills.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

impl RpcMethod for SkillsToggle {
    const METHOD: &'static str = "skills.toggle";
    type Params = SkillsToggleParams;
    type Result = SkillDto;
}

/// `skills.remove` RPC method.
pub struct SkillsRemove;

/// Parameters for `skills.remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillsRemoveParams {
    /// Skill identifier (directory slug).
    pub id: String,
    /// Target scope (`global` or `workspace`).
    #[serde(default)]
    pub scope: ConfigScope,
    /// Workspace root for workspace-scoped skills.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

impl RpcMethod for SkillsRemove {
    const METHOD: &'static str = "skills.remove";
    type Params = SkillsRemoveParams;
    type Result = AckResult;
}

/// `skills.reload` RPC method.
pub struct SkillsReload;

/// Parameters for `skills.reload`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillsReloadParams {
    /// Optional workspace root to rescan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

/// Result of `skills.reload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillsReloadResult {
    /// Newly added skill names.
    pub added: Vec<String>,
    /// Updated skill names.
    pub updated: Vec<String>,
    /// Removed skill names.
    pub removed: Vec<String>,
    /// Full refreshed skill list.
    #[serde(default)]
    pub skills: Vec<SkillDto>,
}

impl RpcMethod for SkillsReload {
    const METHOD: &'static str = "skills.reload";
    type Params = SkillsReloadParams;
    type Result = SkillsReloadResult;
}
