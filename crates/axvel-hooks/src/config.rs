//! Layered TOML hook configuration (`~/.axvel/config.toml` and `<workspace>/.axvel/config.toml`).

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::Path;
use std::str::FromStr;

use axvel_core::AxvelPaths;
use serde::{Deserialize, Serialize};

use crate::error::HookError;

const fn default_timeout_ms() -> u64 {
    10_000
}

/// Supported agent lifecycle hook events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum HookEvent {
    /// Fired when a session runtime is initialized.
    #[serde(alias = "session_start")]
    SessionStart,
    /// Fired before policy evaluation and execution of any tool call.
    #[serde(alias = "pre_tool_use")]
    PreToolUse,
    /// Fired after any tool call finishes.
    #[serde(alias = "post_tool_use")]
    PostToolUse,
    /// Fired before context compaction runs.
    #[serde(alias = "pre_compact")]
    PreCompact,
    /// Fired after `edit_file` or `write_file` mutates workspace file(s).
    #[serde(alias = "post_edit")]
    PostEdit,
    /// Fired when an agent turn ends (completed, failed, or cancelled).
    #[serde(alias = "stop")]
    Stop,
}

impl HookEvent {
    /// Canonical PascalCase event name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::PreCompact => "PreCompact",
            Self::PostEdit => "PostEdit",
            Self::Stop => "Stop",
        }
    }
}

impl fmt::Display for HookEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HookEvent {
    type Err = HookError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "SessionStart" | "session_start" => Ok(Self::SessionStart),
            "PreToolUse" | "pre_tool_use" => Ok(Self::PreToolUse),
            "PostToolUse" | "post_tool_use" => Ok(Self::PostToolUse),
            "PreCompact" | "pre_compact" => Ok(Self::PreCompact),
            "PostEdit" | "post_edit" => Ok(Self::PostEdit),
            "Stop" | "stop" => Ok(Self::Stop),
            other => Err(HookError::Config(format!("unknown hook event '{other}'"))),
        }
    }
}

/// Failure handling mode when a hook exits non-zero, times out, or produces invalid output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailMode {
    /// Warn and continue on hook failure (default for non-security hooks).
    #[default]
    Open,
    /// Treat hook failure/timeout as `deny`.
    Closed,
}

impl FailMode {
    /// Canonical lowercase name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
        }
    }
}

/// Configuration layer where a hook definition originated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookSource {
    /// Loaded from `~/.axvel/config.toml`.
    User,
    /// Loaded from `<workspace>/.axvel/config.toml`.
    Workspace,
}

impl HookSource {
    /// Canonical lowercase name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Workspace => "workspace",
        }
    }
}

/// Hook command specified either as an argv array or a shell command string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HookCommand {
    /// Explicit program and arguments (`["cargo", "fmt", "--check"]`).
    Argv(Vec<String>),
    /// Single shell command string executed via `cmd /C` (Windows) or `sh -c` (Unix).
    Shell(String),
}

impl HookCommand {
    /// Return a display/DTO representation of the command.
    #[must_use]
    pub fn as_display_vec(&self) -> Vec<String> {
        match self {
            Self::Argv(parts) => parts.clone(),
            Self::Shell(cmd) => vec![cmd.clone()],
        }
    }
}

/// Single `[[hooks.<event>]]` entry in TOML configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookDefinition {
    /// Human-readable hook name.
    pub name: String,
    /// Executable argv or shell command string.
    pub command: HookCommand,
    /// Optional glob matched against tool name or affected path(s).
    #[serde(default)]
    pub matcher: Option<String>,
    /// Execution timeout in milliseconds (default 10_000 ms).
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    /// Failure handling mode (`"open"` or `"closed"`, default `"open"`).
    #[serde(default)]
    pub fail_mode: FailMode,
}

/// Resolved hook definition annotated with its event and config source layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedHook {
    /// Lifecycle event this hook subscribes to.
    pub event: HookEvent,
    /// Hook specification.
    pub definition: HookDefinition,
    /// Config layer (`User` or `Workspace`).
    pub source: HookSource,
}

#[derive(Debug, Default, Deserialize)]
struct PartialHooksFile {
    #[serde(default)]
    hooks: BTreeMap<String, Vec<HookDefinition>>,
}

/// Load and merge hooks from `global_config` (`~/.axvel/config.toml`) and optional
/// `workspace_root` (`<workspace>/.axvel/config.toml`).
pub fn load_hooks(
    global_config: &Path,
    workspace_root: Option<&Path>,
) -> Result<Vec<ResolvedHook>, HookError> {
    let mut resolved = Vec::new();
    load_hooks_from_file(global_config, HookSource::User, &mut resolved)?;

    if let Some(ws) = workspace_root {
        let ws_cfg = AxvelPaths::workspace_config_file(ws);
        if ws_cfg != global_config {
            load_hooks_from_file(&ws_cfg, HookSource::Workspace, &mut resolved)?;
        }
    }

    Ok(resolved)
}

fn load_hooks_from_file(
    path: &Path,
    source: HookSource,
    out: &mut Vec<ResolvedHook>,
) -> Result<(), HookError> {
    if !path.is_file() {
        return Ok(());
    }
    let raw = fs::read_to_string(path)?;
    let parsed: PartialHooksFile = toml::from_str(&raw)
        .map_err(|err| HookError::Config(format!("invalid {}: {err}", path.display())))?;

    for (raw_event, defs) in parsed.hooks {
        let event = HookEvent::from_str(&raw_event)?;
        for definition in defs {
            if definition.name.trim().is_empty() {
                return Err(HookError::Config(format!(
                    "hook under [hooks.{raw_event}] in {} has empty name",
                    path.display()
                )));
            }
            out.push(ResolvedHook {
                event,
                definition,
                source,
            });
        }
    }
    Ok(())
}
