//! Layered TOML configuration (`defaults < global < workspace < AXVEL_* env < overrides`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use figment::Figment;
use figment::providers::{Env, Format, Serialized, Toml};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::paths::AxvelPaths;

/// Top-level Axvel configuration schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct AxvelConfig {
    /// Daemon process and IPC settings.
    pub daemon: DaemonConfig,
    /// Structured logging settings.
    pub logging: LoggingConfig,
    /// Local/remote inference defaults.
    pub inference: InferenceConfig,
    /// Interactive agent loop settings.
    pub agent: AgentConfig,
    /// 3-tier context engine & compaction budgets.
    pub context: ContextConfig,
    /// SQLite & event log retention settings.
    pub storage: StorageConfig,
    /// Language server pool & post-edit diagnostics settings.
    pub lsp: LspConfig,
    /// Multi-agent orchestrator concurrency and role-to-model routing settings.
    pub orchestrator: OrchestratorConfig,
    /// Headless CDP browser automation settings.
    pub browser: BrowserConfig,
    /// Managed MCP server definitions (`[mcp]`).
    pub mcp: McpConfig,
    /// Progressive skill enable/disable overrides (`[skills]`).
    pub skills: SkillsConfig,
}

/// Configured MCP server entry persisted under `[mcp.servers.<name>]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServerFileEntry {
    /// Transport protocol (`"stdio"`, `"http"`, or `"sse"`).
    pub transport: String,
    /// Executable path or command name for `stdio` servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Command-line arguments for `stdio` servers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Plaintext environment variables for `stdio` servers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Keyring secret references (`env_var_name -> keyring_key_ref`) for sensitive env vars.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secret_env: BTreeMap<String, String>,
    /// Endpoint URL for `http` / `sse` servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Plaintext HTTP headers for `http` / `sse` servers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Keyring secret references (`header_name -> keyring_key_ref`) for sensitive headers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secret_headers: BTreeMap<String, String>,
    /// Whether this server is enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for McpServerFileEntry {
    fn default() -> Self {
        Self {
            transport: "stdio".to_owned(),
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            secret_env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            secret_headers: BTreeMap::new(),
            enabled: true,
        }
    }
}

/// MCP server configuration section (`[mcp]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpConfig {
    /// Configured MCP servers keyed by server name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub servers: BTreeMap<String, McpServerFileEntry>,
}

/// Progressive skills configuration section (`[skills]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkillsConfig {
    /// List of disabled skill IDs in this config scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled: Vec<String>,
}

/// Headless CDP browser discovery, safety, and telemetry settings (`[browser]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserConfig {
    /// Optional explicit path to a Chromium-based browser executable.
    pub executable_path: Option<PathBuf>,
    /// Allow `file://` URLs in browser navigation (disabled by default for safety).
    pub allow_file_urls: bool,
    /// Default viewport width in pixels (default `1280`).
    pub default_viewport_width: u32,
    /// Default viewport height in pixels (default `800`).
    pub default_viewport_height: u32,
    /// Maximum console entries retained per browser session ring buffer (default `200`).
    pub max_console_entries: usize,
    /// Maximum network entries retained per browser session ring buffer (default `200`).
    pub max_network_entries: usize,
    /// Default timeout in milliseconds for browser launch and CDP operations (default `30000`).
    pub timeout_ms: u64,
}

impl Default for BrowserConfig {
    fn default() -> Self {
        Self {
            executable_path: None,
            allow_file_urls: false,
            default_viewport_width: 1280,
            default_viewport_height: 800,
            max_console_entries: 200,
            max_network_entries: 200,
            timeout_ms: 30_000,
        }
    }
}

/// Interactive agent execution settings (`[agent]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    /// Maximum reasoning/tool steps per interactive user turn (default 25).
    pub max_steps: usize,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self { max_steps: 25 }
    }
}

/// Daemon process configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonConfig {
    /// Logical socket/pipe name inside `run_dir`.
    pub socket_name: String,
    /// Hardware telemetry polling interval in milliseconds (default 1000 ms).
    pub telemetry_interval_ms: u64,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            socket_name: "axveld".to_owned(),
            telemetry_interval_ms: 1000,
        }
    }
}

/// Logging configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingConfig {
    /// Tracing filter directive (e.g. `"info,axvel=debug"`).
    pub level: String,
    /// Whether to write JSON logs to daily rolling files in `~/.axvel/logs/`.
    pub json_file: bool,
    /// Whether to also emit human-readable logs to stderr.
    pub stderr: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: "info".to_owned(),
            json_file: true,
            stderr: false,
        }
    }
}

/// Inference runtime & download defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InferenceConfig {
    /// Preferred local backend (`"auto"`, `"cuda"`, `"ovms"`, `"sycl"`, `"metal"`, `"rocm"`, `"vulkan"`, `"cpu"`).
    pub backend: String,
    /// Number of parallel range chunks when downloading model weights.
    pub download_chunks: usize,
    /// Maximum number of concurrent local inference slots.
    pub parallel_slots: u32,
}

impl Default for InferenceConfig {
    fn default() -> Self {
        Self {
            backend: "auto".to_owned(),
            download_chunks: 4,
            parallel_slots: 2,
        }
    }
}

