//! Event topics, lossless event envelope, and typed event payloads.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::browser::{BrowserConsoleEntryDto, BrowserNetworkEntryDto};
use crate::error::ProtocolError;
use crate::ids::{ApprovalId, CheckpointId, SessionId, ToolCallId, TurnId, WorkspaceId};
use crate::orchestrator::{
    ArtifactStatusDto, ArtifactSummaryDto, OrchestrationRunDto, SlotUtilizationDto, TaskNodeDto,
};

/// All daemon event topics emitted on the lossless event bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum EventTopic {
    /// An agent turn started.
    #[serde(rename = "turn.started")]
    TurnStarted,
    /// An agent turn completed successfully.
    #[serde(rename = "turn.completed")]
    TurnCompleted,
    /// An agent turn terminated with an error.
    #[serde(rename = "turn.failed")]
    TurnFailed,
    /// Incremental assistant text chunk.
    #[serde(rename = "message.delta")]
    MessageDelta,
    /// Incremental reasoning/thinking chunk.
    #[serde(rename = "reasoning.delta")]
    ReasoningDelta,
    /// A tool execution started.
    #[serde(rename = "tool.started")]
    ToolStarted,
    /// A tool execution finished.
    #[serde(rename = "tool.finished")]
    ToolFinished,
    /// Policy requires interactive user approval for a tool call.
    #[serde(rename = "approval.requested")]
    ApprovalRequested,
    /// Context window token budget telemetry.
    #[serde(rename = "context.usage")]
    ContextUsage,
    /// Context compaction checkpoint completed.
    #[serde(rename = "compaction.completed")]
    CompactionCompleted,
    /// A workspace/chat checkpoint was created.
    #[serde(rename = "checkpoint.created")]
    CheckpointCreated,
    /// A versioned artifact was created.
    #[serde(rename = "artifact.created")]
    ArtifactCreated,
    /// An artifact was created or updated.
    #[serde(rename = "artifact.updated")]
    ArtifactUpdated,
    /// An orchestrator task changed state.
    #[serde(rename = "task.updated")]
    TaskUpdated,
    /// An orchestration run changed state.
    #[serde(rename = "orchestrator.run_updated")]
    OrchestratorRunUpdated,
    /// An orchestration task node changed state.
    #[serde(rename = "orchestrator.node_updated")]
    OrchestratorNodeUpdated,
    /// Live hardware utilization sample.
    #[serde(rename = "hw.telemetry")]
    HwTelemetry,
    /// Model or runtime download progress update.
    #[serde(rename = "download.progress")]
    DownloadProgress,
    /// Supervised runtime lifecycle state changed.
    #[serde(rename = "runtime.state")]
    RuntimeState,
    /// Supervised runtime log line.
    #[serde(rename = "runtime.log")]
    RuntimeLog,
    /// LSP or compiler diagnostics updated.
    #[serde(rename = "diagnostics.updated")]
    DiagnosticsUpdated,
    /// Interactive PTY terminal output chunk (base64-encoded).
    #[serde(rename = "terminal.output")]
    TerminalOutput,
    /// Interactive PTY terminal session exited.
    #[serde(rename = "terminal.exit")]
    TerminalExit,
    /// Session metadata (such as title) was updated.
    #[serde(rename = "session.updated")]
    SessionUpdated,
    /// Browser page state or active status changed.
    #[serde(rename = "browser.updated")]
    BrowserUpdated,
    /// A browser console log or exception entry was captured.
    #[serde(rename = "browser.console_entry")]
    BrowserConsoleEntry,
    /// A browser network response or failure entry was captured.
    #[serde(rename = "browser.network_entry")]
    BrowserNetworkEntry,
    /// Active workspace context changed.
    #[serde(rename = "workspace.changed")]
    WorkspaceChanged,
}

