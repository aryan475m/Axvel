//! Strongly typed RPC method definitions (`RpcMethod` implementations) and DTOs.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::browser::*;
use crate::events::{DiagnosticItem, EventTopic};
pub use crate::extensions::*;
use crate::hw::HardwareSnapshot;
use crate::ids::{ApprovalId, CheckpointId, ModelId, SessionId, TurnId, WorkspaceId};
use crate::jsonrpc::RpcMethod;
pub use crate::orchestrator::*;

const fn default_true() -> bool {
    true
}

/// Client kind reported during the `daemon.hello` handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    /// Interactive CLI (`axvel`).
    Cli,
    /// Desktop Tauri shell.
    Desktop,
    /// Headless CI/scripting runner (`axvel exec`).
    Exec,
}

/// Session execution mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    /// Autonomous mode: handles simple edits immediately and plans complex multi-file tasks before executing.
    #[default]
    Auto,
    /// Explore and produce a plan before editing (read-only lock).
    Plan,
    /// Legacy alias for single-agent direct execution loop.
    Direct,
    /// Multi-agent DAG orchestrator mode.
    Orchestrate,
}

/// Interactive autonomy level governing tool approval behavior.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AutonomyLevel {
    /// Prompt before workspace file edits and shell commands.
    #[default]
    Ask,
    /// Auto-approve workspace file patches; prompt on shell commands.
    AutoEdit,
    /// Auto-approve workspace edits and non-destructive shell commands while preserving built-in denies.
    Turbo,
}

/// Multimodal content part within a user turn submission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    /// Plain UTF-8 text.
    Text {
        /// Text content.
        text: String,
    },
    /// Reference to a workspace file path.
    FileRef {
        /// File path relative to workspace or absolute.
        path: PathBuf,
    },
    /// Image attachment encoded or referenced by blob hash.
    ImageBlob {
        /// BLAKE3 blob hash.
        blob: String,
        /// MIME type (e.g. `"image/png"`).
        mime: String,
    },
}

/// User decision on an interactive approval prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    /// Allow the tool invocation.
    Allow,
    /// Deny the tool invocation.
    Deny,
}

/// Persistence scope for an approval decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalScope {
    /// Applies only to this single tool invocation.
    Once,
    /// Remembered in memory for the current session.
    Session,
    /// Persisted to `.axvel/policy.local.toml` for the workspace.
    Project,
}

/// Target scope for `turn.rewind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RewindScope {
    /// Restore workspace files only.
    Code,
    /// Truncate conversation history only.
    Chat,
    /// Rewind both workspace files and conversation history.
    Both,
}

/// Summary metadata for a stored session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionSummary {
    /// Session identifier.
    pub id: SessionId,
    /// Owning workspace identifier.
    pub workspace_id: WorkspaceId,
    /// Workspace root path.
    pub workspace_root: PathBuf,
    /// Human-readable session title.
    pub title: String,
    /// Active session mode.
    pub mode: SessionMode,
    /// Optional model/runtime profile name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Lifecycle status (`"active"`, `"archived"`, etc.).
    pub status: String,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Individual diagnostic item returned by `daemon.doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DoctorCheck {
    /// Check identifier.
    pub name: String,
    /// Whether the check passed.
    pub ok: bool,
    /// Diagnostic summary message.
    pub message: String,
}

// ---------------------------------------------------------------------------
// daemon.*
// ---------------------------------------------------------------------------

/// `daemon.hello` RPC method.
pub struct DaemonHello;

/// Parameters for `daemon.hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DaemonHelloParams {
    /// Client protocol version (must match `PROTOCOL_VERSION`).
    pub protocol: u32,
    /// Connecting client kind.
    pub client: ClientKind,
    /// Shared secret read from `~/.axvel/run/auth`.
    pub token: String,
}

/// Result of `daemon.hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DaemonHelloResult {
    /// Running daemon version.
    pub daemon_version: String,
    /// Negotiated protocol version.
    pub protocol: u32,
    /// Advertised daemon capability flags.
    pub capabilities: Vec<String>,
}

impl RpcMethod for DaemonHello {
    const METHOD: &'static str = "daemon.hello";
    type Params = DaemonHelloParams;
    type Result = DaemonHelloResult;
}

/// `daemon.shutdown` RPC method.
pub struct DaemonShutdown;

/// Empty parameters for parameterless RPC calls.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EmptyParams {}

/// Acknowledgement result for commands without payload data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AckResult {
    /// Whether the operation succeeded.
    pub ok: bool,
}

impl RpcMethod for DaemonShutdown {
    const METHOD: &'static str = "daemon.shutdown";
    type Params = EmptyParams;
    type Result = AckResult;
}

/// `daemon.doctor` RPC method.
pub struct DaemonDoctor;

/// Result of `daemon.doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DaemonDoctorResult {
    /// Overall health status.
    pub healthy: bool,
    /// Detailed subsystem checks.
    pub checks: Vec<DoctorCheck>,
}

impl RpcMethod for DaemonDoctor {
    const METHOD: &'static str = "daemon.doctor";
    type Params = EmptyParams;
    type Result = DaemonDoctorResult;
}

/// `daemon.ping` RPC method.
pub struct DaemonPing;

/// Result of `daemon.ping`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DaemonPingResult {
    /// Running daemon version.
    pub daemon_version: String,
    /// Host operating system (`std::env::consts::OS`).
    pub host_os: String,
    /// Host CPU architecture (`std::env::consts::ARCH`).
    pub host_arch: String,
    /// Daemon process/service uptime in seconds.
    pub uptime_secs: u64,
}

impl RpcMethod for DaemonPing {
    const METHOD: &'static str = "daemon.ping";
    type Params = EmptyParams;
    type Result = DaemonPingResult;
}

// ---------------------------------------------------------------------------
// events.*
// ---------------------------------------------------------------------------

/// `events.subscribe` RPC method.
pub struct EventsSubscribe;

/// Parameters for `events.subscribe`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EventsSubscribeParams {
    /// Topics to receive (empty means all topics).
    #[serde(default)]
    pub topics: Vec<EventTopic>,
    /// Optional session filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// Replay events strictly after this sequence number before streaming live events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_seq: Option<u64>,
}

/// Result of `events.subscribe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EventsSubscribeResult {
    /// Subscription handle identifier.
    pub subscription_id: String,
    /// Latest sequence number present at subscription time.
    pub latest_seq: u64,
}

impl RpcMethod for EventsSubscribe {
    const METHOD: &'static str = "events.subscribe";
    type Params = EventsSubscribeParams;
    type Result = EventsSubscribeResult;
}

/// `events.unsubscribe` RPC method.
pub struct EventsUnsubscribe;

/// Parameters for `events.unsubscribe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EventsUnsubscribeParams {
    /// Subscription identifier returned by `events.subscribe`.
    pub subscription_id: String,
}

impl RpcMethod for EventsUnsubscribe {
    const METHOD: &'static str = "events.unsubscribe";
    type Params = EventsUnsubscribeParams;
    type Result = AckResult;
}

// ---------------------------------------------------------------------------
// session.*
// ---------------------------------------------------------------------------

/// `session.create` RPC method.
pub struct SessionCreate;

/// Parameters for `session.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionCreateParams {
    /// Workspace root directory.
    pub workspace: PathBuf,
    /// Execution mode for the new session.
    pub mode: SessionMode,
    /// Optional title; defaults to a generated title if omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional model/runtime profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl RpcMethod for SessionCreate {
    const METHOD: &'static str = "session.create";
    type Params = SessionCreateParams;
    type Result = SessionSummary;
}

/// `session.list` RPC method.
pub struct SessionList;

/// Parameters for `session.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionListParams {
    /// Optional filter by workspace root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

/// Result of `session.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionListResult {
    /// Matching sessions ordered by recent update.
    pub sessions: Vec<SessionSummary>,
}

impl RpcMethod for SessionList {
    const METHOD: &'static str = "session.list";
    type Params = SessionListParams;
    type Result = SessionListResult;
}

/// `session.get` RPC method.
pub struct SessionGet;

/// Parameters for `session.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionGetParams {
    /// Target session identifier.
    pub session_id: SessionId,
}

impl RpcMethod for SessionGet {
    const METHOD: &'static str = "session.get";
    type Params = SessionGetParams;
    type Result = SessionSummary;
}

/// `session.rename` RPC method.
pub struct SessionRename;

/// Parameters for `session.rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionRenameParams {
    /// Target session identifier.
    pub session_id: SessionId,
    /// New session title.
    pub title: String,
}

impl RpcMethod for SessionRename {
    const METHOD: &'static str = "session.rename";
    type Params = SessionRenameParams;
    type Result = SessionSummary;
}

/// `session.delete` RPC method.
pub struct SessionDelete;

/// Parameters for `session.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionDeleteParams {
    /// Target session identifier.
    pub session_id: SessionId,
}

impl RpcMethod for SessionDelete {
    const METHOD: &'static str = "session.delete";
    type Params = SessionDeleteParams;
    type Result = AckResult;
}

