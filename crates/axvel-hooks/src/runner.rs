//! External lifecycle hook runner using JSON stdin/stdout with strict timeouts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axvel_protocol::events::DiagnosticItem;
use axvel_protocol::methods::{HookEntryDto, HookExecutionStatusDto};
use chrono::{DateTime, Utc};
use globset::Glob;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tracing::warn;

use crate::config::{FailMode, HookCommand, HookEvent, HookSource, ResolvedHook, load_hooks};
use crate::error::HookError;

const MAX_STDIO_BYTES: usize = 1024 * 1024;

/// Decision returned by a hook script or aggregated across a hook chain.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookDecision {
    /// Permit the operation to proceed.
    #[default]
    Allow,
    /// Block the operation with a reason.
    Deny,
    /// Allow the operation with modified tool arguments.
    Modify,
}

impl HookDecision {
    /// Canonical lowercase label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Modify => "modify",
        }
    }
}

/// Typed JSON payload piped to a hook command's `stdin`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookPayload {
    /// Lifecycle event name.
    pub event: HookEvent,
    /// Active session identifier, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Workspace root path string.
    pub workspace: String,
    /// Tool name (for `PreToolUse`, `PostToolUse`, `PostEdit`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Tool JSON arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    /// Affected workspace paths (normalized with `/` separators).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// Diagnostics produced after an edit, when available.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<DiagnosticItem>,
    /// Whether the underlying tool/turn succeeded (for `PostToolUse`, `PostEdit`, `Stop`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    /// Concise summary or stop status message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// Structured JSON response parsed from a hook's `stdout`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HookResponse {
    /// Hook decision (`"allow"`, `"deny"`, or `"modify"`).
    #[serde(default)]
    pub decision: HookDecision,
    /// Optional reason (primarily on `"deny"`).
    #[serde(default)]
    pub reason: Option<String>,
    /// Replacement tool arguments JSON object (when `decision == "modify"`).
    #[serde(default)]
    pub modified_args: Option<Value>,
    /// Informational or warning message surfaced into the tool result / logs.
    #[serde(default)]
    pub message: Option<String>,
}

/// Aggregated outcome across all matching hooks for an event.
#[derive(Debug, Clone)]
pub struct HookOutcome {
    /// Effective decision (`Allow`, `Modify`, or `Deny`).
    pub decision: HookDecision,
    /// Reason if denied.
    pub reason: Option<String>,
    /// Modified tool arguments if any hook returned `modify`.
    pub modified_args: Option<Value>,
    /// Informational or warning messages emitted by executed hooks.
    pub messages: Vec<String>,
    /// Names of hooks that ran for this event.
    pub executed_hooks: Vec<String>,
}

impl Default for HookOutcome {
    fn default() -> Self {
        Self {
            decision: HookDecision::Allow,
            reason: None,
            modified_args: None,
            messages: Vec::new(),
            executed_hooks: Vec::new(),
        }
    }
}

/// Recorded execution summary retained in memory for `hooks.list`.
#[derive(Debug, Clone)]
pub struct HookExecutionRecord {
    /// UTC timestamp of the last run.
    pub last_run_at: DateTime<Utc>,
    /// Outcome decision (`"allow"`, `"deny"`, `"modify"`, `"error"`, `"timeout"`).
    pub decision: String,
    /// Duration in milliseconds.
    pub duration_ms: u64,
    /// Optional reason or stderr detail.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct HookKey {
    event: String,
    name: String,
    source: String,
}

/// Executes external lifecycle hooks configured via TOML and records recent statuses.
pub struct HookRunner {
    global_config_path: Option<PathBuf>,
    static_hooks: Option<Vec<ResolvedHook>>,
    last_executions: Mutex<HashMap<HookKey, HookExecutionRecord>>,
}

impl Default for HookRunner {
    fn default() -> Self {
        Self::empty()
    }
}

impl HookRunner {
    /// Construct a runner reading global hooks from `global_config_path` and workspace hooks
    /// from `<workspace>/.axvel/config.toml` at runtime.
    #[must_use]
    pub fn new(global_config_path: PathBuf) -> Self {
        Self {
            global_config_path: Some(global_config_path),
            static_hooks: None,
            last_executions: Mutex::new(HashMap::new()),
        }
    }

    /// Construct a runner with no configured hooks (useful for tests).
    #[must_use]
    pub fn empty() -> Self {
        Self {
            global_config_path: None,
            static_hooks: Some(Vec::new()),
            last_executions: Mutex::new(HashMap::new()),
        }
    }

    /// Construct a runner with an explicit in-memory hook list (useful for unit/integration tests).
    #[must_use]
    pub fn with_static_hooks(hooks: Vec<ResolvedHook>) -> Self {
        Self {
            global_config_path: None,
            static_hooks: Some(hooks),
            last_executions: Mutex::new(HashMap::new()),
        }
    }