impl EventTopic {
    /// Canonical dotted topic string used on the wire and in SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TurnStarted => "turn.started",
            Self::TurnCompleted => "turn.completed",
            Self::TurnFailed => "turn.failed",
            Self::MessageDelta => "message.delta",
            Self::ReasoningDelta => "reasoning.delta",
            Self::ToolStarted => "tool.started",
            Self::ToolFinished => "tool.finished",
            Self::ApprovalRequested => "approval.requested",
            Self::ContextUsage => "context.usage",
            Self::CompactionCompleted => "compaction.completed",
            Self::CheckpointCreated => "checkpoint.created",
            Self::ArtifactCreated => "artifact.created",
            Self::ArtifactUpdated => "artifact.updated",
            Self::TaskUpdated => "task.updated",
            Self::OrchestratorRunUpdated => "orchestrator.run_updated",
            Self::OrchestratorNodeUpdated => "orchestrator.node_updated",
            Self::HwTelemetry => "hw.telemetry",
            Self::DownloadProgress => "download.progress",
            Self::RuntimeState => "runtime.state",
            Self::RuntimeLog => "runtime.log",
            Self::DiagnosticsUpdated => "diagnostics.updated",
            Self::TerminalOutput => "terminal.output",
            Self::TerminalExit => "terminal.exit",
            Self::SessionUpdated => "session.updated",
            Self::BrowserUpdated => "browser.updated",
            Self::BrowserConsoleEntry => "browser.console_entry",
            Self::BrowserNetworkEntry => "browser.network_entry",
            Self::WorkspaceChanged => "workspace.changed",
        }
    }
}

impl fmt::Display for EventTopic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for EventTopic {
    type Err = ProtocolError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "turn.started" => Ok(Self::TurnStarted),
            "turn.completed" => Ok(Self::TurnCompleted),
            "turn.failed" => Ok(Self::TurnFailed),
            "message.delta" => Ok(Self::MessageDelta),
            "reasoning.delta" => Ok(Self::ReasoningDelta),
            "tool.started" => Ok(Self::ToolStarted),
            "tool.finished" => Ok(Self::ToolFinished),
            "approval.requested" => Ok(Self::ApprovalRequested),
            "context.usage" => Ok(Self::ContextUsage),
            "compaction.completed" => Ok(Self::CompactionCompleted),
            "checkpoint.created" => Ok(Self::CheckpointCreated),
            "artifact.created" => Ok(Self::ArtifactCreated),
            "artifact.updated" => Ok(Self::ArtifactUpdated),
            "task.updated" => Ok(Self::TaskUpdated),
            "orchestrator.run_updated" => Ok(Self::OrchestratorRunUpdated),
            "orchestrator.node_updated" => Ok(Self::OrchestratorNodeUpdated),
            "hw.telemetry" => Ok(Self::HwTelemetry),
            "download.progress" => Ok(Self::DownloadProgress),
            "runtime.state" => Ok(Self::RuntimeState),
            "runtime.log" => Ok(Self::RuntimeLog),
            "diagnostics.updated" => Ok(Self::DiagnosticsUpdated),
            "terminal.output" => Ok(Self::TerminalOutput),
            "terminal.exit" => Ok(Self::TerminalExit),
            "session.updated" => Ok(Self::SessionUpdated),
            "browser.updated" => Ok(Self::BrowserUpdated),
            "browser.console_entry" => Ok(Self::BrowserConsoleEntry),
            "browser.network_entry" => Ok(Self::BrowserNetworkEntry),
            "workspace.changed" => Ok(Self::WorkspaceChanged),
            _ => Err(ProtocolError::UnknownEventTopic(s.to_owned())),
        }
    }
}

/// Lossless event envelope with monotonic sequence number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EventEnvelope {
    /// Monotonically increasing sequence number assigned by the event log.
    pub seq: u64,
    /// UTC timestamp when the event was emitted.
    pub ts: DateTime<Utc>,
    /// Optional owning session for session-scoped events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// Event topic identifier.
    pub topic: EventTopic,
    /// Topic-specific JSON payload.
    pub data: Value,
}

/// Payload for `message.delta` and `reasoning.delta`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MessageDeltaData {
    /// Incremental UTF-8 text fragment.
    pub text: String,
}

/// Payload for `tool.started`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ToolStartedData {
    /// Tool call identifier.
    pub call_id: ToolCallId,
    /// Tool name.
    pub name: String,
    /// Parsed tool arguments.
    pub args: Value,
}

/// Payload for `tool.finished`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ToolFinishedData {
    /// Tool call identifier.
    pub call_id: ToolCallId,
    /// Whether execution succeeded.
    pub ok: bool,
    /// Truncated summary for display.
    pub summary: String,
    /// Optional content-addressed blob hash if full output spilled to disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    /// Post-edit LSP error count on the modified file(s), when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lsp_errors: Option<usize>,
    /// Post-edit LSP warning count on the modified file(s), when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lsp_warnings: Option<usize>,
    /// Lifecycle hook names that executed around this tool call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks_ran: Vec<String>,
}

/// Risk classification surfaced on approval prompts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    /// Low-impact read or reversible action.
    Low,
    /// Workspace write or local execution.
    Medium,
    /// Destructive, privileged, or external network operation.
    High,
}