/// `session.update` RPC method.
pub struct SessionUpdate;

/// Parameters for `session.update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionUpdateParams {
    /// Target session identifier.
    pub session_id: SessionId,
    /// Updated execution mode, if provided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<SessionMode>,
    /// Updated model/orchestrator profile, if provided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Explicitly clear `profile` back to default routing.
    #[serde(default)]
    pub clear_profile: bool,
}

impl RpcMethod for SessionUpdate {
    const METHOD: &'static str = "session.update";
    type Params = SessionUpdateParams;
    type Result = SessionSummary;
}

/// `session.messages` RPC method.
pub struct SessionMessages;

/// Parameters for `session.messages`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionMessagesParams {
    /// Target session identifier.
    pub session_id: SessionId,
}

/// Persisted message summary returned by `session.messages`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SessionMessageDto {
    /// Monotonic sequence number within the session.
    pub seq: u64,
    /// Message role (`"user"`, `"assistant"`, `"tool"`, `"system"`).
    pub role: String,
    /// Serialized message payload.
    pub content: Value,
    /// Owning turn identifier, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
}

/// Result of `session.messages`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SessionMessagesResult {
    /// Ordered conversation messages.
    pub messages: Vec<SessionMessageDto>,
}

impl RpcMethod for SessionMessages {
    const METHOD: &'static str = "session.messages";
    type Params = SessionMessagesParams;
    type Result = SessionMessagesResult;
}

/// `session.prune_empty` RPC method.
pub struct SessionPruneEmpty;

/// Parameters for `session.prune_empty`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionPruneEmptyParams {
    /// Optional filter by workspace root; when omitted prunes across all workspaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

/// Result of `session.prune_empty`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionPruneEmptyResult {
    /// Number of empty orphan sessions deleted.
    pub deleted: usize,
}

impl RpcMethod for SessionPruneEmpty {
    const METHOD: &'static str = "session.prune_empty";
    type Params = SessionPruneEmptyParams;
    type Result = SessionPruneEmptyResult;
}

// ---------------------------------------------------------------------------
// policy.*
// ---------------------------------------------------------------------------

/// `policy.get` RPC method.
pub struct PolicyGet;

/// Parameters for `policy.get`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PolicyGetParams {
    /// Optional session identifier to query session-scoped override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
}

/// Effective policy status returned by `policy.get` and `policy.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PolicyStatusResult {
    /// Active autonomy level (`ask`, `auto_edit`, `turbo`).
    pub autonomy: AutonomyLevel,
    /// Total active policy rule count.
    pub rules_count: usize,
}

impl RpcMethod for PolicyGet {
    const METHOD: &'static str = "policy.get";
    type Params = PolicyGetParams;
    type Result = PolicyStatusResult;
}

/// `policy.set` RPC method.
pub struct PolicySet;

/// Parameters for `policy.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PolicySetParams {
    /// New autonomy level (`ask`, `auto_edit`, `turbo`).
    pub autonomy: AutonomyLevel,
    /// Optional session identifier; when omitted updates the global policy default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
}

impl RpcMethod for PolicySet {
    const METHOD: &'static str = "policy.set";
    type Params = PolicySetParams;
    type Result = PolicyStatusResult;
}

// ---------------------------------------------------------------------------
// turn.*
// ---------------------------------------------------------------------------

/// `turn.submit` RPC method.
pub struct TurnSubmit;

/// Parameters for `turn.submit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TurnSubmitParams {
    /// Target session identifier.
    pub session_id: SessionId,
    /// User message content parts.
    pub input: Vec<ContentPart>,
}

/// Result of `turn.submit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TurnSubmitResult {
    /// Created turn identifier.
    pub turn_id: TurnId,
}

impl RpcMethod for TurnSubmit {
    const METHOD: &'static str = "turn.submit";
    type Params = TurnSubmitParams;
    type Result = TurnSubmitResult;
}

/// `turn.cancel` RPC method.
pub struct TurnCancel;

/// Parameters for `turn.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TurnCancelParams {
    /// Session whose active turn should be cancelled.
    pub session_id: SessionId,
    /// Optional specific turn identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
}

impl RpcMethod for TurnCancel {
    const METHOD: &'static str = "turn.cancel";
    type Params = TurnCancelParams;
    type Result = AckResult;
}

/// `turn.rewind` RPC method.
pub struct TurnRewind;

/// Parameters for `turn.rewind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TurnRewindParams {
    /// Session identifier.
    pub session_id: SessionId,
    /// Checkpoint to restore.
    pub checkpoint_id: CheckpointId,
    /// Rewind scope (`code`, `chat`, or `both`).
    pub scope: RewindScope,
}

impl RpcMethod for TurnRewind {
    const METHOD: &'static str = "turn.rewind";
    type Params = TurnRewindParams;
    type Result = AckResult;
}

// ---------------------------------------------------------------------------
// approval.*
// ---------------------------------------------------------------------------

/// `approval.respond` RPC method.
pub struct ApprovalRespond;

/// Parameters for `approval.respond`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ApprovalRespondParams {
    /// Approval request identifier.
    pub request_id: ApprovalId,
    /// User decision.
    pub decision: ApprovalDecision,
    /// Persistence scope.
    pub scope: ApprovalScope,
    /// Optional edited tool arguments supplied by the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_args: Option<Value>,
}

impl RpcMethod for ApprovalRespond {
    const METHOD: &'static str = "approval.respond";
    type Params = ApprovalRespondParams;
    type Result = AckResult;
}

// ---------------------------------------------------------------------------
// hw.*
// ---------------------------------------------------------------------------

/// `hw.snapshot` RPC method.
pub struct HwSnapshot;

impl RpcMethod for HwSnapshot {
    const METHOD: &'static str = "hw.snapshot";
    type Params = EmptyParams;
    type Result = HardwareSnapshot;
}

// ---------------------------------------------------------------------------
// checkpoint.*
// ---------------------------------------------------------------------------

/// Stored checkpoint summary returned by `checkpoint.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CheckpointSummary {
    /// Checkpoint identifier.
    pub id: CheckpointId,
    /// Owning session identifier.
    pub session_id: SessionId,
    /// Associated turn identifier, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    /// Shadow git tree OID, if captured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_oid: Option<String>,
    /// Session message sequence boundary.
    pub msg_seq: u64,
    /// Checkpoint kind (`"turn"`, `"pre_rewind"`, `"manual"`).
    pub kind: String,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// `checkpoint.list` RPC method.
pub struct CheckpointList;

/// Parameters for `checkpoint.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CheckpointListParams {
    /// Target session identifier.
    pub session_id: SessionId,
}

/// Result of `checkpoint.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CheckpointListResult {
    /// Checkpoints ordered chronologically.
    pub checkpoints: Vec<CheckpointSummary>,
}

impl RpcMethod for CheckpointList {
    const METHOD: &'static str = "checkpoint.list";
    type Params = CheckpointListParams;
    type Result = CheckpointListResult;
}

/// `checkpoint.create` RPC method.
pub struct CheckpointCreate;

/// Parameters for `checkpoint.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CheckpointCreateParams {
    /// Target session identifier.
    pub session_id: SessionId,
}

impl RpcMethod for CheckpointCreate {
    const METHOD: &'static str = "checkpoint.create";
    type Params = CheckpointCreateParams;
    type Result = CheckpointSummary;
}

/// `checkpoint.diff` RPC method.
pub struct CheckpointDiff;

/// Parameters for `checkpoint.diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CheckpointDiffParams {
    /// Target session identifier.
    pub session_id: SessionId,
    /// Base checkpoint identifier (defaults to earliest session checkpoint).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_id: Option<CheckpointId>,
    /// Optional comparison checkpoint identifier (defaults to live workspace).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub against: Option<CheckpointId>,
}

/// Single line inside a unified/split diff hunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiffLineDto {
    /// Line change kind (`"context"`, `"add"`, `"del"`).
    pub kind: String,
    /// 1-based line number in the old file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_line: Option<usize>,
    /// 1-based line number in the new file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_line: Option<usize>,
    /// Line text without trailing newline.
    pub text: String,
}

/// Unified diff hunk for a modified file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiffHunkDto {
    /// Unified hunk header (`@@ -a,b +c,d @@`).
    pub header: String,
    /// 1-based start line in old file.
    pub old_start: usize,
    /// Line count in old file.
    pub old_lines: usize,
    /// 1-based start line in new file.
    pub new_start: usize,
    /// Line count in new file.
    pub new_lines: usize,
    /// Hunk lines.
    pub lines: Vec<DiffLineDto>,
}

/// Per-file diff entry returned by `checkpoint.diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileDiffDto {
    /// Workspace-relative file path.
    pub path: String,
    /// Change status (`"modified"`, `"added"`, `"deleted"`).
    pub status: String,
    /// Added line count.
    pub added: usize,
    /// Removed line count.
    pub removed: usize,
    /// Unified hunks.
    pub hunks: Vec<DiffHunkDto>,
    /// Whether this file has staged changes in the Git index.
    #[serde(default)]
    pub staged: bool,
    /// Whether this file has unstaged or untracked changes in the working tree.
    #[serde(default)]
    pub unstaged: bool,
    /// Compact single-character Git status badge (`"M"`, `"A"`, `"D"`, `"?"`, `"R"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_status: Option<String>,
}

