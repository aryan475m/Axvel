//! Strongly typed RPC method definitions (`RpcMethod` implementations) and DTOs.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::events::EventTopic;
use crate::hw::HardwareSnapshot;
use crate::ids::{ApprovalId, CheckpointId, SessionId, TurnId, WorkspaceId};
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
