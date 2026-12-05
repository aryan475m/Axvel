//! Strongly typed RPC method definitions (`RpcMethod` implementations) and DTOs.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::events::EventTopic;
use crate::hw::HardwareSnapshot;
use crate::ids::{ApprovalId, CheckpointId, ModelId, SessionId, TurnId, WorkspaceId};
use crate::jsonrpc::RpcMethod;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    /// Explore and produce a plan before editing.
    Plan,
    /// Single-agent direct execution loop.
    Direct,
    /// Multi-agent DAG orchestrator mode.
    Orchestrate,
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

/// Installed local model record returned by `model.list_installed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
}

/// `model.list_installed` RPC method.
pub struct ModelListInstalled;

/// Result of `model.list_installed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelListInstalledResult {
    /// Installed models persisted in SQLite.
    pub models: Vec<InstalledModelDto>,
}

impl RpcMethod for ModelListInstalled {
    const METHOD: &'static str = "model.list_installed";
    type Params = EmptyParams;
    type Result = ModelListInstalledResult;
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

// ---------------------------------------------------------------------------
// skills.* & mcp.*
// ---------------------------------------------------------------------------

/// Progressive skill pointer returned by `skills.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillPointerDto {
    /// Skill name.
    pub name: String,
    /// Trigger condition / 1-line summary.
    pub trigger: String,
    /// Source `SKILL.md` path.
    pub source_path: PathBuf,
}

/// `skills.list` RPC method.
pub struct SkillsList;

/// Result of `skills.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillsListResult {
    /// Discovered skills.
    pub skills: Vec<SkillPointerDto>,
}

impl RpcMethod for SkillsList {
    const METHOD: &'static str = "skills.list";
    type Params = EmptyParams;
    type Result = SkillsListResult;
}

/// `skills.reload` RPC method.
pub struct SkillsReload;

/// Result of `skills.reload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillsReloadResult {
    /// Newly added skill names.
    pub added: Vec<String>,
    /// Updated skill names.
    pub updated: Vec<String>,
    /// Removed skill names.
    pub removed: Vec<String>,
}

impl RpcMethod for SkillsReload {
    const METHOD: &'static str = "skills.reload";
    type Params = EmptyParams;
    type Result = SkillsReloadResult;
}

/// MCP server status entry returned by `mcp.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct McpServerDto {
    /// Server name.
    pub name: String,
    /// Transport kind (`"stdio"` or `"http"`).
    pub transport_kind: String,
    /// Whether the server is currently connected/initialized.
    pub connected: bool,
    /// Current schema cache version.
    pub schema_version: u64,
    /// Cached tool count.
    pub tool_count: usize,
    /// Last error, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// `mcp.list` RPC method.
pub struct McpList;

/// Result of `mcp.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct McpListResult {
    /// Configured MCP servers.
    pub servers: Vec<McpServerDto>,
}

impl RpcMethod for McpList {
    const METHOD: &'static str = "mcp.list";
    type Params = EmptyParams;
    type Result = McpListResult;
}

/// `mcp.restart` RPC method.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventEnvelope;

    #[test]
    fn generates_json_schemas_for_protocol_dtos() {
        let hello_schema = schemars::schema_for!(DaemonHelloParams);
        let hw_schema = schemars::schema_for!(HardwareSnapshot);
        let event_schema = schemars::schema_for!(EventEnvelope);

        assert!(serde_json::to_value(&hello_schema).is_ok());
        assert!(serde_json::to_value(&hw_schema).is_ok());
        assert!(serde_json::to_value(&event_schema).is_ok());
    }

    #[test]
    fn event_topic_round_trip() {
        let topic = EventTopic::MessageDelta;
        assert_eq!(topic.as_str(), "message.delta");
        let parsed: EventTopic = "message.delta".parse().expect("parse topic");
        assert_eq!(parsed, topic);
        assert!("nonexistent.topic".parse::<EventTopic>().is_err());
    }
}