    /// List configured hooks for `(global_config, workspace)` annotated with latest execution status.
    pub fn list_hooks(&self, workspace: Option<&Path>) -> Result<Vec<HookEntryDto>, HookError> {
        let hooks = self.resolve_hooks(workspace)?;
        let exec_map = self
            .last_executions
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();

        Ok(hooks
            .into_iter()
            .map(|h| {
                let key = hook_key(&h);
                let last_execution = exec_map.get(&key).map(|rec| HookExecutionStatusDto {
                    last_run_at: rec.last_run_at,
                    decision: rec.decision.clone(),
                    duration_ms: rec.duration_ms,
                    reason: rec.reason.clone(),
                });
                HookEntryDto {
                    event: h.event.as_str().to_owned(),
                    name: h.definition.name,
                    command: h.definition.command.as_display_vec(),
                    matcher: h.definition.matcher,
                    timeout_ms: h.definition.timeout_ms,
                    fail_mode: h.definition.fail_mode.as_str().to_owned(),
                    source: h.source.as_str().to_owned(),
                    last_execution,
                }
            })
            .collect())
    }

    /// Execute all hooks subscribed to `payload.event` matching `tool` / `paths` inside `workspace`.
    pub async fn run_event(&self, workspace: &Path, mut payload: HookPayload) -> HookOutcome {
        let hooks = match self.resolve_hooks(Some(workspace)) {
            Ok(h) => h,
            Err(err) => {
                warn!("failed to load hooks config: {err}");
                return HookOutcome {
                    messages: vec![format!("hook config error: {err}")],
                    ..HookOutcome::default()
                };
            }
        };

        let mut outcome = HookOutcome::default();

        for hook in hooks {
            if hook.event != payload.event {
                continue;
            }
            if !hook_matches(&hook, &payload) {
                continue;
            }

            outcome.executed_hooks.push(hook.definition.name.clone());
            let started = Instant::now();
            let res = execute_single_hook(workspace, &hook, &payload).await;
            let duration_ms = started.elapsed().as_millis() as u64;

            match res {
                Ok(resp) => {
                    let msg = resp.message.clone().filter(|m| !m.trim().is_empty());
                    if let Some(m) = msg.clone() {
                        outcome
                            .messages
                            .push(format!("[hook:{}] {m}", hook.definition.name));
                    }

                    self.record_execution(
                        &hook,
                        HookExecutionRecord {
                            last_run_at: Utc::now(),
                            decision: resp.decision.as_str().to_owned(),
                            duration_ms,
                            reason: resp.reason.clone().or(msg),
                        },
                    );

                    match resp.decision {
                        HookDecision::Allow => {}
                        HookDecision::Modify => {
                            if let Some(new_args) = resp.modified_args {
                                payload.args = Some(new_args.clone());
                                outcome.modified_args = Some(new_args);
                                outcome.decision = HookDecision::Modify;
                            }
                        }
                        HookDecision::Deny => {
                            let reason = resp.reason.or(resp.message).unwrap_or_else(|| {
                                format!("denied by hook '{}'", hook.definition.name)
                            });
                            outcome.decision = HookDecision::Deny;
                            outcome.reason = Some(reason);
                            return outcome;
                        }
                    }
                }
                Err(failure) => {
                    let (decision_label, reason_msg) = match failure {
                        HookExecFailure::TimedOut(ms) => (
                            "timeout".to_owned(),
                            format!("hook '{}' timed out after {ms} ms", hook.definition.name),
                        ),
                        HookExecFailure::Failed(msg) => ("error".to_owned(), msg),
                    };

                    self.record_execution(
                        &hook,
                        HookExecutionRecord {
                            last_run_at: Utc::now(),
                            decision: decision_label,
                            duration_ms,
                            reason: Some(reason_msg.clone()),
                        },
                    );

                    match hook.definition.fail_mode {
                        FailMode::Closed => {
                            outcome.decision = HookDecision::Deny;
                            outcome.reason = Some(reason_msg);
                            return outcome;
                        }
                        FailMode::Open => {
                            warn!(
                                hook = %hook.definition.name,
                                event = %hook.event,
                                "{reason_msg} (fail_mode=open; continuing)"
                            );
                            outcome.messages.push(format!(
                                "[hook:{} warning] {reason_msg}",
                                hook.definition.name
                            ));
                        }
                    }
                }
            }
        }

        outcome
    }

    fn resolve_hooks(&self, workspace: Option<&Path>) -> Result<Vec<ResolvedHook>, HookError> {
        if let Some(ref static_list) = self.static_hooks {
            return Ok(static_list.clone());
        }
        if let Some(ref global_cfg) = self.global_config_path {
            return load_hooks(global_cfg, workspace);
        }
        Ok(Vec::new())
    }

    fn record_execution(&self, hook: &ResolvedHook, rec: HookExecutionRecord) {
        if let Ok(mut guard) = self.last_executions.lock() {
            guard.insert(hook_key(hook), rec);
        }
    }
}

fn hook_key(h: &ResolvedHook) -> HookKey {
    HookKey {
        event: h.event.as_str().to_owned(),
        name: h.definition.name.clone(),
        source: h.source.as_str().to_owned(),
    }
}