/// Aggregated diff summary and hunks returned by `checkpoint.diff`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionDiffResult {
    /// Changed files.
    pub files: Vec<FileDiffDto>,
    /// Total added lines across all files.
    pub total_added: usize,
    /// Total removed lines across all files.
    pub total_removed: usize,
}

impl RpcMethod for CheckpointDiff {
    const METHOD: &'static str = "checkpoint.diff";
    type Params = CheckpointDiffParams;
    type Result = SessionDiffResult;
}

// ---------------------------------------------------------------------------
// code.*
// ---------------------------------------------------------------------------

/// `code.search` RPC method.
pub struct CodeSearch;

/// Parameters for `code.search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CodeSearchParams {
    /// Workspace root directory.
    pub workspace: PathBuf,
    /// Regex or literal search pattern.
    pub pattern: String,
    /// Optional glob filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glob: Option<String>,
    /// Case-insensitive matching.
    #[serde(default)]
    pub case_insensitive: bool,
    /// Maximum matches to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_matches: Option<usize>,
}

/// Single match entry returned by `code.search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CodeSearchMatch {
    /// Workspace-relative file path.
    pub path: PathBuf,
    /// 1-based line number.
    pub line: u64,
    /// Matching line content.
    pub text: String,
}

/// Result of `code.search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CodeSearchResult {
    /// Matched lines.
    pub matches: Vec<CodeSearchMatch>,
}

impl RpcMethod for CodeSearch {
    const METHOD: &'static str = "code.search";
    type Params = CodeSearchParams;
    type Result = CodeSearchResult;
}

/// `code.repo_map` RPC method.
pub struct CodeRepoMap;

/// Parameters for `code.repo_map`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CodeRepoMapParams {
    /// Workspace root directory.
    pub workspace: PathBuf,
    /// Focus paths to seed PageRank.
    #[serde(default)]
    pub focus: Vec<PathBuf>,
    /// Approximate token budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<usize>,
}

/// Result of `code.repo_map`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CodeRepoMapResult {
    /// Rendered repository map text.
    pub repo_map: String,
    /// Total indexed source files.
    pub file_count: usize,
}

impl RpcMethod for CodeRepoMap {
    const METHOD: &'static str = "code.repo_map";
    type Params = CodeRepoMapParams;
    type Result = CodeRepoMapResult;
}

// ---------------------------------------------------------------------------
// runtime.*
// ---------------------------------------------------------------------------

/// Descriptor for a known local inference runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RuntimeDescriptorDto {
    /// Runtime identifier (e.g. `"llama-server"`).
    pub id: String,
    /// Runtime kind (`"llama_server"` or `"ovms"`).
    pub kind: String,
    /// Default binary executable name.
    pub binary_name: String,
    /// Human-readable description.
    pub description: String,
    /// Supported compute backends.
    pub supported_backends: Vec<String>,
}

/// `runtime.list` RPC method.
pub struct RuntimeList;

/// Result of `runtime.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RuntimeListResult {
    /// Available runtime descriptors from the manifest.
    pub runtimes: Vec<RuntimeDescriptorDto>,
}

impl RpcMethod for RuntimeList {
    const METHOD: &'static str = "runtime.list";
    type Params = EmptyParams;
    type Result = RuntimeListResult;
}

/// `runtime.status` RPC method.
pub struct RuntimeStatus;

/// Result of `runtime.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RuntimeStatusResult {
    /// Current lifecycle state (`"stopped"`, `"starting"`, `"ready"`, `"failed"`).
    pub state: String,
    /// Active HTTP base URL when `state == "ready"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Failure or detail message when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Bound port if started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Effective KV cache profile if resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_kv_profile: Option<String>,
    /// Active or last configured runtime identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_runtime_id: Option<String>,
    /// Active or last configured model identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_model_id: Option<String>,
    /// Active or last configured model path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_model_path: Option<PathBuf>,
}

impl RpcMethod for RuntimeStatus {
    const METHOD: &'static str = "runtime.status";
    type Params = EmptyParams;
    type Result = RuntimeStatusResult;
}

/// `runtime.start` RPC method.
pub struct RuntimeStart;

/// Parameters for `runtime.start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RuntimeStartParams {
    /// Runtime identifier (`"llama-server"` or `"ovms"`).
    pub id: String,
    /// Path to runtime binary (optional if on `PATH` or installed in `~/.axvel/runtimes`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<PathBuf>,
    /// Local model path (GGUF file or OpenVINO IR directory).
    pub model_path: PathBuf,
    /// Logical model identifier exposed by the endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    /// Context length (`--ctx-size`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx_size: Option<u32>,
    /// Requested KV cache profile (`"f16"`, `"q8_0"`, `"q4_0"`, `"turbo4"`, `"turbo3"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl RpcMethod for RuntimeStart {
    const METHOD: &'static str = "runtime.start";
    type Params = RuntimeStartParams;
    type Result = RuntimeStatusResult;
}

/// `runtime.stop` RPC method.
pub struct RuntimeStop;

impl RpcMethod for RuntimeStop {
    const METHOD: &'static str = "runtime.stop";
    type Params = EmptyParams;
    type Result = AckResult;
}

/// `runtime.logs` RPC method.
pub struct RuntimeLogs;

/// Result of `runtime.logs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RuntimeLogsResult {
    /// Ring-buffered runtime stdout/stderr lines.
    pub lines: Vec<String>,
}

impl RpcMethod for RuntimeLogs {
    const METHOD: &'static str = "runtime.logs";
    type Params = EmptyParams;
    type Result = RuntimeLogsResult;
}

/// `runtime.restart` RPC method.
pub struct RuntimeRestart;

impl RpcMethod for RuntimeRestart {
    const METHOD: &'static str = "runtime.restart";
    type Params = EmptyParams;
    type Result = RuntimeStatusResult;
}

// ---------------------------------------------------------------------------
// model.*
// ---------------------------------------------------------------------------

/// `model.recommend` RPC method.
pub struct ModelRecommend;

/// Parameters for `model.recommend`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelRecommendParams {
    /// Target role (`"general"`, `"coder"`, `"router"`, `"vision"`, `"embedding"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Target context length (default 8192).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx: Option<u32>,
}

/// Hardware-fitted model recommendation entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelRecommendationDto {
    /// Catalog model ID.
    pub id: String,
    /// Hugging Face repository.
    pub repo: String,
    /// Filename inside the repo.
    pub file: String,
    /// Intended role.
    pub role: String,
    /// Quantization tag.
    pub quant: String,
    /// Quality tier.
    pub quality_tier: u8,
    /// Fit verdict (`"comfortable"`, `"tight"`, `"does_not_fit"`).
    pub verdict: String,
    /// Total estimated memory required in bytes.
    pub total_required_bytes: u64,
    /// Available accelerator/system memory budget in bytes.
    pub budget_bytes: u64,
    /// Remaining headroom in bytes (negative if over budget).
    pub headroom_bytes: i64,
    /// Fraction of budget consumed.
    pub utilization: f32,
}

/// Result of `model.recommend`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelRecommendResult {
    /// Ranked model candidates.
    pub recommendations: Vec<ModelRecommendationDto>,
}

impl RpcMethod for ModelRecommend {
    const METHOD: &'static str = "model.recommend";
    type Params = ModelRecommendParams;
    type Result = ModelRecommendResult;
}

/// Installed local model record returned by `model.list_installed` and `model.scan_local`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InstalledModelDto {
    /// Installed model identifier.
    pub id: ModelId,
    /// Source repository.
    pub repo: String,
    /// Model filename.
    pub file: String,
    /// Local path on disk.
    pub path: PathBuf,
    /// Verified SHA-256 digest.
    pub sha256: String,
    /// File size in bytes.
    pub bytes: u64,
    /// Format (`"gguf"`, `"openvino"`).
    pub format: String,
    /// Optional quantization tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quant: Option<String>,
    /// Human-readable model name extracted from GGUF header (`general.name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Model architecture extracted from GGUF header (`general.architecture`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
    /// Trained context length extracted from GGUF header (`<arch>.context_length`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_length: Option<u32>,
    /// Hardware fit verdict (`"fits_gpu"`, `"fits_offload"`, `"fits_cpu"`, `"too_large"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit_verdict: Option<String>,
    /// Estimated total memory required (weights + KV + overhead) in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_required_bytes: Option<u64>,
    /// Available accelerator/system memory budget in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_bytes: Option<u64>,
    /// Fraction of memory budget consumed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utilization: Option<f32>,
}

/// `model.list_installed` RPC method.
pub struct ModelListInstalled;

/// Result of `model.list_installed`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelListInstalledResult {
    /// Installed models persisted in SQLite.
    pub models: Vec<InstalledModelDto>,
}

impl RpcMethod for ModelListInstalled {
    const METHOD: &'static str = "model.list_installed";
    type Params = EmptyParams;
    type Result = ModelListInstalledResult;
}