/// Payload for `approval.requested`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ApprovalRequestedData {
    /// Approval request identifier.
    pub request_id: ApprovalId,
    /// Tool requesting approval.
    pub tool: String,
    /// Tool call arguments.
    pub args: Value,
    /// Policy reason triggering the prompt.
    pub reason: String,
    /// Assessed risk level.
    pub risk: RiskLevel,
}

/// Payload for `context.usage`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ContextUsageData {
    /// Tokens consumed by tier 1 (frozen prefix).
    pub prefix: u32,
    /// Tokens consumed by tier 2 (compaction checkpoint).
    pub compaction: u32,
    /// Tokens consumed by tier 3 (active tail).
    pub tail: u32,
    /// Active context limit in tokens.
    pub limit: u32,
    /// Reported KV/prompt cache hit ratio (`0.0..=1.0`).
    pub cache_hit_ratio: f32,
}

/// Payload for `download.progress`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DownloadProgressData {
    /// Download identifier.
    #[serde(default)]
    pub download_id: String,
    /// Hugging Face repository identifier.
    #[serde(default)]
    pub repo: String,
    /// Model filename.
    #[serde(default)]
    pub file: String,
    /// Lifecycle status (`"downloading"`, `"verifying"`, `"completed"`, `"cancelled"`, `"failed"`).
    #[serde(default)]
    pub status: String,
    /// Bytes downloaded so far.
    pub bytes: u64,
    /// Total expected bytes, if known.
    pub total: Option<u64>,
    /// Throughput in bytes per second.
    pub rate: f64,
    /// Error message when `status == "failed"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Payload for `runtime.state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RuntimeStateData {
    /// Runtime identifier (e.g. `"llama-server"`).
    pub runtime_id: String,
    /// Current lifecycle status (e.g. `"starting"`, `"ready"`, `"stopped"`, `"failed"`).
    pub state: String,
    /// Optional detail or exit reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Payload for `runtime.log`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RuntimeLogData {
    /// Runtime identifier (e.g. `"llama-server"`).
    pub runtime_id: String,
    /// Captured stdout/stderr log line.
    pub line: String,
}

/// Payload for `task.updated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TaskUpdatedData {
    /// Task identifier.
    pub task_id: String,
    /// Role handling this task (`"planner"`, `"executor"`, `"coder"`).
    pub role: String,
    /// Execution phase (`"plan"`, `"execute"`).
    pub phase: String,
    /// Task status (`"running"`, `"completed"`, `"failed"`).
    pub status: String,
    /// Short task title or summary.
    pub title: String,
}

/// Payload for `artifact.created`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactCreatedData {
    /// Summary of the newly created artifact.
    pub artifact: ArtifactSummaryDto,
}

/// Payload for `artifact.updated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactUpdatedData {
    /// Artifact identifier.
    pub artifact_id: String,
    /// Artifact kind (`"plan"`, `"diff"`, etc.).
    pub kind: String,
    /// Artifact title.
    pub title: String,
    /// Artifact content body.
    pub body: String,
    /// Optional owning orchestration run identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// Optional owning task node identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    /// Latest version number when backed by `axvel-artifacts`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    /// Current artifact review status when backed by `axvel-artifacts`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ArtifactStatusDto>,
    /// BLAKE3 digest of the latest version when backed by `axvel-artifacts`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_hash: Option<String>,
}

/// Payload for `orchestrator.run_updated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorRunUpdatedData {
    /// Updated orchestration run.
    pub run: OrchestrationRunDto,
    /// Live global inference slot utilization.
    pub slots: SlotUtilizationDto,
}

/// Payload for `orchestrator.node_updated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorNodeUpdatedData {
    /// Owning run identifier.
    pub run_id: String,
    /// Owning session identifier.
    pub session_id: String,
    /// Updated task node.
    pub node: TaskNodeDto,
    /// Live global inference slot utilization.
    pub slots: SlotUtilizationDto,
}

/// Payload for `turn.started`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TurnStartedData {
    /// Turn identifier.
    pub turn_id: TurnId,
    /// 1-based turn index within the session.
    pub idx: u32,
}

/// Payload for `turn.completed`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TurnCompletedData {
    /// Turn identifier.
    pub turn_id: TurnId,
    /// Final turn status (`"completed"`).
    pub status: String,
    /// Optional serialized token usage summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Value>,
}

/// Payload for `turn.failed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TurnFailedData {
    /// Turn identifier.
    pub turn_id: TurnId,
    /// Error summary.
    pub error: String,
    /// Whether the failure resulted from explicit cancellation.
    pub cancelled: bool,
}