/// Context window & compaction configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextConfig {
    /// Percentage of context window at which compaction triggers (default 75).
    pub compact_at_pct: u8,
    /// Hard ceiling percentage (default 90).
    pub hard_ceiling_pct: u8,
    /// Number of recent turns kept verbatim across compaction (default 4).
    pub keep_recent_turns: usize,
    /// Active context window token limit (default 32768).
    pub context_window: u32,
    /// Token budget for the Tier 1 Repo Map snapshot (default 2048).
    pub repo_map_budget_tokens: usize,
    /// Byte threshold above which tool output is spilled to the blob store (default 8192).
    pub spill_threshold_bytes: usize,
    /// Maximum agent reasoning/tool steps per user turn (default 25).
    pub max_steps_per_turn: usize,
    /// Maximum consecutive post-edit self-heal retries per turn (default 3).
    pub max_self_heal_retries: usize,
}

impl Default for ContextConfig {
    fn default() -> Self {
        Self {
            compact_at_pct: 75,
            hard_ceiling_pct: 90,
            keep_recent_turns: 4,
            context_window: 32_768,
            repo_map_budget_tokens: 2_048,
            spill_threshold_bytes: 8_192,
            max_steps_per_turn: 25,
            max_self_heal_retries: 3,
        }
    }
}

/// Storage & event log retention configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    /// Maximum number of rows retained in the SQLite `events` ring buffer.
    pub event_log_max_rows: usize,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            event_log_max_rows: 50_000,
        }
    }
}

const fn default_true() -> bool {
    true
}

/// Per-language server configuration override under `[lsp.servers.<language>]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LspServerOverride {
    /// Executable name or path for the language server.
    pub command: String,
    /// CLI arguments passed to the language server.
    pub args: Vec<String>,
    /// File extensions (without leading dot, lowercase) handled by this server.
    pub extensions: Vec<String>,
    /// Whether this server is enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for LspServerOverride {
    fn default() -> Self {
        Self {
            command: String::new(),
            args: Vec::new(),
            extensions: Vec::new(),
            enabled: true,
        }
    }
}

/// Language server pool & post-edit diagnostics configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LspConfig {
    /// Master switch for the LSP client pool (default true).
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Timeout in milliseconds waiting for post-edit diagnostics (default 2000 ms).
    pub diagnostics_timeout_ms: u64,
    /// Optional per-language server overrides keyed by language ID (`"rust"`, `"typescript"`, etc.).
    pub servers: BTreeMap<String, LspServerOverride>,
}

impl Default for LspConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            diagnostics_timeout_ms: 2_000,
            servers: BTreeMap::new(),
        }
    }
}

/// Multi-agent orchestrator concurrency and role-to-model routing settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrchestratorConfig {
    /// Maximum concurrent local inference slots (default 1 to avoid local RAM/VRAM thrashing).
    pub max_local_slots: usize,
    /// Maximum concurrent cloud inference slots (default 3).
    pub max_cloud_slots: usize,
    /// Default maximum debugger retry attempts per failed node (default 2).
    pub default_max_retries: u32,
    /// Maximum model/tool steps for the `Planner` role (default 20).
    pub planner_max_steps: usize,
    /// Maximum model/tool steps for the `Coder` role (default 40).
    pub coder_max_steps: usize,
    /// Maximum model/tool steps for the `Reviewer` role (default 25).
    pub reviewer_max_steps: usize,
    /// Maximum model/tool steps for the `Debugger` role (default 40).
    pub debugger_max_steps: usize,
    /// Optional role-to-model overrides (`"planner"`, `"coder"`, `"reviewer"`, `"debugger"` -> `"endpoint::model"` or `"model"`).
    pub role_models: BTreeMap<String, String>,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            max_local_slots: 1,
            max_cloud_slots: 3,
            default_max_retries: 2,
            planner_max_steps: 20,
            coder_max_steps: 40,
            reviewer_max_steps: 25,
            debugger_max_steps: 40,
            role_models: BTreeMap::new(),
        }
    }
}

impl OrchestratorConfig {
    /// Resolve the configured maximum step limit for an orchestrator role string.
    #[must_use]
    pub fn max_steps_for_role(&self, role: &str) -> usize {
        match role.trim().to_ascii_lowercase().as_str() {
            "planner" => self.planner_max_steps.max(1),
            "coder" | "executor" => self.coder_max_steps.max(1),
            "reviewer" => self.reviewer_max_steps.max(1),
            "debugger" => self.debugger_max_steps.max(1),
            _ => self.coder_max_steps.max(1),
        }
    }
}

impl AxvelConfig {
    /// Resolve effective interactive turn step limit, preferring `[agent] max_steps` when
    /// customized and otherwise falling back to `[context] max_steps_per_turn`.
    #[must_use]
    pub fn effective_agent_max_steps(&self) -> usize {
        if self.agent.max_steps != AgentConfig::default().max_steps {
            self.agent.max_steps.max(1)
        } else {
            self.context.max_steps_per_turn.max(1)
        }
    }
    /// Load layered configuration:
    /// built-in defaults < `~/.axvel/config.toml` < `<workspace>/.axvel/config.toml` < `AXVEL_*` env < `overrides`.
    pub fn load(
        paths: &AxvelPaths,
        workspace: Option<&Path>,
        overrides: Option<Figment>,
    ) -> Result<Self, CoreError> {
        let mut figment = Figment::from(Serialized::defaults(Self::default()));

        let global_file = paths.config_file();
        if global_file.exists() {
            figment = figment.merge(Toml::file(global_file));
        }

        if let Some(ws_root) = workspace {
            let ws_file = AxvelPaths::workspace_config_file(ws_root);
            if ws_file.exists() {
                figment = figment.merge(Toml::file(ws_file));
            }
        }

        figment = figment.merge(Env::prefixed("AXVEL_").split("__"));

        if let Some(extra) = overrides {
            figment = figment.merge(extra);
        }

        figment
            .extract()
            .map_err(|err| CoreError::Config(err.to_string()))
    }
}