/// `model.scan_local` RPC method.
pub struct ModelScanLocal;

/// Parameters for `model.scan_local`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelScanLocalParams {
    /// Additional directory or `.gguf` file paths to scan.
    #[serde(default)]
    pub paths: Vec<PathBuf>,
    /// Whether to include the default `~/.axvel/models` directory (defaults to `true`).
    #[serde(default = "default_true")]
    pub include_default_dir: bool,
}

impl Default for ModelScanLocalParams {
    fn default() -> Self {
        Self {
            paths: Vec::new(),
            include_default_dir: true,
        }
    }
}

/// Result of `model.scan_local`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelScanLocalResult {
    /// Models discovered/updated during this scan pass.
    pub scanned: Vec<InstalledModelDto>,
    /// Full updated list of installed local models in SQLite.
    pub models: Vec<InstalledModelDto>,
    /// Root paths that were scanned.
    pub scanned_paths: Vec<PathBuf>,
}

impl RpcMethod for ModelScanLocal {
    const METHOD: &'static str = "model.scan_local";
    type Params = ModelScanLocalParams;
    type Result = ModelScanLocalResult;
}

/// `model.download` RPC method.
pub struct ModelDownload;

/// Parameters for `model.download`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelDownloadParams {
    /// Hugging Face repository (`owner/repo`).
    pub repo: String,
    /// Filename inside the repository.
    pub file: String,
    /// Optional catalog model ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Optional explicit download URL override (defaults to Hugging Face resolve URL).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional expected SHA-256 hex digest (resolved from HF LFS metadata if omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Optional quantization label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quant: Option<String>,
    /// Optional model format (`"gguf"` or `"openvino"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
}

/// Result of `model.download`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelDownloadResult {
    /// Assigned download job identifier.
    pub download_id: String,
    /// Target destination path on disk.
    pub dest_path: PathBuf,
    /// Initial job status (`"downloading"`).
    pub status: String,
}

impl RpcMethod for ModelDownload {
    const METHOD: &'static str = "model.download";
    type Params = ModelDownloadParams;
    type Result = ModelDownloadResult;
}

/// `model.cancel_download` RPC method.
pub struct ModelCancelDownload;

/// Parameters for `model.cancel_download`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelCancelDownloadParams {
    /// Download identifier to cancel.
    pub download_id: String,
}

impl RpcMethod for ModelCancelDownload {
    const METHOD: &'static str = "model.cancel_download";
    type Params = ModelCancelDownloadParams;
    type Result = AckResult;
}

/// Active or completed download status returned by `model.downloads`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DownloadStatusDto {
    /// Download identifier.
    pub download_id: String,
    /// Repository identifier.
    pub repo: String,
    /// Filename.
    pub file: String,
    /// Destination path.
    pub dest_path: PathBuf,
    /// Bytes downloaded so far.
    pub bytes_done: u64,
    /// Expected total bytes, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    /// Current throughput in bytes per second.
    pub rate: f64,
    /// Current status (`"downloading"`, `"verifying"`, `"completed"`, `"cancelled"`, `"failed"`).
    pub status: String,
    /// Failure message if `status == "failed"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `model.downloads` RPC method.
pub struct ModelDownloads;

/// Result of `model.downloads`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelDownloadsResult {
    /// Tracked download jobs.
    pub downloads: Vec<DownloadStatusDto>,
}

impl RpcMethod for ModelDownloads {
    const METHOD: &'static str = "model.downloads";
    type Params = EmptyParams;
    type Result = ModelDownloadsResult;
}

// ---------------------------------------------------------------------------
// provider.*
// ---------------------------------------------------------------------------

/// Registered inference provider summary returned by `provider.list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderEndpointDto {
    /// Endpoint identifier.
    pub id: String,
    /// Protocol kind (`"open_ai_compat"`, `"anthropic"`, `"gemini"`, `"mock"`).
    pub kind: String,
    /// Base URL if remote/local HTTP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Whether this endpoint runs locally.
    pub is_local: bool,
    /// Default model name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// Advertised models.
    pub models: Vec<String>,
    /// Health status.
    pub healthy: bool,
    /// Recorded EWMA latency in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ewma_latency_ms: Option<f64>,
    /// Whether a secret API key reference is configured in the OS keychain.
    #[serde(default)]
    pub has_api_key: bool,
    /// Last recorded error message, if unhealthy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// `provider.list` RPC method.
pub struct ProviderList;

/// Result of `provider.list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderListResult {
    /// Registered inference endpoints.
    pub providers: Vec<ProviderEndpointDto>,
}

impl RpcMethod for ProviderList {
    const METHOD: &'static str = "provider.list";
    type Params = EmptyParams;
    type Result = ProviderListResult;
}

/// `provider.set_routing` RPC method.
pub struct ProviderSetRouting;

/// Parameters for `provider.set_routing`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderSetRoutingParams {
    /// Serialized `RoutingPolicy` value.
    pub policy: Value,
}

impl RpcMethod for ProviderSetRouting {
    const METHOD: &'static str = "provider.set_routing";
    type Params = ProviderSetRoutingParams;
    type Result = AckResult;
}

/// `provider.get_routing` RPC method.
pub struct ProviderGetRouting;

/// Result of `provider.get_routing`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderGetRoutingResult {
    /// Active serialized `RoutingPolicy` value.
    pub policy: Value,
}

impl RpcMethod for ProviderGetRouting {
    const METHOD: &'static str = "provider.get_routing";
    type Params = EmptyParams;
    type Result = ProviderGetRoutingResult;
}

/// `provider.upsert` RPC method.
pub struct ProviderUpsert;

/// Parameters for `provider.upsert`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderUpsertParams {
    /// Stable provider identifier.
    pub id: String,
    /// Protocol kind (`"open_ai_compat"`, `"anthropic"`, `"gemini"`).
    pub kind: String,
    /// Base URL for the provider API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Optional API key (stored exclusively in `SecretStore`, never plaintext config).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// Whether this endpoint runs locally.
    #[serde(default)]
    pub is_local: bool,
    /// Default model identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// Advertised or manually configured model IDs.
    #[serde(default)]
    pub models: Vec<String>,
    /// Automatically discover models from the endpoint immediately after saving (defaults to `true`).
    #[serde(default = "default_true")]
    pub auto_sync: bool,
}

impl RpcMethod for ProviderUpsert {
    const METHOD: &'static str = "provider.upsert";
    type Params = ProviderUpsertParams;
    type Result = ProviderEndpointDto;
}

/// `provider.remove` RPC method.
pub struct ProviderRemove;

/// Parameters for `provider.remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderRemoveParams {
    /// Provider identifier to remove.
    pub id: String,
}

impl RpcMethod for ProviderRemove {
    const METHOD: &'static str = "provider.remove";
    type Params = ProviderRemoveParams;
    type Result = AckResult;
}

/// `provider.test` RPC method.
pub struct ProviderTest;

/// Parameters for `provider.test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderTestParams {
    /// Provider identifier to probe.
    pub id: String,
}

/// Result of `provider.test`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderTestResult {
    /// Whether the probe succeeded.
    pub ok: bool,
    /// Observed probe latency in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<f64>,
    /// Discovered or configured models.
    pub models: Vec<String>,
    /// Diagnostic status message.
    pub message: String,
}

impl RpcMethod for ProviderTest {
    const METHOD: &'static str = "provider.test";
    type Params = ProviderTestParams;
    type Result = ProviderTestResult;
}

/// `provider.sync_models` RPC method.
pub struct ProviderSyncModels;

/// Parameters for `provider.sync_models`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderSyncModelsParams {
    /// Provider identifier whose models should be synced.
    pub id: String,
}

/// Result of `provider.sync_models`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderSyncModelsResult {
    /// Updated provider endpoint summary.
    pub provider: ProviderEndpointDto,
    /// Number of chat-capable models discovered.
    pub discovered: usize,
    /// Observed probe latency in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<f64>,
}

impl RpcMethod for ProviderSyncModels {
    const METHOD: &'static str = "provider.sync_models";
    type Params = ProviderSyncModelsParams;
    type Result = ProviderSyncModelsResult;
}

/// Discovered running local inference server returned by `provider.discover_local`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DiscoveredLocalServerDto {
    /// Suggested endpoint identifier (`"local-ollama"`, `"local-lmstudio"`, `"local-llama-server"`).
    pub id: String,
    /// Display name (`"Ollama"`, `"LM Studio"`, `"llama-server"`).
    pub label: String,
    /// Protocol kind (`"open_ai_compat"`).
    pub kind: String,
    /// Base URL for inference.
    pub base_url: String,
    /// Discovered chat-capable model IDs.
    pub models: Vec<String>,
    /// Probe latency in milliseconds.
    pub latency_ms: f64,
    /// Whether an equivalent endpoint is already registered.
    pub already_connected: bool,
}

/// `provider.discover_local` RPC method.
pub struct ProviderDiscoverLocal;