/// Payload for `compaction.completed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CompactionCompletedData {
    /// Highest message sequence number included in the compaction checkpoint.
    pub upto_seq: u64,
    /// Estimated prompt tokens before compaction.
    pub tokens_before: u32,
    /// Estimated prompt tokens after compaction.
    pub tokens_after: u32,
}

/// Payload for `checkpoint.created`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CheckpointCreatedData {
    /// Checkpoint identifier.
    pub checkpoint_id: CheckpointId,
    /// Associated turn identifier, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    /// Message sequence number captured by this checkpoint.
    pub msg_seq: u64,
    /// Checkpoint kind (`"turn"`, `"pre_rewind"`, `"manual"`).
    pub kind: String,
}

/// Payload for `terminal.output`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalOutputData {
    /// Terminal session identifier.
    pub id: String,
    /// Base64-encoded raw output bytes from the PTY.
    pub data_b64: String,
}

/// Payload for `terminal.exit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalExitData {
    /// Terminal session identifier.
    pub id: String,
    /// Process exit code if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

/// Payload for `session.updated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionUpdatedData {
    /// Updated session identifier.
    pub session_id: SessionId,
    /// Updated human-readable session title.
    pub title: String,
    /// Timestamp of the update.
    pub updated_at: DateTime<Utc>,
}

/// Normalized LSP/compiler diagnostic severity.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    /// Fatal compile or type error.
    Error,
    /// Non-fatal compiler or lint warning.
    Warning,
    /// Informational diagnostic.
    Info,
    /// Subtle editor hint.
    Hint,
}

/// Single normalized LSP diagnostic item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiagnosticItem {
    /// Workspace-relative (or normalized) file path.
    pub file: String,
    /// 1-based line number.
    pub line: u32,
    /// 1-based column number.
    pub col: u32,
    /// Diagnostic severity.
    pub severity: DiagnosticSeverity,
    /// Optional diagnostic code (e.g. `"E0308"` or `"ts(2322)"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Optional diagnostic source (e.g. `"rustc"`, `"typescript"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Human-readable diagnostic message.
    pub message: String,
}

/// Payload for `diagnostics.updated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiagnosticsUpdatedData {
    /// Workspace root associated with these diagnostics.
    pub workspace: String,
    /// Updated file path (workspace-relative), if scoped to a single file notification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Tool call identifier that triggered the post-edit diagnostic check, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<ToolCallId>,
    /// Diagnostics for the updated file (or full workspace snapshot).
    pub diagnostics: Vec<DiagnosticItem>,
    /// Total cached error count across the workspace.
    pub total_errors: usize,
    /// Total cached warning count across the workspace.
    pub total_warnings: usize,
}

/// Payload for `browser.updated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserUpdatedData {
    /// Owning session identifier.
    pub session_id: SessionId,
    /// Whether a browser session is currently active.
    pub active: bool,
    /// Current page URL if active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Current document title if active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Total console error/exception entries in the session ring buffer.
    pub console_errors: usize,
    /// Total failed/HTTP>=400 network entries in the session ring buffer.
    pub network_errors: usize,
    /// Whether a non-blank previous history entry is available.
    #[serde(default)]
    pub can_go_back: bool,
    /// Whether a non-blank forward history entry is available.
    #[serde(default)]
    pub can_go_forward: bool,
}

/// Payload for `browser.console_entry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserConsoleEntryData {
    /// Owning session identifier.
    pub session_id: SessionId,
    /// Captured console log or exception entry.
    pub entry: BrowserConsoleEntryDto,
}

/// Payload for `browser.network_entry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserNetworkEntryData {
    /// Owning session identifier.
    pub session_id: SessionId,
    /// Captured network response or failure entry.
    pub entry: BrowserNetworkEntryDto,
}

/// Payload for `workspace.changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceChangedData {
    /// Active workspace identifier.
    pub id: WorkspaceId,
    /// Display name of the workspace.
    pub name: String,
    /// Canonicalized workspace root path.
    pub root_path: PathBuf,
    /// Whether the workspace is a linked Git worktree.
    pub is_worktree: bool,
    /// Main repository root path when `is_worktree` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_repo_path: Option<PathBuf>,
    /// Whether the workspace is pinned in the switcher.
    pub pinned: bool,
    /// Active Git branch name, if inside a Git repo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Total dirty file count (staged + unstaged + untracked), if inside a Git repo.
    pub dirty_count: usize,
    /// Previous active workspace root path, if one was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_root_path: Option<PathBuf>,
}