fn hook_matches(hook: &ResolvedHook, payload: &HookPayload) -> bool {
    let Some(ref raw_matcher) = hook.definition.matcher else {
        return true;
    };
    let trimmed = raw_matcher.trim();
    if trimmed.is_empty() || trimmed == "*" {
        return true;
    }

    let normalized = trimmed.replace('\\', "/");
    let Ok(glob) = Glob::new(&normalized) else {
        warn!(
            hook = %hook.definition.name,
            matcher = %trimmed,
            "invalid hook matcher glob; treating as non-matching"
        );
        return false;
    };
    let matcher = glob.compile_matcher();

    if let Some(ref tool) = payload.tool
        && matcher.is_match(tool)
    {
        return true;
    }

    for path in &payload.paths {
        let norm_path = path.replace('\\', "/");
        if matcher.is_match(&norm_path) {
            return true;
        }
        if let Some(file_name) = Path::new(&norm_path).file_name().and_then(|n| n.to_str())
            && matcher.is_match(file_name)
        {
            return true;
        }
    }

    false
}

enum HookExecFailure {
    TimedOut(u64),
    Failed(String),
}

async fn execute_single_hook(
    workspace: &Path,
    hook: &ResolvedHook,
    payload: &HookPayload,
) -> Result<HookResponse, HookExecFailure> {
    let mut cmd = build_command(&hook.definition.command, workspace, &hook.definition.name)
        .map_err(|e| HookExecFailure::Failed(e.to_string()))?;

    let mut child = cmd.spawn().map_err(|e| {
        HookExecFailure::Failed(format!("failed to spawn '{}': {e}", hook.definition.name))
    })?;

    let payload_bytes = serde_json::to_vec(payload)
        .map_err(|e| HookExecFailure::Failed(format!("serialize hook payload: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&payload_bytes).await;
        let _ = stdin.write_all(b"\n").await;
        let _ = stdin.flush().await;
        drop(stdin);
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_task = tokio::spawn(async move { read_capped(stdout_pipe).await });
    let stderr_task = tokio::spawn(async move { read_capped(stderr_pipe).await });

    let timeout_ms = hook.definition.timeout_ms.max(1);
    let wait_res = tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait()).await;

    let status = match wait_res {
        Ok(Ok(status)) => status,
        Ok(Err(err)) => {
            stdout_task.abort();
            stderr_task.abort();
            return Err(HookExecFailure::Failed(format!("wait failed: {err}")));
        }
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            stdout_task.abort();
            stderr_task.abort();
            return Err(HookExecFailure::TimedOut(timeout_ms));
        }
    };

    let stdout_bytes = stdout_task.await.unwrap_or_default();
    let stderr_bytes = stderr_task.await.unwrap_or_default();
    let stdout_text = String::from_utf8_lossy(&stdout_bytes).trim().to_owned();
    let stderr_text = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();

    if !status.success() {
        let detail = if !stderr_text.is_empty() {
            stderr_text
        } else if !stdout_text.is_empty() {
            stdout_text
        } else {
            format!(
                "hook '{}' exited with status {}",
                hook.definition.name,
                status
                    .code()
                    .map_or_else(|| "signal".to_owned(), |c| c.to_string())
            )
        };
        return Err(HookExecFailure::Failed(detail));
    }

    if stdout_text.is_empty() {
        return Ok(HookResponse {
            decision: HookDecision::Allow,
            ..HookResponse::default()
        });
    }

    serde_json::from_str::<HookResponse>(&stdout_text).map_err(|err| {
        HookExecFailure::Failed(format!(
            "hook '{}' returned invalid JSON on stdout: {err}",
            hook.definition.name
        ))
    })
}

fn build_command(
    command: &HookCommand,
    workspace: &Path,
    hook_name: &str,
) -> Result<Command, HookError> {
    let mut cmd = match command {
        HookCommand::Argv(parts) => {
            let Some((prog, args)) = parts.split_first() else {
                return Err(HookError::Spawn {
                    name: hook_name.to_owned(),
                    message: "empty argv command".to_owned(),
                });
            };
            let mut c = Command::new(prog);
            c.args(args);
            c
        }
        HookCommand::Shell(shell_cmd) => {
            if shell_cmd.trim().is_empty() {
                return Err(HookError::Spawn {
                    name: hook_name.to_owned(),
                    message: "empty shell command".to_owned(),
                });
            }
            #[cfg(windows)]
            let c = {
                let mut c = Command::new("cmd");
                c.args(["/C", shell_cmd]);
                c
            };
            #[cfg(not(windows))]
            let c = {
                let mut c = Command::new("sh");
                c.args(["-c", shell_cmd]);
                c
            };
            c
        }
    };

    cmd.current_dir(workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    Ok(cmd)
}

async fn read_capped<R: AsyncRead + Unpin>(pipe: Option<R>) -> Vec<u8> {
    let Some(reader) = pipe else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    let mut limited = reader.take(MAX_STDIO_BYTES as u64);
    let _ = limited.read_to_end(&mut buf).await;
    buf
}

/// Construct a [`ResolvedHook`] entry directly (handy for tests).
#[must_use]
pub fn make_static_hook(
    event: HookEvent,
    definition: crate::config::HookDefinition,
    source: HookSource,
) -> ResolvedHook {
    ResolvedHook {
        event,
        definition,
        source,
    }
}