/// Result of `provider.discover_local`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderDiscoverLocalResult {
    /// Local inference servers found listening on localhost.
    pub servers: Vec<DiscoveredLocalServerDto>,
}

impl RpcMethod for ProviderDiscoverLocal {
    const METHOD: &'static str = "provider.discover_local";
    type Params = EmptyParams;
    type Result = ProviderDiscoverLocalResult;
}

// ---------------------------------------------------------------------------
// git.*
// ---------------------------------------------------------------------------

/// `git.status` RPC method.
pub struct GitStatus;

/// Parameters for `git.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitStatusParams {
    /// Workspace directory path.
    pub workspace: PathBuf,
}

/// Git repository & dirty-state summary returned by `git.status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitStatusResult {
    /// Whether `workspace` lies inside a Git repository.
    pub is_repo: bool,
    /// Main repository root directory (or worktree common parent), if detected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_root: Option<PathBuf>,
    /// Active branch name or short detached commit hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Whether HEAD is detached.
    pub is_detached: bool,
    /// Whether `workspace` is a linked Git worktree.
    pub is_worktree: bool,
    /// Whether the working tree has staged, modified, or untracked files.
    pub dirty: bool,
    /// Count of staged changes.
    pub staged_count: usize,
    /// Count of unstaged modifications/deletions.
    pub modified_count: usize,
    /// Count of untracked files.
    pub untracked_count: usize,
    /// Ahead commit count relative to upstream, if configured.
    pub ahead: u32,
    /// Behind commit count relative to upstream, if configured.
    pub behind: u32,
    /// Local branches known to the repository.
    pub branches: Vec<String>,
}

impl RpcMethod for GitStatus {
    const METHOD: &'static str = "git.status";
    type Params = GitStatusParams;
    type Result = GitStatusResult;
}

/// Descriptor for a Git worktree returned by `git.worktree.*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitWorktreeDto {
    /// Worktree filesystem path.
    pub path: PathBuf,
    /// Checked-out commit OID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Checked-out branch name (`refs/heads/...` stripped).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Whether this is the primary repository worktree.
    pub is_main: bool,
    /// Whether this worktree is bare.
    pub is_bare: bool,
    /// Whether git marked this worktree prunable.
    pub prunable: bool,
}

/// `git.worktree.list` RPC method.
pub struct GitWorktreeList;

/// Parameters for `git.worktree.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitWorktreeListParams {
    /// Workspace directory path.
    pub workspace: PathBuf,
}

/// Result of `git.worktree.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitWorktreeListResult {
    /// Discovered worktrees.
    pub worktrees: Vec<GitWorktreeDto>,
}

impl RpcMethod for GitWorktreeList {
    const METHOD: &'static str = "git.worktree.list";
    type Params = GitWorktreeListParams;
    type Result = GitWorktreeListResult;
}

/// `git.worktree.create` RPC method.
pub struct GitWorktreeCreate;

/// Parameters for `git.worktree.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitWorktreeCreateParams {
    /// Workspace directory path.
    pub workspace: PathBuf,
    /// Branch name to create or check out in the new worktree.
    pub branch: String,
    /// Optional base ref/commit when creating a new branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
    /// Optional session identifier to attach directly to the new worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
}

/// Result of `git.worktree.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitWorktreeCreateResult {
    /// Newly created worktree metadata.
    pub worktree: GitWorktreeDto,
    /// Updated session summary if `session_id` was provided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionSummary>,
}

impl RpcMethod for GitWorktreeCreate {
    const METHOD: &'static str = "git.worktree.create";
    type Params = GitWorktreeCreateParams;
    type Result = GitWorktreeCreateResult;
}

/// `git.worktree.attach` RPC method.
pub struct GitWorktreeAttach;

/// Parameters for `git.worktree.attach`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitWorktreeAttachParams {
    /// Target session identifier.
    pub session_id: SessionId,
    /// Worktree directory path to bind to the session.
    pub worktree_path: PathBuf,
}

impl RpcMethod for GitWorktreeAttach {
    const METHOD: &'static str = "git.worktree.attach";
    type Params = GitWorktreeAttachParams;
    type Result = SessionSummary;
}

/// `git.worktree.remove` RPC method.
pub struct GitWorktreeRemove;

/// Parameters for `git.worktree.remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitWorktreeRemoveParams {
    /// Any workspace path within the repository.
    pub workspace: PathBuf,
    /// Target worktree path to remove.
    pub worktree_path: PathBuf,
    /// Force removal even with uncommitted modifications.
    #[serde(default)]
    pub force: bool,
    /// Also delete the associated non-default scratch branch (`git branch -D`) after removal.
    #[serde(default)]
    pub delete_branch: bool,
}

impl RpcMethod for GitWorktreeRemove {
    const METHOD: &'static str = "git.worktree.remove";
    type Params = GitWorktreeRemoveParams;
    type Result = AckResult;
}

/// `git.diff` RPC method.
pub struct GitDiff;

/// Parameters for `git.diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitDiffParams {
    /// Workspace directory path.
    pub workspace: PathBuf,
}

impl RpcMethod for GitDiff {
    const METHOD: &'static str = "git.diff";
    type Params = GitDiffParams;
    type Result = SessionDiffResult;
}

/// `git.stage` RPC method.
pub struct GitStage;

/// Parameters for `git.stage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitStageParams {
    /// Workspace directory path.
    pub workspace: PathBuf,
    /// Relative paths to stage or unstage.
    #[serde(default)]
    pub paths: Vec<String>,
    /// Unstage instead of stage.
    #[serde(default)]
    pub unstage: bool,
    /// Stage or unstage all changes in the repository.
    #[serde(default)]
    pub all: bool,
}

/// Result of `git.stage` and `git.revert`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitStageResult {
    /// Whether the operation succeeded.
    pub ok: bool,
    /// Updated Git repository status.
    pub status: GitStatusResult,
}

impl RpcMethod for GitStage {
    const METHOD: &'static str = "git.stage";
    type Params = GitStageParams;
    type Result = GitStageResult;
}

/// `git.revert` RPC method.
pub struct GitRevert;

/// Parameters for `git.revert`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitRevertParams {
    /// Workspace directory path.
    pub workspace: PathBuf,
    /// Relative paths to revert to `HEAD` (or remove if untracked).
    pub paths: Vec<String>,
}

impl RpcMethod for GitRevert {
    const METHOD: &'static str = "git.revert";
    type Params = GitRevertParams;
    type Result = GitStageResult;
}

/// `git.commit` RPC method.
pub struct GitCommit;

/// Parameters for `git.commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitCommitParams {
    /// Workspace directory path.
    pub workspace: PathBuf,
    /// Commit message.
    pub message: String,
    /// Stage all modified/untracked changes before committing (`git add -A`).
    #[serde(default)]
    pub stage_all: bool,
}

/// Result of `git.commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitCommitResult {
    /// Short OID of the created commit.
    pub commit_oid: String,
    /// First line of the commit message.
    pub summary: String,
    /// Updated Git repository status.
    pub status: GitStatusResult,
}

impl RpcMethod for GitCommit {
    const METHOD: &'static str = "git.commit";
    type Params = GitCommitParams;
    type Result = GitCommitResult;
}

// ---------------------------------------------------------------------------
// workspace.*
// ---------------------------------------------------------------------------

/// `workspace.list_files` RPC method.
pub struct WorkspaceListFiles;

/// Parameters for `workspace.list_files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceListFilesParams {
    /// Workspace root directory.
    pub workspace: PathBuf,
    /// Optional fuzzy/substring filter query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Maximum number of entries to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// File entry returned by `workspace.list_files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceFileEntry {
    /// Workspace-relative normalized path (`/` separators).
    pub path: String,
    /// File size in bytes.
    pub size_bytes: u64,
    /// Lowercase file extension, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension: Option<String>,
}

/// Result of `workspace.list_files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceListFilesResult {
    /// Discovered workspace files.
    pub files: Vec<WorkspaceFileEntry>,
    /// Whether results were capped before exhausting the workspace.
    pub truncated: bool,
}

impl RpcMethod for WorkspaceListFiles {
    const METHOD: &'static str = "workspace.list_files";
    type Params = WorkspaceListFilesParams;
    type Result = WorkspaceListFilesResult;
}

/// `workspace.read_file` RPC method.
pub struct WorkspaceReadFile;

/// Parameters for `workspace.read_file`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceReadFileParams {
    /// Workspace root directory.
    pub workspace: PathBuf,
    /// Target file path (relative to workspace or contained absolute path).
    pub path: String,
    /// Optional 1-based inclusive start line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<usize>,
    /// Optional 1-based inclusive end line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<usize>,
}

/// Result of `workspace.read_file`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceReadFileResult {
    /// Normalized workspace-relative file path.
    pub path: String,
    /// UTF-8 file text (or requested line slice; empty when `binary == true`).
    pub content: String,
    /// Total lines in the read buffer.
    pub total_lines: usize,
    /// File size on disk in bytes.
    pub size_bytes: u64,
    /// Whether content was truncated at the server byte cap.
    pub truncated: bool,
    /// Whether the file appears to be binary.
    pub binary: bool,
    /// Detected language identifier for syntax highlighting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

impl RpcMethod for WorkspaceReadFile {
    const METHOD: &'static str = "workspace.read_file";
    type Params = WorkspaceReadFileParams;
    type Result = WorkspaceReadFileResult;
}

/// Registered workspace metadata returned by `workspace.*` RPCs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceSummaryDto {
    /// Workspace identifier.
    pub id: WorkspaceId,
    /// Display name (folder name or custom alias).
    pub name: String,
    /// Canonicalized workspace root path.
    pub root_path: PathBuf,
    /// Timestamp when the workspace was last opened or activated.
    pub last_opened_at: DateTime<Utc>,
    /// Whether this workspace is a linked Git worktree.
    pub is_worktree: bool,
    /// Main repository root path when `is_worktree` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_repo_path: Option<PathBuf>,
    /// Whether this workspace is pinned in the workspace switcher.
    pub pinned: bool,
    /// Whether this workspace is currently active in the daemon.
    pub active: bool,
    /// Whether the directory currently lies inside a Git repository.
    pub is_git_repo: bool,
    /// Current Git branch (or short commit if detached), if inside a Git repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Total count of dirty files (staged + modified + untracked) in the Git working tree.
    pub dirty_count: usize,
    /// Whether `root_path` currently exists as a directory on disk.
    pub exists: bool,
}

/// `workspace.list` RPC method.
pub struct WorkspaceList;

/// Result of `workspace.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceListResult {
    /// Registered workspaces sorted by `pinned DESC`, then `last_opened_at DESC`.
    pub workspaces: Vec<WorkspaceSummaryDto>,
    /// Active workspace identifier, if one is currently active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_workspace_id: Option<WorkspaceId>,
    /// Active workspace canonical root path, if one is currently active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_root_path: Option<PathBuf>,
}

impl RpcMethod for WorkspaceList {
    const METHOD: &'static str = "workspace.list";
    type Params = EmptyParams;
    type Result = WorkspaceListResult;
}

/// `workspace.open` RPC method.
pub struct WorkspaceOpen;

/// Parameters for `workspace.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceOpenParams {
    /// Target directory path to open and activate.
    pub path: PathBuf,
    /// Optional explicit display name override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional initial pin flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
}

/// Result of `workspace.open` and `workspace.switch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceSwitchResult {
    /// Activated workspace summary.
    pub workspace: WorkspaceSummaryDto,
    /// Whether the active workspace actually changed from a different path.
    pub switched: bool,
}

impl RpcMethod for WorkspaceOpen {
    const METHOD: &'static str = "workspace.open";
    type Params = WorkspaceOpenParams;
    type Result = WorkspaceSwitchResult;
}

/// `workspace.switch` RPC method.
pub struct WorkspaceSwitch;

/// Parameters for `workspace.switch`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceSwitchParams {
    /// Registered workspace identifier to switch to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    /// Target workspace directory path (used when `workspace_id` is omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

impl RpcMethod for WorkspaceSwitch {
    const METHOD: &'static str = "workspace.switch";
    type Params = WorkspaceSwitchParams;
    type Result = WorkspaceSwitchResult;
}

/// `workspace.remove` RPC method.
pub struct WorkspaceRemove;

/// Parameters for `workspace.remove`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceRemoveParams {
    /// Registered workspace identifier to remove from recents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    /// Registered workspace root path (used when `workspace_id` is omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

impl RpcMethod for WorkspaceRemove {
    const METHOD: &'static str = "workspace.remove";
    type Params = WorkspaceRemoveParams;
    type Result = AckResult;
}

/// `workspace.pin` RPC method.
pub struct WorkspacePin;

/// Parameters for `workspace.pin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspacePinParams {
    /// Registered workspace identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    /// Registered workspace root path (used when `workspace_id` is omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Desired pinned state.
    pub pinned: bool,
}

impl RpcMethod for WorkspacePin {
    const METHOD: &'static str = "workspace.pin";
    type Params = WorkspacePinParams;
    type Result = WorkspaceSummaryDto;
}

// ---------------------------------------------------------------------------
// worktree.*
// ---------------------------------------------------------------------------

/// Enriched Git worktree item returned by `worktree.*` RPCs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeItemDto {
    /// Canonicalized worktree filesystem path.
    pub path: PathBuf,
    /// Checked-out branch name (`refs/heads/...` stripped), if on a branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Short HEAD commit hash (7 chars), if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_short: Option<String>,
    /// Whether this is the primary repository worktree.
    pub is_main: bool,
    /// Whether this worktree matches the daemon's active workspace.
    pub is_active: bool,
    /// Whether the worktree has uncommitted staged, modified, or untracked files.
    pub dirty: bool,
    /// Total dirty file count in this worktree.
    pub dirty_count: usize,
    /// Whether Git marked this worktree prunable.
    pub prunable: bool,
}

/// `worktree.list` RPC method.
pub struct WorktreeList;

/// Parameters for `worktree.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeListParams {
    /// Optional workspace path; defaults to the daemon's active workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

/// Result of `worktree.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeListResult {
    /// Whether the target workspace lies inside a Git repository.
    pub is_git_repo: bool,
    /// Main repository root directory, when `is_git_repo` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_root: Option<PathBuf>,
    /// Discovered worktrees with active & dirty status (empty if not a Git repo).
    pub worktrees: Vec<WorktreeItemDto>,
}

impl RpcMethod for WorktreeList {
    const METHOD: &'static str = "worktree.list";
    type Params = WorktreeListParams;
    type Result = WorktreeListResult;
}

/// `worktree.create` RPC method.
pub struct WorktreeCreate;

/// Parameters for `worktree.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeCreateParams {
    /// Optional repository workspace path; defaults to the daemon's active workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// Branch name to create or check out in the new worktree.
    pub branch: String,
    /// Optional base ref/commit when creating a new branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
    /// Whether to switch the active workspace to the new worktree immediately.
    #[serde(default = "default_true")]
    pub switch: bool,
}

/// Result of `worktree.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeCreateResult {
    /// Newly created worktree metadata.
    pub worktree: WorktreeItemDto,
    /// Registered workspace summary for the new worktree.
    pub workspace: WorkspaceSummaryDto,
    /// Whether the daemon switched active workspace to the new worktree.
    pub switched: bool,
}

impl RpcMethod for WorktreeCreate {
    const METHOD: &'static str = "worktree.create";
    type Params = WorktreeCreateParams;
    type Result = WorktreeCreateResult;
}

/// `worktree.remove` RPC method.
pub struct WorktreeRemove;

/// Parameters for `worktree.remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeRemoveParams {
    /// Optional repository workspace path; defaults to the daemon's active workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// Worktree filesystem path to remove.
    pub path: PathBuf,
    /// Force removal even if uncommitted modifications exist.
    #[serde(default)]
    pub force: bool,
    /// Also delete the associated non-protected branch (`git branch -D`) after removal.
    #[serde(default)]
    pub delete_branch: bool,
}

impl RpcMethod for WorktreeRemove {
    const METHOD: &'static str = "worktree.remove";
    type Params = WorktreeRemoveParams;
    type Result = AckResult;
}

// ---------------------------------------------------------------------------
// side_question.*
// ---------------------------------------------------------------------------

/// Conversation turn inside an isolated `side_question.ask` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SideQuestionMessage {
    /// Message role (`"user"` or `"assistant"`).
    pub role: String,
    /// Plain-text content.
    pub content: String,
}

/// `side_question.ask` RPC method.
pub struct SideQuestionAsk;

/// Parameters for `side_question.ask`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SideQuestionAskParams {
    /// User prompt for the side question.
    pub prompt: String,
    /// Prior messages within this isolated side-question tab only.
    #[serde(default)]
    pub history: Vec<SideQuestionMessage>,
    /// Optional provider/model override (`"endpoint_id::model"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Optional workspace path hint for lightweight context label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

/// Result of `side_question.ask`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SideQuestionAskResult {
    /// Assistant answer text.
    pub answer: String,
    /// Optional reasoning/thinking trace emitted by the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// Resolved model identifier.
    pub model: String,
    /// Resolved provider endpoint identifier.
    pub provider_id: String,
    /// Optional token usage payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Value>,
}

impl RpcMethod for SideQuestionAsk {
    const METHOD: &'static str = "side_question.ask";
    type Params = SideQuestionAskParams;
    type Result = SideQuestionAskResult;
}

// ---------------------------------------------------------------------------
// skills.* & mcp.* (re-exported from crate::extensions)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// terminal.*
// ---------------------------------------------------------------------------

/// OS process isolation level active for spawned child processes and PTYs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IsolationLevel {
    /// Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` + optional memory cap).
    JobObject,
    /// Unix process group isolation (`pgid` cleanup on exit/close).
    ProcessGroup,
    /// OS filesystem/network sandbox (e.g. bubblewrap/Landlock/Seatbelt/AppContainer).
    Sandboxed,
    /// No OS-level containment active.
    Unsandboxed,
}

impl IsolationLevel {
    /// Canonical snake-case identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::JobObject => "job_object",
            Self::ProcessGroup => "process_group",
            Self::Sandboxed => "sandboxed",
            Self::Unsandboxed => "unsandboxed",
        }
    }
}

impl std::fmt::Display for IsolationLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

const fn default_terminal_cols() -> u16 {
    120
}

const fn default_terminal_rows() -> u16 {
    30
}

/// Summary of an active or recently exited PTY terminal session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalSessionDto {
    /// Terminal session identifier (`term_<ULID>`).
    pub id: String,
    /// Shell executable name or path.
    pub shell: String,
    /// Resolved working directory.
    pub cwd: PathBuf,
    /// Child process ID if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// Current terminal width in columns.
    pub cols: u16,
    /// Current terminal height in rows.
    pub rows: u16,
    /// Active OS process isolation level.
    pub isolation: IsolationLevel,
    /// Whether the shell process is currently running.
    pub running: bool,
    /// Exit code once the shell has exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Exit timestamp, if the shell has terminated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exited_at: Option<DateTime<Utc>>,
}

/// `terminal.create` RPC method.
pub struct TerminalCreate;

/// Parameters for `terminal.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalCreateParams {
    /// Workspace root directory.
    pub workspace: PathBuf,
    /// Optional working directory (relative to `workspace` or absolute).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// Optional shell executable override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// Initial column count (defaults to 120).
    #[serde(default = "default_terminal_cols")]
    pub cols: u16,
    /// Initial row count (defaults to 30).
    #[serde(default = "default_terminal_rows")]
    pub rows: u16,
}

/// Result of `terminal.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalCreateResult {
    /// Terminal session identifier.
    pub id: String,
    /// Resolved shell executable name or path.
    pub shell: String,
    /// Resolved working directory.
    pub cwd: PathBuf,
    /// Child process ID if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// Active OS process isolation level.
    pub isolation: IsolationLevel,
}

impl RpcMethod for TerminalCreate {
    const METHOD: &'static str = "terminal.create";
    type Params = TerminalCreateParams;
    type Result = TerminalCreateResult;
}

/// `terminal.list` RPC method.
pub struct TerminalList;

/// Result of `terminal.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalListResult {
    /// Active and recently exited terminal sessions.
    pub terminals: Vec<TerminalSessionDto>,
    /// Default host OS process isolation level reported by `axvel-exec`.
    pub default_isolation: IsolationLevel,
}

impl RpcMethod for TerminalList {
    const METHOD: &'static str = "terminal.list";
    type Params = EmptyParams;
    type Result = TerminalListResult;
}

/// `terminal.write` RPC method.
pub struct TerminalWrite;

/// Parameters for `terminal.write`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalWriteParams {
    /// Target terminal session identifier.
    pub id: String,
    /// Base64-encoded raw stdin bytes.
    pub data_b64: String,
}

impl RpcMethod for TerminalWrite {
    const METHOD: &'static str = "terminal.write";
    type Params = TerminalWriteParams;
    type Result = AckResult;
}

/// `terminal.resize` RPC method.
pub struct TerminalResize;

/// Parameters for `terminal.resize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalResizeParams {
    /// Target terminal session identifier.
    pub id: String,
    /// New column count.
    pub cols: u16,
    /// New row count.
    pub rows: u16,
}

impl RpcMethod for TerminalResize {
    const METHOD: &'static str = "terminal.resize";
    type Params = TerminalResizeParams;
    type Result = AckResult;
}

/// `terminal.history` RPC method.
pub struct TerminalHistory;

/// Parameters for `terminal.history`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalHistoryParams {
    /// Target terminal session identifier.
    pub id: String,
}

/// Result of `terminal.history`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalHistoryResult {
    /// Terminal session identifier.
    pub id: String,
    /// Base64-encoded scrollback replay buffer.
    pub data_b64: String,
}

impl RpcMethod for TerminalHistory {
    const METHOD: &'static str = "terminal.history";
    type Params = TerminalHistoryParams;
    type Result = TerminalHistoryResult;
}

/// `terminal.close` RPC method.
pub struct TerminalClose;

/// Parameters for `terminal.close`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalCloseParams {
    /// Target terminal session identifier.
    pub id: String,
}

impl RpcMethod for TerminalClose {
    const METHOD: &'static str = "terminal.close";
    type Params = TerminalCloseParams;
    type Result = AckResult;
}

// ---------------------------------------------------------------------------
// lsp.*
// ---------------------------------------------------------------------------

/// `lsp.status` RPC method.
pub struct LspStatus;

/// Parameters for `lsp.status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LspStatusParams {
    /// Optional workspace root filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

/// Per-language server status entry returned by `lsp.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LspServerStatusDto {
    /// Normalized language identifier (`"rust"`, `"typescript"`, `"svelte"`, `"python"`, `"c"`).
    pub language_id: String,
    /// Configured binary command and arguments.
    pub command: String,
    /// Workspace root this server instance is attached to, if running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// Lifecycle state (`"running"`, `"available"`, `"unavailable"`, `"disabled"`, `"error"`).
    pub state: String,
    /// Whether the server binary was found on `PATH`.
    pub installed: bool,
    /// Resolved executable path when found on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_path: Option<PathBuf>,
    /// Cached error count for this server/workspace.
    pub error_count: usize,
    /// Cached warning count for this server/workspace.
    pub warning_count: usize,
    /// Last startup or protocol error, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Result of `lsp.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LspStatusResult {
    /// Active and detected language servers.
    pub servers: Vec<LspServerStatusDto>,
    /// Total cached error count across matching servers.
    pub total_errors: usize,
    /// Total cached warning count across matching servers.
    pub total_warnings: usize,
}

impl RpcMethod for LspStatus {
    const METHOD: &'static str = "lsp.status";
    type Params = LspStatusParams;
    type Result = LspStatusResult;
}

/// `lsp.diagnostics` RPC method.
pub struct LspDiagnostics;

/// Parameters for `lsp.diagnostics`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LspDiagnosticsParams {
    /// Workspace root directory.
    pub workspace: PathBuf,
    /// Optional file path filter (relative to `workspace` or absolute).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

/// Result of `lsp.diagnostics`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LspDiagnosticsResult {
    /// Workspace root queried.
    pub workspace: PathBuf,
    /// Normalized diagnostics.
    pub diagnostics: Vec<DiagnosticItem>,
    /// Total error count in the returned diagnostics.
    pub total_errors: usize,
    /// Total warning count in the returned diagnostics.
    pub total_warnings: usize,
}

impl RpcMethod for LspDiagnostics {
    const METHOD: &'static str = "lsp.diagnostics";
    type Params = LspDiagnosticsParams;
    type Result = LspDiagnosticsResult;
}

// ---------------------------------------------------------------------------
// hooks.*
// ---------------------------------------------------------------------------

/// `hooks.list` RPC method.
pub struct HooksList;

/// Parameters for `hooks.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HooksListParams {
    /// Optional workspace root to include `<workspace>/.axvel/config.toml` hooks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

/// Most recent execution status for a configured hook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HookExecutionStatusDto {
    /// UTC timestamp of the last execution.
    pub last_run_at: DateTime<Utc>,
    /// Decision or outcome (`"allow"`, `"deny"`, `"modify"`, `"error"`, `"timeout"`).
    pub decision: String,
    /// Execution duration in milliseconds.
    pub duration_ms: u64,
    /// Optional reason, warning, or stderr summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Configured lifecycle hook entry returned by `hooks.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HookEntryDto {
    /// Lifecycle event (`"SessionStart"`, `"PreToolUse"`, `"PostToolUse"`, `"PreCompact"`, `"PostEdit"`, `"Stop"`).
    pub event: String,
    /// Hook display name.
    pub name: String,
    /// Command invocation string or argv.
    pub command: Vec<String>,
    /// Optional tool name or path glob matcher.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    /// Timeout in milliseconds.
    pub timeout_ms: u64,
    /// Failure mode (`"open"` or `"closed"`).
    pub fail_mode: String,
    /// Configuration source (`"user"` or `"workspace"`).
    pub source: String,
    /// Last recorded execution status, if the hook has run in this daemon session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_execution: Option<HookExecutionStatusDto>,
}

/// Result of `hooks.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HooksListResult {
    /// Configured hooks across user and workspace layers.
    pub hooks: Vec<HookEntryDto>,
}

impl RpcMethod for HooksList {
    const METHOD: &'static str = "hooks.list";
    type Params = HooksListParams;
    type Result = HooksListResult;
}

// ---------------------------------------------------------------------------
// usage.*
// ---------------------------------------------------------------------------

/// Normalized token usage summary persisted in `turns.usage_json` and emitted on `turn.completed`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TurnUsageDto {
    /// Prompt / input tokens processed across the turn.
    #[serde(default)]
    pub prompt_tokens: u64,
    /// Normalized input tokens processed across the turn.
    #[serde(default)]
    pub input_tokens: u64,
    /// Completion / output tokens generated across the turn.
    #[serde(default)]
    pub completion_tokens: u64,
    /// Normalized output tokens generated across the turn.
    #[serde(default)]
    pub output_tokens: u64,
    /// Prompt tokens served from KV or provider prompt cache.
    #[serde(default)]
    pub cached_tokens: u64,
    /// Combined input + output tokens across the turn.
    #[serde(default)]
    pub total_tokens: u64,
    /// Model identifier that served the turn, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Provider endpoint identifier that served the turn, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
}

/// `usage.summary` RPC method.
pub struct UsageSummary;

/// Parameters for `usage.summary`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UsageSummaryParams {
    /// Optional session identifier for session-scoped totals and per-turn breakdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// Lookback window in days for recent totals (defaults to `7`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
}

/// Aggregated token counters for a time window or session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UsageTotalsDto {
    /// Total input / prompt tokens.
    pub input_tokens: u64,
    /// Total output / completion tokens.
    pub output_tokens: u64,
    /// Total cached prompt tokens.
    pub cached_tokens: u64,
    /// Combined input + output tokens.
    pub total_tokens: u64,
    /// Cache hit percentage (`0.0..=100.0`).
    pub cache_hit_pct: f64,
    /// Number of completed or usage-bearing turns included.
    pub turn_count: u64,
}

/// Per-turn token usage entry inside a session usage summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TurnUsageItemDto {
    /// Turn identifier.
    pub turn_id: TurnId,
    /// 1-based monotonic turn index within the session.
    pub idx: u32,
    /// Turn lifecycle status.
    pub status: String,
    /// Input / prompt tokens for this turn.
    pub input_tokens: u64,
    /// Output / completion tokens for this turn.
    pub output_tokens: u64,
    /// Cached prompt tokens for this turn.
    pub cached_tokens: u64,
    /// Total tokens (`input_tokens + output_tokens`) for this turn.
    pub total_tokens: u64,
    /// Model identifier used for this turn, if recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Provider endpoint identifier used for this turn, if recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// Turn start timestamp.
    pub started_at: DateTime<Utc>,
    /// Turn completion timestamp, if ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
}

/// Session-scoped token usage totals and per-turn breakdown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SessionUsageSummaryDto {
    /// Target session identifier.
    pub session_id: SessionId,
    /// Aggregated totals across turns in this session.
    pub totals: UsageTotalsDto,
    /// Ordered per-turn usage breakdown.
    pub turns: Vec<TurnUsageItemDto>,
}

/// Cumulative token usage breakdown grouped by model and provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelUsageBreakdownDto {
    /// Model identifier (or `"unknown"` if unrecorded).
    pub model: String,
    /// Provider endpoint identifier (or `"unknown"` if unrecorded).
    pub provider_id: String,
    /// Total input tokens attributed to this model/provider.
    pub input_tokens: u64,
    /// Total output tokens attributed to this model/provider.
    pub output_tokens: u64,
    /// Total cached prompt tokens attributed to this model/provider.
    pub cached_tokens: u64,
    /// Total combined tokens attributed to this model/provider.
    pub total_tokens: u64,
    /// Cache hit percentage (`0.0..=100.0`).
    pub cache_hit_pct: f64,
    /// Number of turns attributed to this model/provider.
    pub turns: u64,
}

/// Result of `usage.summary`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UsageSummaryResult {
    /// Active/requested session usage summary, when `session_id` was supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionUsageSummaryDto>,
    /// Totals for the current UTC day.
    pub today: UsageTotalsDto,
    /// Totals across the configured lookback window (`days`, default 7).
    pub last_7_days: UsageTotalsDto,
    /// All-time workspace/global totals.
    pub all_time: UsageTotalsDto,
    /// Effective lookback window in days.
    pub days: u32,
    /// All-time breakdown grouped by model and provider.
    pub by_model: Vec<ModelUsageBreakdownDto>,
}

impl RpcMethod for UsageSummary {
    const METHOD: &'static str = "usage.summary";
    type Params = UsageSummaryParams;
    type Result = UsageSummaryResult;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventEnvelope;

    #[test]
    fn generates_json_schemas_for_protocol_dtos() {
        let hello_schema = schemars::schema_for!(DaemonHelloParams);
        let hw_schema = schemars::schema_for!(HardwareSnapshot);
        let event_schema = schemars::schema_for!(EventEnvelope);
        let term_create_schema = schemars::schema_for!(TerminalCreateParams);
        let term_list_schema = schemars::schema_for!(TerminalListResult);
        let lsp_status_schema = schemars::schema_for!(LspStatusResult);
        let lsp_diag_schema = schemars::schema_for!(LspDiagnosticsResult);
        let hooks_list_schema = schemars::schema_for!(HooksListResult);
        let wt_remove_schema = schemars::schema_for!(GitWorktreeRemoveParams);
        let turn_usage_schema = schemars::schema_for!(TurnUsageDto);
        let usage_params_schema = schemars::schema_for!(UsageSummaryParams);
        let usage_result_schema = schemars::schema_for!(UsageSummaryResult);
        let orch_start_schema = schemars::schema_for!(OrchestratorStartParams);
        let orch_get_schema = schemars::schema_for!(OrchestratorGetResult);
        let art_doc_schema = schemars::schema_for!(ArtifactDocumentDto);
        let mcp_list_schema = schemars::schema_for!(McpListResult);
        let mcp_upsert_schema = schemars::schema_for!(McpUpsertParams);
        let mcp_test_schema = schemars::schema_for!(McpTestResult);
        let skills_list_schema = schemars::schema_for!(SkillsListResult);
        let skills_upsert_schema = schemars::schema_for!(SkillsUpsertParams);

        assert!(serde_json::to_value(&hello_schema).is_ok());
        assert!(serde_json::to_value(&hw_schema).is_ok());
        assert!(serde_json::to_value(&event_schema).is_ok());
        assert!(serde_json::to_value(&term_create_schema).is_ok());
        assert!(serde_json::to_value(&term_list_schema).is_ok());
        assert!(serde_json::to_value(&lsp_status_schema).is_ok());
        assert!(serde_json::to_value(&lsp_diag_schema).is_ok());
        assert!(serde_json::to_value(&hooks_list_schema).is_ok());
        assert!(serde_json::to_value(&wt_remove_schema).is_ok());
        assert!(serde_json::to_value(&turn_usage_schema).is_ok());
        assert!(serde_json::to_value(&usage_params_schema).is_ok());
        assert!(serde_json::to_value(&usage_result_schema).is_ok());
        assert!(serde_json::to_value(&orch_start_schema).is_ok());
        assert!(serde_json::to_value(&orch_get_schema).is_ok());
        assert!(serde_json::to_value(&art_doc_schema).is_ok());
        assert!(serde_json::to_value(&mcp_list_schema).is_ok());
        assert!(serde_json::to_value(&mcp_upsert_schema).is_ok());
        assert!(serde_json::to_value(&mcp_test_schema).is_ok());
        assert!(serde_json::to_value(&skills_list_schema).is_ok());
        assert!(serde_json::to_value(&skills_upsert_schema).is_ok());
    }

    #[test]
    fn event_topic_round_trip() {
        let topic = EventTopic::MessageDelta;
        assert_eq!(topic.as_str(), "message.delta");
        let parsed: EventTopic = "message.delta".parse().expect("parse topic");
        assert_eq!(parsed, topic);
        assert_eq!(
            "terminal.output"
                .parse::<EventTopic>()
                .expect("parse output"),
            EventTopic::TerminalOutput
        );
        assert_eq!(
            "terminal.exit".parse::<EventTopic>().expect("parse exit"),
            EventTopic::TerminalExit
        );
        assert_eq!(
            "session.updated"
                .parse::<EventTopic>()
                .expect("parse session.updated"),
            EventTopic::SessionUpdated
        );
        assert_eq!(
            "orchestrator.run_updated"
                .parse::<EventTopic>()
                .expect("parse orchestrator.run_updated"),
            EventTopic::OrchestratorRunUpdated
        );
        assert_eq!(
            "orchestrator.node_updated"
                .parse::<EventTopic>()
                .expect("parse orchestrator.node_updated"),
            EventTopic::OrchestratorNodeUpdated
        );
        assert_eq!(
            "artifact.created"
                .parse::<EventTopic>()
                .expect("parse artifact.created"),
            EventTopic::ArtifactCreated
        );
        assert_eq!(
            "browser.updated"
                .parse::<EventTopic>()
                .expect("parse browser.updated"),
            EventTopic::BrowserUpdated
        );
        assert_eq!(
            "browser.console_entry"
                .parse::<EventTopic>()
                .expect("parse browser.console_entry"),
            EventTopic::BrowserConsoleEntry
        );
        assert_eq!(
            "browser.network_entry"
                .parse::<EventTopic>()
                .expect("parse browser.network_entry"),
            EventTopic::BrowserNetworkEntry
        );
        assert_eq!(
            "workspace.changed"
                .parse::<EventTopic>()
                .expect("parse workspace.changed"),
            EventTopic::WorkspaceChanged
        );
        assert!("nonexistent.topic".parse::<EventTopic>().is_err());
    }
}
