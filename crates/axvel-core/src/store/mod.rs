//! Single-writer SQLite store actor (WAL mode, `rusqlite_migration`, async handle).

pub mod migrations;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::thread;

use axvel_protocol::events::{EventEnvelope, EventTopic};
use axvel_protocol::ids::{
    ApprovalId, CheckpointId, MessageId, ModelId, SessionId, ToolCallId, TurnId, WorkspaceId,
};
use axvel_protocol::methods::{
    ModelUsageBreakdownDto, SessionMode, SessionSummary, SessionUsageSummaryDto, TurnUsageItemDto,
    UsageSummaryResult, UsageTotalsDto,
};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::error::CoreError;
use crate::store::migrations::MIGRATIONS;

/// Normalize a workspace path for stable SQLite keys and cross-platform comparisons.
///
/// Canonicalizes existing directories/files, strips Windows `\\?\` verbatim prefixes
/// (converting `\\?\UNC\` to `\\`), and uppercases Windows drive letters (`c:\...` -> `C:\...`).
#[must_use]
pub fn normalize_workspace_path(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = resolved.to_string_lossy();
    let stripped = if let Some(unc) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{unc}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    };

    let bytes = stripped.as_bytes();
    if bytes.len() >= 2
        && bytes[0].is_ascii_lowercase()
        && bytes[1] == b':'
        && (bytes.len() == 2 || bytes[2] == b'\\' || bytes[2] == b'/')
    {
        let upper = char::from(bytes[0].to_ascii_uppercase());
        let mut out = stripped;
        out.replace_range(0..1, &upper.to_string());
        return PathBuf::from(out);
    }

    PathBuf::from(stripped)
}

fn default_workspace_name(root: &Path) -> String {
    root.file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| root.to_string_lossy().into_owned())
}

/// Stored workspace record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRecord {
    /// Workspace identifier.
    pub id: WorkspaceId,
    /// Display name (folder basename or custom label).
    pub name: String,
    /// Canonicalized or normalized workspace root path.
    pub root: PathBuf,
    /// UTC creation timestamp.
    pub created_at: DateTime<Utc>,
    /// UTC timestamp when the workspace was last opened/switched to.
    pub last_opened_at: DateTime<Utc>,
    /// Whether this workspace is a linked Git worktree.
    pub is_worktree: bool,
    /// Main repository root path when `is_worktree` is true.
    pub parent_repo_path: Option<PathBuf>,
    /// Whether this workspace is pinned in the workspace switcher.
    pub pinned: bool,
}

/// Parameters for inserting or updating a workspace registry entry.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceUpsertInput {
    /// Target workspace directory path (normalized before persistence).
    pub root: PathBuf,
    /// Optional explicit display name override.
    pub name: Option<String>,
    /// Optional worktree flag update.
    pub is_worktree: Option<bool>,
    /// Optional parent repository path update (`Some(None)` clears it).
    pub parent_repo_path: Option<Option<PathBuf>>,
    /// Optional pin flag update.
    pub pinned: Option<bool>,
    /// Whether to update `last_opened_at` to `Utc::now()` when the row already exists.
    pub touch_last_opened: bool,
}

/// Stored blob index row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobRecord {
    /// Hex-encoded BLAKE3 digest.
    pub hash: String,
    /// Payload size in bytes.
    pub bytes: u64,
    /// MIME type.
    pub mime: String,
    /// UTC creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Stored agent turn record (`turns` table).
#[derive(Debug, Clone, PartialEq)]
pub struct TurnRecord {
    /// Turn identifier.
    pub id: TurnId,
    /// Owning session identifier.
    pub session_id: SessionId,
    /// 1-based monotonic turn index within the session.
    pub idx: u32,
    /// Optional pre-turn checkpoint identifier.
    pub checkpoint_id: Option<CheckpointId>,
    /// Turn lifecycle status (`"running"`, `"completed"`, `"failed"`, `"cancelled"`).
    pub status: String,
    /// Optional token usage JSON summary.
    pub usage_json: Option<Value>,
    /// Start timestamp.
    pub started_at: DateTime<Utc>,
    /// Completion timestamp.
    pub ended_at: Option<DateTime<Utc>>,
}

/// Stored persisted conversation message (`messages` table).
#[derive(Debug, Clone, PartialEq)]
pub struct MessageRecord {
    /// Message identifier.
    pub id: MessageId,
    /// Owning session identifier.
    pub session_id: SessionId,
    /// Associated turn identifier, if any.
    pub turn_id: Option<TurnId>,
    /// 1-based sequence number within the session.
    pub seq: u64,
    /// Role (`"system"`, `"user"`, `"assistant"`, `"tool"`).
    pub role: String,
    /// Serialized message content JSON.
    pub content_json: Value,
    /// Token count recorded for this message.
    pub tokens: u32,
    /// Context tier (`"prefix"`, `"compaction"`, `"tail"`).
    pub tier: String,
}

/// Stored tool call execution record (`tool_calls` table).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCallRecord {
    /// Tool call identifier.
    pub id: ToolCallId,
    /// Owning turn identifier.
    pub turn_id: TurnId,
    /// Tool name.
    pub name: String,
    /// Arguments JSON payload.
    pub args_json: Value,
    /// Policy decision (`"allow"`, `"deny"`, `"ask_allow"`, `"ask_deny"`).
    pub decision: String,
    /// Whether execution succeeded.
    pub ok: bool,
    /// Optional BLAKE3 hash of spilled output blob.
    pub output_blob: Option<String>,
    /// Execution duration in milliseconds.
    pub duration_ms: u64,
}

/// Stored compaction checkpoint (`compactions` table).
#[derive(Debug, Clone, PartialEq)]
pub struct CompactionRecord {
    /// Compaction row identifier.
    pub id: String,
    /// Owning session identifier.
    pub session_id: SessionId,
    /// Highest session message `seq` included in this compaction.
    pub upto_seq: u64,
    /// Structured JSON compaction summary.
    pub summary_json: Value,
    /// Estimated tokens before compaction.
    pub tokens_before: u32,
    /// Estimated tokens after compaction.
    pub tokens_after: u32,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Stored workspace/chat checkpoint (`checkpoints` table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointRecord {
    /// Checkpoint identifier.
    pub id: CheckpointId,
    /// Owning session identifier.
    pub session_id: SessionId,
    /// Associated turn identifier, if any.
    pub turn_id: Option<TurnId>,
    /// Optional shadow git OID.
    pub git_oid: Option<String>,
    /// Session message sequence watermark.
    pub msg_seq: u64,
    /// Kind (`"turn"`, `"pre_rewind"`, `"manual"`).
    pub kind: String,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Stored interactive approval decision (`approvals` table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRecord {
    /// Approval request identifier.
    pub id: ApprovalId,
    /// Optional session identifier.
    pub session_id: Option<SessionId>,
    /// Tool name.
    pub tool: String,
    /// Matched rule/target pattern.
    pub pattern: String,
    /// Decision (`"allow"` or `"deny"`).
    pub decision: String,
    /// Scope (`"once"`, `"session"`, `"project"`).
    pub scope: String,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Stored installed model entry (`installed_models` table).
#[derive(Debug, Clone, PartialEq)]
pub struct InstalledModelRecord {
    /// Model identifier.
    pub id: ModelId,
    /// Source repository.
    pub repo: String,
    /// Model filename.
    pub file: String,
    /// On-disk path.
    pub path: PathBuf,
    /// Verified SHA-256 digest.
    pub sha256: String,
    /// File size in bytes.
    pub bytes: u64,
    /// Format (`"gguf"`, `"openvino"`).
    pub format: String,
    /// Quantization tag, if known.
    pub quant: Option<String>,
    /// Additional metadata JSON.
    pub meta_json: Value,
}

/// Stored inference provider endpoint entry (`endpoints` table).
#[derive(Debug, Clone, PartialEq)]
pub struct StoredEndpointRecord {
    /// Stable provider identifier.
    pub id: String,
    /// Protocol kind (`"open_ai_compat"`, `"anthropic"`, `"gemini"`).
    pub kind: String,
    /// Base URL.
    pub base_url: String,
    /// Optional secret key reference stored in `SecretStore` (never the raw API key).
    pub key_ref: Option<String>,
    /// JSON-serialized list of advertised/configured model identifiers.
    pub models_json: Value,
    /// JSON-serialized routing/endpoint metadata (`is_local`, `default_model`, etc.).
    pub routing_json: Value,
    /// Optional health snapshot JSON.
    pub health_json: Option<Value>,
}

enum DbCmd {
    SchemaVersion(oneshot::Sender<Result<usize, CoreError>>),
    UpsertWorkspace {
        root: PathBuf,
        reply: oneshot::Sender<Result<WorkspaceRecord, CoreError>>,
    },
    RegisterWorkspace {
        input: WorkspaceUpsertInput,
        reply: oneshot::Sender<Result<WorkspaceRecord, CoreError>>,
    },
    ListWorkspaces {
        reply: oneshot::Sender<Result<Vec<WorkspaceRecord>, CoreError>>,
    },
    GetWorkspace {
        id: WorkspaceId,
        reply: oneshot::Sender<Result<WorkspaceRecord, CoreError>>,
    },
    GetWorkspaceByRoot {
        root: PathBuf,
        reply: oneshot::Sender<Result<Option<WorkspaceRecord>, CoreError>>,
    },
    SetWorkspacePinned {
        id: WorkspaceId,
        pinned: bool,
        reply: oneshot::Sender<Result<WorkspaceRecord, CoreError>>,
    },
    RemoveWorkspace {
        id: WorkspaceId,
        reply: oneshot::Sender<Result<bool, CoreError>>,
    },
    RemoveWorkspaceByRoot {
        root: PathBuf,
        reply: oneshot::Sender<Result<bool, CoreError>>,
    },
    CreateSession {
        workspace: PathBuf,
        title: String,
        mode: SessionMode,
        profile: Option<String>,
        reply: oneshot::Sender<Result<SessionSummary, CoreError>>,
    },
    GetSession {
        id: SessionId,
        reply: oneshot::Sender<Result<SessionSummary, CoreError>>,
    },
    ListSessions {
        workspace: Option<PathBuf>,
        reply: oneshot::Sender<Result<Vec<SessionSummary>, CoreError>>,
    },
    RenameSession {
        id: SessionId,
        title: String,
        reply: oneshot::Sender<Result<SessionSummary, CoreError>>,
    },
    UpdateSession {
        id: SessionId,
        mode: Option<SessionMode>,
        profile: Option<Option<String>>,
        reply: oneshot::Sender<Result<SessionSummary, CoreError>>,
    },
    UpdateSessionWorkspace {
        id: SessionId,
        workspace: PathBuf,
        reply: oneshot::Sender<Result<SessionSummary, CoreError>>,
    },
    DeleteSession {
        id: SessionId,
        reply: oneshot::Sender<Result<bool, CoreError>>,
    },
    PruneEmptySessions {
        workspace: Option<PathBuf>,
        reply: oneshot::Sender<Result<usize, CoreError>>,
    },
    RecordBlob {
        hash: String,
        bytes: u64,
        mime: String,
        reply: oneshot::Sender<Result<BlobRecord, CoreError>>,
    },
    GetBlobMeta {
        hash: String,
        reply: oneshot::Sender<Result<Option<BlobRecord>, CoreError>>,
    },
    AppendEvent {
        session_id: Option<SessionId>,
        topic: EventTopic,
        data: Value,
        max_rows: usize,
        reply: oneshot::Sender<Result<EventEnvelope, CoreError>>,
    },
    QueryEventsSince {
        since_seq: u64,
        session_id: Option<SessionId>,
        topics: Vec<EventTopic>,
        limit: usize,
        reply: oneshot::Sender<Result<Vec<EventEnvelope>, CoreError>>,
    },
    LatestEventSeq(oneshot::Sender<Result<u64, CoreError>>),
    CreateTurn {
        session_id: SessionId,
        checkpoint_id: Option<CheckpointId>,
        reply: oneshot::Sender<Result<TurnRecord, CoreError>>,
    },
    CompleteTurn {
        turn_id: TurnId,
        status: String,
        usage_json: Option<Value>,
        reply: oneshot::Sender<Result<TurnRecord, CoreError>>,
    },
    GetTurn {
        turn_id: TurnId,
        reply: oneshot::Sender<Result<TurnRecord, CoreError>>,
    },
    ListTurns {
        session_id: SessionId,
        reply: oneshot::Sender<Result<Vec<TurnRecord>, CoreError>>,
    },
    UsageSummary {
        session_id: Option<SessionId>,
        days: u32,
        reply: oneshot::Sender<Result<UsageSummaryResult, CoreError>>,
    },
    AppendMessage {
        session_id: SessionId,
        turn_id: Option<TurnId>,
        role: String,
        content_json: Value,
        tokens: u32,
        tier: String,
        reply: oneshot::Sender<Result<MessageRecord, CoreError>>,
    },
    ListMessages {
        session_id: SessionId,
        after_seq: u64,
        limit: usize,
        reply: oneshot::Sender<Result<Vec<MessageRecord>, CoreError>>,
    },
    ListMessagesInRange {
        session_id: SessionId,
        from_seq: u64,
        to_seq: u64,
        reply: oneshot::Sender<Result<Vec<MessageRecord>, CoreError>>,
    },
    LatestMessageSeq {
        session_id: SessionId,
        reply: oneshot::Sender<Result<u64, CoreError>>,
    },
    TruncateMessagesAfter {
        session_id: SessionId,
        max_seq: u64,
        reply: oneshot::Sender<Result<usize, CoreError>>,
    },
    RecordToolCall {
        record: ToolCallRecord,
        reply: oneshot::Sender<Result<ToolCallRecord, CoreError>>,
    },
    ListToolCalls {
        turn_id: TurnId,
        reply: oneshot::Sender<Result<Vec<ToolCallRecord>, CoreError>>,
    },
    RecordCompaction {
        session_id: SessionId,
        upto_seq: u64,
        summary_json: Value,
        tokens_before: u32,
        tokens_after: u32,
        reply: oneshot::Sender<Result<CompactionRecord, CoreError>>,
    },
    LatestCompaction {
        session_id: SessionId,
        reply: oneshot::Sender<Result<Option<CompactionRecord>, CoreError>>,
    },
    CreateCheckpoint {
        session_id: SessionId,
        turn_id: Option<TurnId>,
        git_oid: Option<String>,
        msg_seq: u64,
        kind: String,
        reply: oneshot::Sender<Result<CheckpointRecord, CoreError>>,
    },
    GetCheckpoint {
        id: CheckpointId,
        reply: oneshot::Sender<Result<CheckpointRecord, CoreError>>,
    },
    ListCheckpoints {
        session_id: SessionId,
        reply: oneshot::Sender<Result<Vec<CheckpointRecord>, CoreError>>,
    },
    RecordApproval {
        record: ApprovalRecord,
        reply: oneshot::Sender<Result<ApprovalRecord, CoreError>>,
    },
    ListApprovals {
        session_id: Option<SessionId>,
        reply: oneshot::Sender<Result<Vec<ApprovalRecord>, CoreError>>,
    },
    UpsertInstalledModel {
        record: InstalledModelRecord,
        reply: oneshot::Sender<Result<InstalledModelRecord, CoreError>>,
    },
    ListInstalledModels {
        reply: oneshot::Sender<Result<Vec<InstalledModelRecord>, CoreError>>,
    },
    UpsertEndpoint {
        record: StoredEndpointRecord,
        reply: oneshot::Sender<Result<StoredEndpointRecord, CoreError>>,
    },
    ListEndpoints {
        reply: oneshot::Sender<Result<Vec<StoredEndpointRecord>, CoreError>>,
    },
    DeleteEndpoint {
        id: String,
        reply: oneshot::Sender<Result<bool, CoreError>>,
    },
    SaveRoutingPolicy {
        policy_json: Value,
        reply: oneshot::Sender<Result<(), CoreError>>,
    },
    LoadRoutingPolicy {
        reply: oneshot::Sender<Result<Option<Value>, CoreError>>,
    },
    WithConn(Box<dyn FnOnce(&mut Connection) + Send>),
    Shutdown(oneshot::Sender<()>),
}

/// Async handle to the single-writer SQLite actor thread.
#[derive(Clone)]
pub struct Store {
    tx: mpsc::Sender<DbCmd>,
}

impl Store {
    /// Open (or create) an on-disk SQLite database in WAL mode and run migrations.
    pub async fn open(path: &Path) -> Result<Self, CoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let path_owned = path.to_path_buf();
        Self::spawn_actor(move || open_file_connection(&path_owned)).await
    }

    /// Open an isolated in-memory SQLite database (primarily for tests) and run migrations.
    pub async fn open_in_memory() -> Result<Self, CoreError> {
        Self::spawn_actor(open_memory_connection).await
    }

    async fn spawn_actor<F>(opener: F) -> Result<Self, CoreError>
    where
        F: FnOnce() -> Result<Connection, CoreError> + Send + 'static,
    {
        let (init_tx, init_rx) = oneshot::channel::<Result<(), CoreError>>();
        let (tx, mut rx) = mpsc::channel::<DbCmd>(256);

        thread::Builder::new()
            .name("axvel-sqlite-actor".into())
            .spawn(move || {
                let mut conn = match opener() {
                    Ok(c) => {
                        let _ = init_tx.send(Ok(()));
                        c
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };

                while let Some(cmd) = rx.blocking_recv() {
                    match cmd {
                        DbCmd::SchemaVersion(reply) => {
                            let _ = reply.send(query_schema_version(&conn));
                        }
                        DbCmd::UpsertWorkspace { root, reply } => {
                            let _ = reply.send(upsert_workspace(&conn, &root));
                        }
                        DbCmd::RegisterWorkspace { input, reply } => {
                            let _ = reply.send(register_workspace(&conn, input));
                        }
                        DbCmd::ListWorkspaces { reply } => {
                            let _ = reply.send(list_workspaces(&conn));
                        }
                        DbCmd::GetWorkspace { id, reply } => {
                            let _ = reply.send(get_workspace(&conn, &id));
                        }
                        DbCmd::GetWorkspaceByRoot { root, reply } => {
                            let _ = reply.send(get_workspace_by_root(&conn, &root));
                        }
                        DbCmd::SetWorkspacePinned { id, pinned, reply } => {
                            let _ = reply.send(set_workspace_pinned(&conn, &id, pinned));
                        }
                        DbCmd::RemoveWorkspace { id, reply } => {
                            let _ = reply.send(remove_workspace(&conn, &id));
                        }
                        DbCmd::RemoveWorkspaceByRoot { root, reply } => {
                            let _ = reply.send(remove_workspace_by_root(&conn, &root));
                        }
                        DbCmd::CreateSession {
                            workspace,
                            title,
                            mode,
                            profile,
                            reply,
                        } => {
                            let _ = reply.send(create_session(
                                &mut conn,
                                &workspace,
                                &title,
                                mode,
                                profile.as_deref(),
                            ));
                        }
                        DbCmd::GetSession { id, reply } => {
                            let _ = reply.send(get_session(&conn, &id));
                        }
                        DbCmd::ListSessions { workspace, reply } => {
                            let _ = reply.send(list_sessions(&conn, workspace.as_deref()));
                        }
                        DbCmd::RenameSession { id, title, reply } => {
                            let _ = reply.send(rename_session(&conn, &id, &title));
                        }
                        DbCmd::UpdateSession {
                            id,
                            mode,
                            profile,
                            reply,
                        } => {
                            let _ = reply.send(update_session(&conn, &id, mode, profile));
                        }
                        DbCmd::UpdateSessionWorkspace {
                            id,
                            workspace,
                            reply,
                        } => {
                            let _ = reply.send(update_session_workspace(&conn, &id, &workspace));
                        }
                        DbCmd::DeleteSession { id, reply } => {
                            let _ = reply.send(delete_session(&conn, &id));
                        }
                        DbCmd::PruneEmptySessions { workspace, reply } => {
                            let _ = reply.send(prune_empty_sessions(&conn, workspace.as_deref()));
                        }
                        DbCmd::RecordBlob {
                            hash,
                            bytes,
                            mime,
                            reply,
                        } => {
                            let _ = reply.send(record_blob(&conn, &hash, bytes, &mime));
                        }
                        DbCmd::GetBlobMeta { hash, reply } => {
                            let _ = reply.send(get_blob_meta(&conn, &hash));
                        }
                        DbCmd::AppendEvent {
                            session_id,
                            topic,
                            data,
                            max_rows,
                            reply,
                        } => {
                            let _ = reply.send(append_event(
                                &mut conn,
                                session_id.as_ref(),
                                topic,
                                &data,
                                max_rows,
                            ));
                        }
                        DbCmd::QueryEventsSince {
                            since_seq,
                            session_id,
                            topics,
                            limit,
                            reply,
                        } => {
                            let _ = reply.send(query_events_since(
                                &conn,
                                since_seq,
                                session_id.as_ref(),
                                &topics,
                                limit,
                            ));
                        }
                        DbCmd::LatestEventSeq(reply) => {
                            let _ = reply.send(latest_event_seq(&conn));
                        }
                        DbCmd::CreateTurn {
                            session_id,
                            checkpoint_id,
                            reply,
                        } => {
                            let _ = reply.send(create_turn(
                                &mut conn,
                                &session_id,
                                checkpoint_id.as_ref(),
                            ));
                        }
                        DbCmd::CompleteTurn {
                            turn_id,
                            status,
                            usage_json,
                            reply,
                        } => {
                            let _ = reply.send(complete_turn(
                                &mut conn,
                                &turn_id,
                                &status,
                                usage_json.as_ref(),
                            ));
                        }
                        DbCmd::GetTurn { turn_id, reply } => {
                            let _ = reply.send(get_turn(&conn, &turn_id));
                        }
                        DbCmd::ListTurns { session_id, reply } => {
                            let _ = reply.send(list_turns(&conn, &session_id));
                        }
                        DbCmd::UsageSummary {
                            session_id,
                            days,
                            reply,
                        } => {
                            let _ =
                                reply.send(query_usage_summary(&conn, session_id.as_ref(), days));
                        }
                        DbCmd::AppendMessage {
                            session_id,
                            turn_id,
                            role,
                            content_json,
                            tokens,
                            tier,
                            reply,
                        } => {
                            let _ = reply.send(append_message(
                                &mut conn,
                                &session_id,
                                turn_id.as_ref(),
                                &role,
                                &content_json,
                                tokens,
                                &tier,
                            ));
                        }
                        DbCmd::ListMessages {
                            session_id,
                            after_seq,
                            limit,
                            reply,
                        } => {
                            let _ = reply.send(list_messages(&conn, &session_id, after_seq, limit));
                        }
                        DbCmd::ListMessagesInRange {
                            session_id,
                            from_seq,
                            to_seq,
                            reply,
                        } => {
                            let _ = reply.send(list_messages_in_range(
                                &conn,
                                &session_id,
                                from_seq,
                                to_seq,
                            ));
                        }
                        DbCmd::LatestMessageSeq { session_id, reply } => {
                            let _ = reply.send(latest_message_seq(&conn, &session_id));
                        }
                        DbCmd::TruncateMessagesAfter {
                            session_id,
                            max_seq,
                            reply,
                        } => {
                            let _ =
                                reply.send(truncate_messages_after(&conn, &session_id, max_seq));
                        }
                        DbCmd::RecordToolCall { record, reply } => {
                            let _ = reply.send(record_tool_call(&conn, record));
                        }
                        DbCmd::ListToolCalls { turn_id, reply } => {
                            let _ = reply.send(list_tool_calls(&conn, &turn_id));
                        }
                        DbCmd::RecordCompaction {
                            session_id,
                            upto_seq,
                            summary_json,
                            tokens_before,
                            tokens_after,
                            reply,
                        } => {
                            let _ = reply.send(record_compaction(
                                &conn,
                                &session_id,
                                upto_seq,
                                &summary_json,
                                tokens_before,
                                tokens_after,
                            ));
                        }
                        DbCmd::LatestCompaction { session_id, reply } => {
                            let _ = reply.send(latest_compaction(&conn, &session_id));
                        }
                        DbCmd::CreateCheckpoint {
                            session_id,
                            turn_id,
                            git_oid,
                            msg_seq,
                            kind,
                            reply,
                        } => {
                            let _ = reply.send(create_checkpoint(
                                &conn,
                                &session_id,
                                turn_id.as_ref(),
                                git_oid.as_deref(),
                                msg_seq,
                                &kind,
                            ));
                        }
                        DbCmd::GetCheckpoint { id, reply } => {
                            let _ = reply.send(get_checkpoint(&conn, &id));
                        }
                        DbCmd::ListCheckpoints { session_id, reply } => {
                            let _ = reply.send(list_checkpoints(&conn, &session_id));
                        }
                        DbCmd::RecordApproval { record, reply } => {
                            let _ = reply.send(record_approval(&conn, record));
                        }
                        DbCmd::ListApprovals { session_id, reply } => {
                            let _ = reply.send(list_approvals(&conn, session_id.as_ref()));
                        }
                        DbCmd::UpsertInstalledModel { record, reply } => {
                            let _ = reply.send(upsert_installed_model(&conn, record));
                        }
                        DbCmd::ListInstalledModels { reply } => {
                            let _ = reply.send(list_installed_models(&conn));
                        }
                        DbCmd::UpsertEndpoint { record, reply } => {
                            let _ = reply.send(upsert_endpoint(&conn, record));
                        }
                        DbCmd::ListEndpoints { reply } => {
                            let _ = reply.send(list_endpoints(&conn));
                        }
                        DbCmd::DeleteEndpoint { id, reply } => {
                            let _ = reply.send(delete_endpoint(&conn, &id));
                        }
                        DbCmd::SaveRoutingPolicy { policy_json, reply } => {
                            let _ = reply.send(save_routing_policy(&conn, policy_json));
                        }
                        DbCmd::LoadRoutingPolicy { reply } => {
                            let _ = reply.send(load_routing_policy(&conn));
                        }
                        DbCmd::WithConn(task) => {
                            task(&mut conn);
                        }
                        DbCmd::Shutdown(reply) => {
                            let _ = reply.send(());
                            break;
                        }
                    }
                }
            })
            .map_err(CoreError::Io)?;

        init_rx.await.map_err(|_| CoreError::StoreClosed)??;
        Ok(Self { tx })
    }

    async fn call<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<Result<T, CoreError>>) -> DbCmd,
    ) -> Result<T, CoreError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(build(reply_tx))
            .await
            .map_err(|_| CoreError::StoreClosed)?;
        reply_rx.await.map_err(|_| CoreError::StoreClosed)?
    }

    /// Return the current SQLite `PRAGMA user_version` schema level.
    pub async fn schema_version(&self) -> Result<usize, CoreError> {
        self.call(DbCmd::SchemaVersion).await
    }

    /// Execute a synchronous closure with exclusive access to the SQLite actor's connection.
    ///
    /// Callers must never invoke async [`Store`] methods from inside `f`, as that would deadlock
    /// the single-writer SQLite actor.
    pub async fn with_connection<T, F>(&self, f: F) -> Result<T, CoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, CoreError> + Send + 'static,
    {
        let (reply_tx, reply_rx) = oneshot::channel::<Result<T, CoreError>>();
        let task: Box<dyn FnOnce(&mut Connection) + Send> = Box::new(move |conn| {
            let _ = reply_tx.send(f(conn));
        });
        self.tx
            .send(DbCmd::WithConn(task))
            .await
            .map_err(|_| CoreError::StoreClosed)?;
        reply_rx.await.map_err(|_| CoreError::StoreClosed)?
    }

    /// Insert or fetch the workspace row for `root`.
    pub async fn upsert_workspace(&self, root: &Path) -> Result<WorkspaceRecord, CoreError> {
        let root_owned = root.to_path_buf();
        self.call(|reply| DbCmd::UpsertWorkspace {
            root: root_owned,
            reply,
        })
        .await
    }

    /// Insert or update a workspace registry entry with metadata and optional `last_opened_at` touch.
    pub async fn register_workspace(
        &self,
        input: WorkspaceUpsertInput,
    ) -> Result<WorkspaceRecord, CoreError> {
        self.call(|reply| DbCmd::RegisterWorkspace { input, reply })
            .await
    }

    /// List visible registered workspaces ordered by `pinned DESC`, then `last_opened_at DESC`.
    pub async fn list_workspaces(&self) -> Result<Vec<WorkspaceRecord>, CoreError> {
        self.call(|reply| DbCmd::ListWorkspaces { reply }).await
    }

    /// Retrieve a workspace record by identifier.
    pub async fn get_workspace(&self, id: &WorkspaceId) -> Result<WorkspaceRecord, CoreError> {
        let id = id.clone();
        self.call(|reply| DbCmd::GetWorkspace { id, reply }).await
    }

    /// Look up a workspace record by its root path (normalized before query).
    pub async fn get_workspace_by_root(
        &self,
        root: &Path,
    ) -> Result<Option<WorkspaceRecord>, CoreError> {
        let root_owned = root.to_path_buf();
        self.call(|reply| DbCmd::GetWorkspaceByRoot {
            root: root_owned,
            reply,
        })
        .await
    }

    /// Toggle the pinned state of a registered workspace.
    pub async fn set_workspace_pinned(
        &self,
        id: &WorkspaceId,
        pinned: bool,
    ) -> Result<WorkspaceRecord, CoreError> {
        let id = id.clone();
        self.call(|reply| DbCmd::SetWorkspacePinned { id, pinned, reply })
            .await
    }

    /// Remove a workspace from the recents registry (preserving sessions if any exist).
    pub async fn remove_workspace(&self, id: &WorkspaceId) -> Result<bool, CoreError> {
        let id = id.clone();
        self.call(|reply| DbCmd::RemoveWorkspace { id, reply })
            .await
    }

    /// Remove a workspace from the recents registry by root path.
    pub async fn remove_workspace_by_root(&self, root: &Path) -> Result<bool, CoreError> {
        let root_owned = root.to_path_buf();
        self.call(|reply| DbCmd::RemoveWorkspaceByRoot {
            root: root_owned,
            reply,
        })
        .await
    }

    /// Create a new session (auto-creating the workspace row if absent).
    pub async fn create_session(
        &self,
        workspace: &Path,
        title: impl Into<String>,
        mode: SessionMode,
        profile: Option<String>,
    ) -> Result<SessionSummary, CoreError> {
        let workspace_owned = workspace.to_path_buf();
        let title_owned = title.into();
        self.call(|reply| DbCmd::CreateSession {
            workspace: workspace_owned,
            title: title_owned,
            mode,
            profile,
            reply,
        })
        .await
    }

    /// Retrieve a session by ID.
    pub async fn get_session(&self, id: &SessionId) -> Result<SessionSummary, CoreError> {
        let id = id.clone();
        self.call(|reply| DbCmd::GetSession { id, reply }).await
    }

    /// List sessions, optionally filtered by workspace root.
    pub async fn list_sessions(
        &self,
        workspace: Option<&Path>,
    ) -> Result<Vec<SessionSummary>, CoreError> {
        let workspace = workspace.map(Path::to_path_buf);
        self.call(|reply| DbCmd::ListSessions { workspace, reply })
            .await
    }

    /// Rename an existing session.
    pub async fn rename_session(
        &self,
        id: &SessionId,
        title: impl Into<String>,
    ) -> Result<SessionSummary, CoreError> {
        let id = id.clone();
        let title = title.into();
        self.call(|reply| DbCmd::RenameSession { id, title, reply })
            .await
    }

    /// Update an existing session's mode and/or profile.
    pub async fn update_session(
        &self,
        id: &SessionId,
        mode: Option<SessionMode>,
        profile: Option<Option<String>>,
    ) -> Result<SessionSummary, CoreError> {
        let id = id.clone();
        self.call(|reply| DbCmd::UpdateSession {
            id,
            mode,
            profile,
            reply,
        })
        .await
    }

    /// Rebind an existing session to a different workspace/worktree root.
    pub async fn update_session_workspace(
        &self,
        id: &SessionId,
        workspace: &Path,
    ) -> Result<SessionSummary, CoreError> {
        let id = id.clone();
        let workspace = workspace.to_path_buf();
        self.call(|reply| DbCmd::UpdateSessionWorkspace {
            id,
            workspace,
            reply,
        })
        .await
    }

    /// Delete a session by ID. Returns `true` if a row was removed.
    pub async fn delete_session(&self, id: &SessionId) -> Result<bool, CoreError> {
        let id = id.clone();
        self.call(|reply| DbCmd::DeleteSession { id, reply }).await
    }

    /// Delete sessions that have neither persisted messages nor persisted turns.
    pub async fn prune_empty_sessions(&self, workspace: Option<&Path>) -> Result<usize, CoreError> {
        let workspace = workspace.map(Path::to_path_buf);
        self.call(|reply| DbCmd::PruneEmptySessions { workspace, reply })
            .await
    }

    /// Record or update metadata for a stored content-addressed blob.
    pub async fn record_blob(
        &self,
        hash: impl Into<String>,
        bytes: u64,
        mime: impl Into<String>,
    ) -> Result<BlobRecord, CoreError> {
        let hash = hash.into();
        let mime = mime.into();
        self.call(|reply| DbCmd::RecordBlob {
            hash,
            bytes,
            mime,
            reply,
        })
        .await
    }

    /// Fetch recorded metadata for a blob hash if present.
    pub async fn get_blob_meta(
        &self,
        hash: impl Into<String>,
    ) -> Result<Option<BlobRecord>, CoreError> {
        let hash = hash.into();
        self.call(|reply| DbCmd::GetBlobMeta { hash, reply }).await
    }

    /// Append an event to the SQLite event log, assigning a monotonic `seq` and ring-trimming old rows.
    pub async fn append_event(
        &self,
        session_id: Option<SessionId>,
        topic: EventTopic,
        data: Value,
        max_rows: usize,
    ) -> Result<EventEnvelope, CoreError> {
        self.call(|reply| DbCmd::AppendEvent {
            session_id,
            topic,
            data,
            max_rows,
            reply,
        })
        .await
    }

    /// Replay events strictly after `since_seq` (`seq > since_seq`) matching optional filters.
    pub async fn query_events_since(
        &self,
        since_seq: u64,
        session_id: Option<SessionId>,
        topics: Vec<EventTopic>,
        limit: usize,
    ) -> Result<Vec<EventEnvelope>, CoreError> {
        self.call(|reply| DbCmd::QueryEventsSince {
            since_seq,
            session_id,
            topics,
            limit,
            reply,
        })
        .await
    }

    /// Return the highest persisted event `seq`, or `0` if the log is empty.
    pub async fn latest_event_seq(&self) -> Result<u64, CoreError> {
        self.call(DbCmd::LatestEventSeq).await
    }

    /// Create a new turn row for `session_id` with monotonic `idx`.
    pub async fn create_turn(
        &self,
        session_id: &SessionId,
        checkpoint_id: Option<&CheckpointId>,
    ) -> Result<TurnRecord, CoreError> {
        let session_id = session_id.clone();
        let checkpoint_id = checkpoint_id.cloned();
        self.call(|reply| DbCmd::CreateTurn {
            session_id,
            checkpoint_id,
            reply,
        })
        .await
    }

    /// Mark an existing turn finished (`"completed"`, `"failed"`, or `"cancelled"`) and update `sessions.updated_at`.
    pub async fn complete_turn(
        &self,
        turn_id: &TurnId,
        status: impl Into<String>,
        usage_json: Option<Value>,
    ) -> Result<TurnRecord, CoreError> {
        let turn_id = turn_id.clone();
        let status = status.into();
        self.call(|reply| DbCmd::CompleteTurn {
            turn_id,
            status,
            usage_json,
            reply,
        })
        .await
    }

    /// Retrieve a single turn by ID.
    pub async fn get_turn(&self, turn_id: &TurnId) -> Result<TurnRecord, CoreError> {
        let turn_id = turn_id.clone();
        self.call(|reply| DbCmd::GetTurn { turn_id, reply }).await
    }

    /// List turns belonging to `session_id` in chronological order.
    pub async fn list_turns(&self, session_id: &SessionId) -> Result<Vec<TurnRecord>, CoreError> {
        let session_id = session_id.clone();
        self.call(|reply| DbCmd::ListTurns { session_id, reply })
            .await
    }

    /// Aggregate token usage across the optional active `session_id` and global/workspace turns.
    pub async fn usage_summary(
        &self,
        session_id: Option<&SessionId>,
        days: Option<u32>,
    ) -> Result<UsageSummaryResult, CoreError> {
        let session_id = session_id.cloned();
        let days = days.unwrap_or(7).max(1);
        self.call(|reply| DbCmd::UsageSummary {
            session_id,
            days,
            reply,
        })
        .await
    }

    /// Append a message row to `session_id`, assigning the next monotonic `seq`.
    pub async fn append_message(
        &self,
        session_id: &SessionId,
        turn_id: Option<&TurnId>,
        role: impl Into<String>,
        content_json: Value,
        tokens: u32,
        tier: impl Into<String>,
    ) -> Result<MessageRecord, CoreError> {
        let session_id = session_id.clone();
        let turn_id = turn_id.cloned();
        let role = role.into();
        let tier = tier.into();
        self.call(|reply| DbCmd::AppendMessage {
            session_id,
            turn_id,
            role,
            content_json,
            tokens,
            tier,
            reply,
        })
        .await
    }

    /// List messages for `session_id` with `seq > after_seq`.
    pub async fn list_messages(
        &self,
        session_id: &SessionId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<MessageRecord>, CoreError> {
        let session_id = session_id.clone();
        self.call(|reply| DbCmd::ListMessages {
            session_id,
            after_seq,
            limit,
            reply,
        })
        .await
    }

    /// List messages for `session_id` in inclusive sequence range `[from_seq, to_seq]`.
    pub async fn list_messages_in_range(
        &self,
        session_id: &SessionId,
        from_seq: u64,
        to_seq: u64,
    ) -> Result<Vec<MessageRecord>, CoreError> {
        let session_id = session_id.clone();
        self.call(|reply| DbCmd::ListMessagesInRange {
            session_id,
            from_seq,
            to_seq,
            reply,
        })
        .await
    }

    /// Return the highest persisted message `seq` for `session_id`, or `0` if empty.
    pub async fn latest_message_seq(&self, session_id: &SessionId) -> Result<u64, CoreError> {
        let session_id = session_id.clone();
        self.call(|reply| DbCmd::LatestMessageSeq { session_id, reply })
            .await
    }

    /// Delete messages with `seq > max_seq` for `session_id` (used by `turn.rewind`).
    pub async fn truncate_messages_after(
        &self,
        session_id: &SessionId,
        max_seq: u64,
    ) -> Result<usize, CoreError> {
        let session_id = session_id.clone();
        self.call(|reply| DbCmd::TruncateMessagesAfter {
            session_id,
            max_seq,
            reply,
        })
        .await
    }

    /// Persist a tool call execution record.
    pub async fn record_tool_call(
        &self,
        record: ToolCallRecord,
    ) -> Result<ToolCallRecord, CoreError> {
        self.call(|reply| DbCmd::RecordToolCall { record, reply })
            .await
    }

    /// List tool calls associated with `turn_id`.
    pub async fn list_tool_calls(
        &self,
        turn_id: &TurnId,
    ) -> Result<Vec<ToolCallRecord>, CoreError> {
        let turn_id = turn_id.clone();
        self.call(|reply| DbCmd::ListToolCalls { turn_id, reply })
            .await
    }

    /// Persist a compaction checkpoint summary.
    pub async fn record_compaction(
        &self,
        session_id: &SessionId,
        upto_seq: u64,
        summary_json: Value,
        tokens_before: u32,
        tokens_after: u32,
    ) -> Result<CompactionRecord, CoreError> {
        let session_id = session_id.clone();
        self.call(|reply| DbCmd::RecordCompaction {
            session_id,
            upto_seq,
            summary_json,
            tokens_before,
            tokens_after,
            reply,
        })
        .await
    }

    /// Fetch the most recent compaction record for `session_id`, if any.
    pub async fn latest_compaction(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<CompactionRecord>, CoreError> {
        let session_id = session_id.clone();
        self.call(|reply| DbCmd::LatestCompaction { session_id, reply })
            .await
    }

    /// Create a workspace/chat checkpoint row.
    pub async fn create_checkpoint(
        &self,
        session_id: &SessionId,
        turn_id: Option<&TurnId>,
        git_oid: Option<&str>,
        msg_seq: u64,
        kind: impl Into<String>,
    ) -> Result<CheckpointRecord, CoreError> {
        let session_id = session_id.clone();
        let turn_id = turn_id.cloned();
        let git_oid = git_oid.map(str::to_owned);
        let kind = kind.into();
        self.call(|reply| DbCmd::CreateCheckpoint {
            session_id,
            turn_id,
            git_oid,
            msg_seq,
            kind,
            reply,
        })
        .await
    }

    /// Fetch a checkpoint by ID.
    pub async fn get_checkpoint(&self, id: &CheckpointId) -> Result<CheckpointRecord, CoreError> {
        let id = id.clone();
        self.call(|reply| DbCmd::GetCheckpoint { id, reply }).await
    }

    /// List checkpoints for `session_id` in chronological order.
    pub async fn list_checkpoints(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<CheckpointRecord>, CoreError> {
        let session_id = session_id.clone();
        self.call(|reply| DbCmd::ListCheckpoints { session_id, reply })
            .await
    }

    /// Record an interactive approval decision.
    pub async fn record_approval(
        &self,
        record: ApprovalRecord,
    ) -> Result<ApprovalRecord, CoreError> {
        self.call(|reply| DbCmd::RecordApproval { record, reply })
            .await
    }

    /// List recorded approvals, optionally filtered by `session_id`.
    pub async fn list_approvals(
        &self,
        session_id: Option<&SessionId>,
    ) -> Result<Vec<ApprovalRecord>, CoreError> {
        let session_id = session_id.cloned();
        self.call(|reply| DbCmd::ListApprovals { session_id, reply })
            .await
    }

    /// Insert or update an installed model row.
    pub async fn upsert_installed_model(
        &self,
        record: InstalledModelRecord,
    ) -> Result<InstalledModelRecord, CoreError> {
        self.call(|reply| DbCmd::UpsertInstalledModel { record, reply })
            .await
    }

    /// List all installed models registered in SQLite.
    pub async fn list_installed_models(&self) -> Result<Vec<InstalledModelRecord>, CoreError> {
        self.call(|reply| DbCmd::ListInstalledModels { reply })
            .await
    }

    /// Insert or update a persisted provider endpoint record.
    pub async fn upsert_endpoint(
        &self,
        record: StoredEndpointRecord,
    ) -> Result<StoredEndpointRecord, CoreError> {
        self.call(|reply| DbCmd::UpsertEndpoint { record, reply })
            .await
    }

    /// List all persisted provider endpoint records (excluding internal routing sentinel).
    pub async fn list_endpoints(&self) -> Result<Vec<StoredEndpointRecord>, CoreError> {
        self.call(|reply| DbCmd::ListEndpoints { reply }).await
    }

    /// Delete a persisted provider endpoint record. Returns `true` if removed.
    pub async fn delete_endpoint(&self, id: impl Into<String>) -> Result<bool, CoreError> {
        let id = id.into();
        self.call(|reply| DbCmd::DeleteEndpoint { id, reply }).await
    }

    /// Persist the serialized `RoutingPolicy` JSON in SQLite.
    pub async fn save_routing_policy(&self, policy_json: Value) -> Result<(), CoreError> {
        self.call(|reply| DbCmd::SaveRoutingPolicy { policy_json, reply })
            .await
    }

    /// Load the persisted `RoutingPolicy` JSON if set.
    pub async fn load_routing_policy(&self) -> Result<Option<Value>, CoreError> {
        self.call(|reply| DbCmd::LoadRoutingPolicy { reply }).await
    }

    /// Gracefully flush and stop the SQLite actor thread.
    pub async fn shutdown(&self) {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(DbCmd::Shutdown(tx)).await.is_ok() {
            let _ = rx.await;
        }
    }
}

fn open_file_connection(path: &Path) -> Result<Connection, CoreError> {
    let mut conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA foreign_keys=ON;
         PRAGMA busy_timeout=5000;",
    )?;
    MIGRATIONS.to_latest(&mut conn)?;
    deduplicate_workspaces(&mut conn)?;
    Ok(conn)
}

fn open_memory_connection() -> Result<Connection, CoreError> {
    let mut conn = Connection::open_in_memory()?;
    conn.execute_batch("PRAGMA foreign_keys=ON;")?;
    MIGRATIONS.to_latest(&mut conn)?;
    deduplicate_workspaces(&mut conn)?;
    Ok(conn)
}

struct RawWorkspaceRow {
    id: String,
    root: String,
    name: String,
    last_opened_at: String,
    is_worktree: i64,
    parent_repo_path: Option<String>,
    pinned: i64,
    hidden: i64,
}

fn deduplicate_workspaces(conn: &mut Connection) -> Result<(), CoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, root, name, last_opened_at, is_worktree, parent_repo_path, pinned, hidden
         FROM workspaces",
    )?;
    let rows_iter = stmt.query_map([], |row| {
        Ok(RawWorkspaceRow {
            id: row.get(0)?,
            root: row.get(1)?,
            name: row.get(2)?,
            last_opened_at: row.get(3)?,
            is_worktree: row.get(4)?,
            parent_repo_path: row.get(5)?,
            pinned: row.get(6)?,
            hidden: row.get(7)?,
        })
    })?;

    let mut groups: BTreeMap<String, Vec<RawWorkspaceRow>> = BTreeMap::new();
    for item in rows_iter {
        let row = item?;
        let key = normalize_workspace_path(Path::new(&row.root))
            .to_string_lossy()
            .into_owned();
        groups.entry(key).or_default().push(row);
    }
    drop(stmt);

    let needs_work = groups.iter().any(|(norm_root, rows)| {
        if rows.len() > 1 || rows[0].root != *norm_root {
            return true;
        }
        if let Some(parent) = rows[0]
            .parent_repo_path
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            let norm_parent = normalize_workspace_path(Path::new(parent))
                .to_string_lossy()
                .into_owned();
            return norm_parent != parent;
        }
        false
    });

    if !needs_work {
        return Ok(());
    }

    let tx = conn.transaction()?;
    for (norm_root, rows) in groups {
        let single_needs_norm = rows.len() == 1
            && (rows[0].root != norm_root
                || rows[0]
                    .parent_repo_path
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .is_some_and(|p| {
                        normalize_workspace_path(Path::new(p))
                            .to_string_lossy()
                            .as_ref()
                            != p
                    }));
        if rows.len() <= 1 && !single_needs_norm {
            continue;
        }

        let Some((survivor_idx, _)) = rows.iter().enumerate().max_by(|(_, a), (_, b)| {
            let vis_a = a.hidden == 0;
            let vis_b = b.hidden == 0;
            vis_a
                .cmp(&vis_b)
                .then_with(|| (a.pinned != 0).cmp(&(b.pinned != 0)))
                .then_with(|| {
                    let ts_a = parse_ts(&a.last_opened_at).ok();
                    let ts_b = parse_ts(&b.last_opened_at).ok();
                    ts_a.cmp(&ts_b)
                        .then_with(|| a.last_opened_at.cmp(&b.last_opened_at))
                })
                .then_with(|| (a.root == norm_root).cmp(&(b.root == norm_root)))
        }) else {
            continue;
        };

        let survivor_id = rows[survivor_idx].id.clone();
        let merged_pinned = rows.iter().any(|r| r.pinned != 0);
        let merged_hidden = rows.iter().all(|r| r.hidden != 0);
        let merged_is_worktree = rows.iter().any(|r| r.is_worktree != 0);

        let merged_last_opened = rows
            .iter()
            .max_by(|a, b| {
                let ts_a = parse_ts(&a.last_opened_at).ok();
                let ts_b = parse_ts(&b.last_opened_at).ok();
                ts_a.cmp(&ts_b)
                    .then_with(|| a.last_opened_at.cmp(&b.last_opened_at))
            })
            .map(|r| r.last_opened_at.clone())
            .unwrap_or_default();

        let merged_parent = rows
            .iter()
            .filter_map(|r| r.parent_repo_path.as_deref())
            .map(str::trim)
            .find(|s| !s.is_empty())
            .map(|p| {
                normalize_workspace_path(Path::new(p))
                    .to_string_lossy()
                    .into_owned()
            });

        let survivor_name = rows[survivor_idx].name.trim();
        let merged_name = if !survivor_name.is_empty() {
            survivor_name.to_owned()
        } else {
            rows.iter()
                .map(|r| r.name.trim())
                .find(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| default_workspace_name(Path::new(&norm_root)))
        };

        for (idx, row) in rows.iter().enumerate() {
            if idx == survivor_idx {
                continue;
            }
            tx.execute(
                "UPDATE sessions SET workspace_id = ?1 WHERE workspace_id = ?2",
                params![survivor_id, row.id],
            )?;
            tx.execute("DELETE FROM workspaces WHERE id = ?1", params![row.id])?;
        }

        tx.execute(
            "UPDATE workspaces
             SET root = ?1,
                 name = ?2,
                 last_opened_at = ?3,
                 is_worktree = ?4,
                 parent_repo_path = ?5,
                 pinned = ?6,
                 hidden = ?7
             WHERE id = ?8",
            params![
                norm_root,
                merged_name,
                merged_last_opened,
                i64::from(merged_is_worktree),
                merged_parent,
                i64::from(merged_pinned),
                i64::from(merged_hidden),
                survivor_id,
            ],
        )?;
    }

    tx.commit()?;
    Ok(())
}

fn query_schema_version(conn: &Connection) -> Result<usize, CoreError> {
    let ver: i64 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
    Ok(usize::try_from(ver.max(0)).unwrap_or(0))
}

fn row_to_workspace_record(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<WorkspaceRecord, CoreError>> {
    let id_raw: String = row.get(0)?;
    let root_raw: String = row.get(1)?;
    let created_raw: String = row.get(2)?;
    let name_raw: String = row.get(3)?;
    let last_opened_raw: String = row.get(4)?;
    let is_worktree_int: i64 = row.get(5)?;
    let parent_raw: Option<String> = row.get(6)?;
    let pinned_int: i64 = row.get(7)?;

    Ok((|| {
        let root = PathBuf::from(&root_raw);
        let created_at = parse_ts(&created_raw)?;
        let last_opened_at = if last_opened_raw.trim().is_empty() {
            created_at
        } else {
            parse_ts(&last_opened_raw)?
        };
        let name = if name_raw.trim().is_empty() {
            default_workspace_name(&root)
        } else {
            name_raw
        };
        Ok(WorkspaceRecord {
            id: id_raw.parse()?,
            name,
            root,
            created_at,
            last_opened_at,
            is_worktree: is_worktree_int != 0,
            parent_repo_path: parent_raw
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from),
            pinned: pinned_int != 0,
        })
    })())
}

const WORKSPACE_SELECT_COLS: &str =
    "id, root, created_at, name, last_opened_at, is_worktree, parent_repo_path, pinned";

fn upsert_workspace(conn: &Connection, root: &Path) -> Result<WorkspaceRecord, CoreError> {
    register_workspace(
        conn,
        WorkspaceUpsertInput {
            root: root.to_path_buf(),
            ..WorkspaceUpsertInput::default()
        },
    )
}

fn register_workspace(
    conn: &Connection,
    input: WorkspaceUpsertInput,
) -> Result<WorkspaceRecord, CoreError> {
    let norm_root = normalize_workspace_path(&input.root);
    let root_str = norm_root.to_string_lossy().into_owned();
    let existing = conn
        .query_row(
            &format!("SELECT {WORKSPACE_SELECT_COLS} FROM workspaces WHERE root = ?1"),
            params![root_str],
            row_to_workspace_record,
        )
        .optional()?
        .transpose()?;

    let now = Utc::now();
    let now_str = now.to_rfc3339();

    if let Some(cur) = existing {
        let next_name = input
            .name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| {
                if cur.name.trim().is_empty() {
                    default_workspace_name(&norm_root)
                } else {
                    cur.name.clone()
                }
            });
        let next_is_worktree = input.is_worktree.unwrap_or(cur.is_worktree);
        let next_parent = match input.parent_repo_path {
            Some(p) => p.map(|path| normalize_workspace_path(&path)),
            None => cur.parent_repo_path.clone(),
        };
        let next_pinned = input.pinned.unwrap_or(cur.pinned);
        let next_last_opened = if input.touch_last_opened {
            now_str
        } else {
            cur.last_opened_at.to_rfc3339()
        };
        let parent_str = next_parent
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());

        conn.execute(
            "UPDATE workspaces
             SET name = ?1,
                 last_opened_at = ?2,
                 is_worktree = ?3,
                 parent_repo_path = ?4,
                 pinned = ?5,
                 hidden = 0
             WHERE id = ?6",
            params![
                next_name,
                next_last_opened,
                i64::from(next_is_worktree),
                parent_str,
                i64::from(next_pinned),
                cur.id.as_str(),
            ],
        )?;

        return get_workspace(conn, &cur.id);
    }

    let id = WorkspaceId::new();
    let name = input
        .name
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| default_workspace_name(&norm_root));
    let is_worktree = input.is_worktree.unwrap_or(false);
    let parent_repo_path = input
        .parent_repo_path
        .flatten()
        .map(|p| normalize_workspace_path(&p));
    let parent_str = parent_repo_path
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned());
    let pinned = input.pinned.unwrap_or(false);

    conn.execute(
        "INSERT INTO workspaces (id, root, created_at, name, last_opened_at, is_worktree, parent_repo_path, pinned, hidden)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)",
        params![
            id.as_str(),
            root_str,
            now_str,
            name,
            now_str,
            i64::from(is_worktree),
            parent_str,
            i64::from(pinned),
        ],
    )?;

    Ok(WorkspaceRecord {
        id,
        name,
        root: norm_root,
        created_at: now,
        last_opened_at: now,
        is_worktree,
        parent_repo_path,
        pinned,
    })
}

fn list_workspaces(conn: &Connection) -> Result<Vec<WorkspaceRecord>, CoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {WORKSPACE_SELECT_COLS}
         FROM workspaces
         WHERE hidden = 0
         ORDER BY pinned DESC, last_opened_at DESC, created_at DESC"
    ))?;
    let rows = stmt.query_map([], row_to_workspace_record)?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item??);
    }
    Ok(out)
}

fn get_workspace(conn: &Connection, id: &WorkspaceId) -> Result<WorkspaceRecord, CoreError> {
    conn.query_row(
        &format!("SELECT {WORKSPACE_SELECT_COLS} FROM workspaces WHERE id = ?1"),
        params![id.as_str()],
        row_to_workspace_record,
    )
    .optional()?
    .ok_or_else(|| CoreError::NotFound(format!("workspace {id}")))?
}

fn get_workspace_by_root(
    conn: &Connection,
    root: &Path,
) -> Result<Option<WorkspaceRecord>, CoreError> {
    let norm = normalize_workspace_path(root);
    let root_str = norm.to_string_lossy().into_owned();
    conn.query_row(
        &format!("SELECT {WORKSPACE_SELECT_COLS} FROM workspaces WHERE root = ?1"),
        params![root_str],
        row_to_workspace_record,
    )
    .optional()?
    .transpose()
}

fn set_workspace_pinned(
    conn: &Connection,
    id: &WorkspaceId,
    pinned: bool,
) -> Result<WorkspaceRecord, CoreError> {
    let changed = conn.execute(
        "UPDATE workspaces SET pinned = ?1, hidden = 0 WHERE id = ?2",
        params![i64::from(pinned), id.as_str()],
    )?;
    if changed == 0 {
        return Err(CoreError::NotFound(format!("workspace {id}")));
    }
    get_workspace(conn, id)
}

fn remove_workspace(conn: &Connection, id: &WorkspaceId) -> Result<bool, CoreError> {
    let session_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sessions WHERE workspace_id = ?1",
        params![id.as_str()],
        |row| row.get(0),
    )?;
    if session_count > 0 {
        // Preserve session history via soft-hide since `sessions.workspace_id` cascades on delete.
        let changed = conn.execute(
            "UPDATE workspaces SET hidden = 1, pinned = 0 WHERE id = ?1 AND hidden = 0",
            params![id.as_str()],
        )?;
        return Ok(changed > 0);
    }
    let changed = conn.execute("DELETE FROM workspaces WHERE id = ?1", params![id.as_str()])?;
    Ok(changed > 0)
}

fn remove_workspace_by_root(conn: &Connection, root: &Path) -> Result<bool, CoreError> {
    let Some(rec) = get_workspace_by_root(conn, root)? else {
        return Ok(false);
    };
    remove_workspace(conn, &rec.id)
}

fn create_session(
    conn: &mut Connection,
    workspace: &Path,
    title: &str,
    mode: SessionMode,
    profile: Option<&str>,
) -> Result<SessionSummary, CoreError> {
    let ws = upsert_workspace(conn, workspace)?;
    let id = SessionId::new();
    let now = Utc::now();
    let now_str = now.to_rfc3339();
    let mode_str = mode_to_str(mode);
    let status = "active";

    conn.execute(
        "INSERT INTO sessions (id, workspace_id, title, mode, profile, status, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id.as_str(),
            ws.id.as_str(),
            title,
            mode_str,
            profile,
            status,
            now_str,
            now_str
        ],
    )?;

    Ok(SessionSummary {
        id,
        workspace_id: ws.id,
        workspace_root: ws.root,
        title: title.to_owned(),
        mode,
        profile: profile.map(str::to_owned),
        status: status.to_owned(),
        created_at: now,
        updated_at: now,
    })
}

fn get_session(conn: &Connection, id: &SessionId) -> Result<SessionSummary, CoreError> {
    conn.query_row(
        "SELECT s.id, s.workspace_id, w.root, s.title, s.mode, s.profile, s.status, s.created_at, s.updated_at
         FROM sessions s
         JOIN workspaces w ON w.id = s.workspace_id
         WHERE s.id = ?1",
        params![id.as_str()],
        row_to_session_summary,
    )
    .optional()?
    .ok_or_else(|| CoreError::NotFound(format!("session {id}")))?
}

fn list_sessions(
    conn: &Connection,
    workspace: Option<&Path>,
) -> Result<Vec<SessionSummary>, CoreError> {
    let mut out = Vec::new();
    if let Some(ws_root) = workspace {
        let norm_root = normalize_workspace_path(ws_root);
        let root_str = norm_root.to_string_lossy().into_owned();
        let mut stmt = conn.prepare(
            "SELECT s.id, s.workspace_id, w.root, s.title, s.mode, s.profile, s.status, s.created_at, s.updated_at
             FROM sessions s
             JOIN workspaces w ON w.id = s.workspace_id
             WHERE w.root = ?1
             ORDER BY s.updated_at DESC",
        )?;
        let rows = stmt.query_map(params![root_str], row_to_session_summary)?;
        for item in rows {
            out.push(item??);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT s.id, s.workspace_id, w.root, s.title, s.mode, s.profile, s.status, s.created_at, s.updated_at
             FROM sessions s
             JOIN workspaces w ON w.id = s.workspace_id
             ORDER BY s.updated_at DESC",
        )?;
        let rows = stmt.query_map([], row_to_session_summary)?;
        for item in rows {
            out.push(item??);
        }
    }
    Ok(out)
}

fn rename_session(
    conn: &Connection,
    id: &SessionId,
    title: &str,
) -> Result<SessionSummary, CoreError> {
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(
        "UPDATE sessions SET title = ?1, updated_at = ?2 WHERE id = ?3",
        params![title, now, id.as_str()],
    )?;
    if changed == 0 {
        return Err(CoreError::NotFound(format!("session {id}")));
    }
    get_session(conn, id)
}

fn update_session(
    conn: &Connection,
    id: &SessionId,
    mode: Option<SessionMode>,
    profile: Option<Option<String>>,
) -> Result<SessionSummary, CoreError> {
    let current = get_session(conn, id)?;
    let next_mode = mode.unwrap_or(current.mode);
    let next_profile = match profile {
        Some(p) => p,
        None => current.profile,
    };
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE sessions SET mode = ?1, profile = ?2, updated_at = ?3 WHERE id = ?4",
        params![mode_to_str(next_mode), next_profile, now, id.as_str()],
    )?;
    get_session(conn, id)
}

fn update_session_workspace(
    conn: &Connection,
    id: &SessionId,
    workspace: &Path,
) -> Result<SessionSummary, CoreError> {
    let ws = upsert_workspace(conn, workspace)?;
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(
        "UPDATE sessions SET workspace_id = ?1, updated_at = ?2 WHERE id = ?3",
        params![ws.id.as_str(), now, id.as_str()],
    )?;
    if changed == 0 {
        return Err(CoreError::NotFound(format!("session {id}")));
    }
    get_session(conn, id)
}

fn delete_session(conn: &Connection, id: &SessionId) -> Result<bool, CoreError> {
    let changed = conn.execute("DELETE FROM sessions WHERE id = ?1", params![id.as_str()])?;
    Ok(changed > 0)
}

fn prune_empty_sessions(conn: &Connection, workspace: Option<&Path>) -> Result<usize, CoreError> {
    let deleted = if let Some(ws_root) = workspace {
        let norm_root = normalize_workspace_path(ws_root);
        let root_str = norm_root.to_string_lossy().into_owned();
        conn.execute(
            "DELETE FROM sessions
             WHERE workspace_id IN (SELECT id FROM workspaces WHERE root = ?1)
               AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.session_id = sessions.id)
               AND NOT EXISTS (SELECT 1 FROM turns t WHERE t.session_id = sessions.id)",
            params![root_str],
        )?
    } else {
        conn.execute(
            "DELETE FROM sessions
             WHERE NOT EXISTS (SELECT 1 FROM messages m WHERE m.session_id = sessions.id)
               AND NOT EXISTS (SELECT 1 FROM turns t WHERE t.session_id = sessions.id)",
            [],
        )?
    };
    Ok(deleted)
}

fn record_blob(
    conn: &Connection,
    hash: &str,
    bytes: u64,
    mime: &str,
) -> Result<BlobRecord, CoreError> {
    let now = Utc::now();
    let bytes_i64 = i64::try_from(bytes).unwrap_or(i64::MAX);
    conn.execute(
        "INSERT INTO blobs (hash, bytes, mime, created_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(hash) DO UPDATE SET bytes = excluded.bytes, mime = excluded.mime",
        params![hash, bytes_i64, mime, now.to_rfc3339()],
    )?;
    Ok(BlobRecord {
        hash: hash.to_owned(),
        bytes,
        mime: mime.to_owned(),
        created_at: now,
    })
}

fn get_blob_meta(conn: &Connection, hash: &str) -> Result<Option<BlobRecord>, CoreError> {
    let row = conn
        .query_row(
            "SELECT hash, bytes, mime, created_at FROM blobs WHERE hash = ?1",
            params![hash],
            |r| {
                let hash: String = r.get(0)?;
                let bytes: i64 = r.get(1)?;
                let mime: String = r.get(2)?;
                let ts: String = r.get(3)?;
                Ok((hash, bytes, mime, ts))
            },
        )
        .optional()?;

    match row {
        Some((hash, bytes, mime, ts)) => Ok(Some(BlobRecord {
            hash,
            bytes: u64::try_from(bytes.max(0)).unwrap_or(0),
            mime,
            created_at: parse_ts(&ts)?,
        })),
        None => Ok(None),
    }
}

fn append_event(
    conn: &mut Connection,
    session_id: Option<&SessionId>,
    topic: EventTopic,
    data: &Value,
    max_rows: usize,
) -> Result<EventEnvelope, CoreError> {
    let ts = Utc::now();
    let ts_str = ts.to_rfc3339();
    let data_json = serde_json::to_string(data)?;
    let tx = conn.transaction()?;

    tx.execute(
        "INSERT INTO events (session_id, topic, data_json, ts) VALUES (?1, ?2, ?3, ?4)",
        params![
            session_id.map(SessionId::as_str),
            topic.as_str(),
            data_json,
            ts_str
        ],
    )?;
    let seq_i64 = tx.last_insert_rowid();
    let seq = u64::try_from(seq_i64.max(0)).unwrap_or(0);

    if max_rows > 0 {
        let cutoff = seq.saturating_sub(u64::try_from(max_rows).unwrap_or(u64::MAX));
        if cutoff > 0 {
            let cutoff_i64 = i64::try_from(cutoff).unwrap_or(i64::MAX);
            tx.execute("DELETE FROM events WHERE seq <= ?1", params![cutoff_i64])?;
        }
    }

    tx.commit()?;

    Ok(EventEnvelope {
        seq,
        ts,
        session_id: session_id.cloned(),
        topic,
        data: data.clone(),
    })
}

fn query_events_since(
    conn: &Connection,
    since_seq: u64,
    session_id: Option<&SessionId>,
    topics: &[EventTopic],
    limit: usize,
) -> Result<Vec<EventEnvelope>, CoreError> {
    let since_i64 = i64::try_from(since_seq).unwrap_or(i64::MAX);
    let limit_i64 = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);

    let mut stmt = conn.prepare(
        "SELECT seq, session_id, topic, data_json, ts
         FROM events
         WHERE seq > ?1 AND (?2 IS NULL OR session_id = ?2)
         ORDER BY seq ASC
         LIMIT ?3",
    )?;
    let session_str = session_id.map(SessionId::as_str);
    let rows = stmt.query_map(params![since_i64, session_str, limit_i64], |r| {
        let seq: i64 = r.get(0)?;
        let sid: Option<String> = r.get(1)?;
        let topic: String = r.get(2)?;
        let data_json: String = r.get(3)?;
        let ts: String = r.get(4)?;
        Ok((seq, sid, topic, data_json, ts))
    })?;

    let mut events = Vec::new();
    for item in rows {
        let (seq, sid, topic_str, data_json, ts_str) = item?;
        let topic: EventTopic = topic_str.parse()?;
        if !topics.is_empty() && !topics.contains(&topic) {
            continue;
        }
        let session_id = sid.map(|s| s.parse()).transpose()?;
        let data: Value = serde_json::from_str(&data_json)?;
        let ts = parse_ts(&ts_str)?;
        events.push(EventEnvelope {
            seq: u64::try_from(seq.max(0)).unwrap_or(0),
            ts,
            session_id,
            topic,
            data,
        });
    }
    Ok(events)
}

fn latest_event_seq(conn: &Connection) -> Result<u64, CoreError> {
    let max_seq: Option<i64> = conn.query_row("SELECT MAX(seq) FROM events", [], |r| r.get(0))?;
    Ok(u64::try_from(max_seq.unwrap_or(0).max(0)).unwrap_or(0))
}

fn row_to_session_summary(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<SessionSummary, CoreError>> {
    let id_raw: String = row.get(0)?;
    let ws_id_raw: String = row.get(1)?;
    let ws_root: String = row.get(2)?;
    let title: String = row.get(3)?;
    let mode_raw: String = row.get(4)?;
    let profile: Option<String> = row.get(5)?;
    let status: String = row.get(6)?;
    let created_raw: String = row.get(7)?;
    let updated_raw: String = row.get(8)?;

    Ok((|| {
        Ok(SessionSummary {
            id: id_raw.parse()?,
            workspace_id: ws_id_raw.parse()?,
            workspace_root: PathBuf::from(ws_root),
            title,
            mode: str_to_mode(&mode_raw)?,
            profile,
            status,
            created_at: parse_ts(&created_raw)?,
            updated_at: parse_ts(&updated_raw)?,
        })
    })())
}

fn parse_ts(raw: &str) -> Result<DateTime<Utc>, CoreError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|err| CoreError::Config(format!("invalid RFC3339 timestamp '{raw}': {err}")))
}

fn mode_to_str(mode: SessionMode) -> &'static str {
    match mode {
        SessionMode::Auto => "auto",
        SessionMode::Plan => "plan",
        SessionMode::Direct => "direct",
        SessionMode::Orchestrate => "orchestrate",
    }
}

fn str_to_mode(raw: &str) -> Result<SessionMode, CoreError> {
    match raw {
        "auto" => Ok(SessionMode::Auto),
        "plan" => Ok(SessionMode::Plan),
        "direct" => Ok(SessionMode::Direct),
        "orchestrate" => Ok(SessionMode::Orchestrate),
        other => Err(CoreError::Config(format!("unknown session mode '{other}'"))),
    }
}

fn create_turn(
    conn: &mut Connection,
    session_id: &SessionId,
    checkpoint_id: Option<&CheckpointId>,
) -> Result<TurnRecord, CoreError> {
    let tx = conn.transaction()?;
    let next_idx: i64 = tx.query_row(
        "SELECT COALESCE(MAX(idx), 0) + 1 FROM turns WHERE session_id = ?1",
        params![session_id.as_str()],
        |r| r.get(0),
    )?;
    let id = TurnId::new();
    let now = Utc::now();
    let status = "running";
    tx.execute(
        "INSERT INTO turns (id, session_id, idx, checkpoint_id, status, usage_json, started_at, ended_at)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, NULL)",
        params![
            id.as_str(),
            session_id.as_str(),
            next_idx,
            checkpoint_id.map(CheckpointId::as_str),
            status,
            now.to_rfc3339()
        ],
    )?;
    tx.commit()?;

    Ok(TurnRecord {
        id,
        session_id: session_id.clone(),
        idx: u32::try_from(next_idx.max(0)).unwrap_or(1),
        checkpoint_id: checkpoint_id.cloned(),
        status: status.to_owned(),
        usage_json: None,
        started_at: now,
        ended_at: None,
    })
}

fn complete_turn(
    conn: &mut Connection,
    turn_id: &TurnId,
    status: &str,
    usage_json: Option<&Value>,
) -> Result<TurnRecord, CoreError> {
    let now = Utc::now().to_rfc3339();
    let usage_str = usage_json.map(serde_json::to_string).transpose()?;
    let tx = conn.transaction()?;
    let changed = tx.execute(
        "UPDATE turns SET status = ?1, usage_json = ?2, ended_at = ?3 WHERE id = ?4",
        params![status, usage_str, now, turn_id.as_str()],
    )?;
    if changed == 0 {
        return Err(CoreError::NotFound(format!("turn {turn_id}")));
    }
    tx.execute(
        "UPDATE sessions SET updated_at = ?1 WHERE id = (SELECT session_id FROM turns WHERE id = ?2)",
        params![now, turn_id.as_str()],
    )?;
    tx.commit()?;
    get_turn(conn, turn_id)
}

fn get_turn(conn: &Connection, turn_id: &TurnId) -> Result<TurnRecord, CoreError> {
    conn.query_row(
        "SELECT id, session_id, idx, checkpoint_id, status, usage_json, started_at, ended_at
         FROM turns WHERE id = ?1",
        params![turn_id.as_str()],
        row_to_turn_record,
    )
    .optional()?
    .ok_or_else(|| CoreError::NotFound(format!("turn {turn_id}")))?
}

fn list_turns(conn: &Connection, session_id: &SessionId) -> Result<Vec<TurnRecord>, CoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, session_id, idx, checkpoint_id, status, usage_json, started_at, ended_at
         FROM turns WHERE session_id = ?1 ORDER BY idx ASC",
    )?;
    let rows = stmt.query_map(params![session_id.as_str()], row_to_turn_record)?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item??);
    }
    Ok(out)
}

#[derive(Default)]
struct UsageAccumulator {
    input_tokens: u64,
    output_tokens: u64,
    cached_tokens: u64,
    total_tokens: u64,
    turn_count: u64,
}

impl UsageAccumulator {
    fn add(&mut self, input: u64, output: u64, cached: u64, total: u64) {
        self.input_tokens = self.input_tokens.saturating_add(input);
        self.output_tokens = self.output_tokens.saturating_add(output);
        self.cached_tokens = self.cached_tokens.saturating_add(cached);
        self.total_tokens = self.total_tokens.saturating_add(total);
        self.turn_count = self.turn_count.saturating_add(1);
    }

    fn into_totals(self) -> UsageTotalsDto {
        UsageTotalsDto {
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cached_tokens: self.cached_tokens,
            total_tokens: self.total_tokens,
            cache_hit_pct: compute_cache_hit_pct(self.input_tokens, self.cached_tokens),
            turn_count: self.turn_count,
        }
    }
}

fn compute_cache_hit_pct(input_tokens: u64, cached_tokens: u64) -> f64 {
    if input_tokens == 0 {
        0.0
    } else {
        ((cached_tokens as f64 / input_tokens as f64) * 100.0).clamp(0.0, 100.0)
    }
}

struct ParsedTurnUsage {
    input_tokens: u64,
    output_tokens: u64,
    cached_tokens: u64,
    total_tokens: u64,
    model: Option<String>,
    provider_id: Option<String>,
}

fn parse_turn_usage(usage_json: Option<&Value>) -> ParsedTurnUsage {
    let Some(val) = usage_json else {
        return ParsedTurnUsage {
            input_tokens: 0,
            output_tokens: 0,
            cached_tokens: 0,
            total_tokens: 0,
            model: None,
            provider_id: None,
        };
    };

    let read_u64 = |keys: &[&str]| -> u64 {
        for key in keys {
            if let Some(n) = val.get(*key).and_then(Value::as_u64) {
                return n;
            }
        }
        0
    };
    let read_str = |key: &str| -> Option<String> {
        val.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };

    let input_tokens = read_u64(&["input_tokens", "prompt_tokens"]);
    let output_tokens = read_u64(&["output_tokens", "completion_tokens"]);
    let cached_tokens = read_u64(&["cached_tokens", "cached_prompt_tokens"]);
    let raw_total = read_u64(&["total_tokens"]);
    let computed_total = input_tokens.saturating_add(output_tokens);
    let total_tokens = if raw_total > 0 {
        raw_total
    } else {
        computed_total
    };

    ParsedTurnUsage {
        input_tokens,
        output_tokens,
        cached_tokens,
        total_tokens,
        model: read_str("model"),
        provider_id: read_str("provider_id"),
    }
}

fn query_usage_summary(
    conn: &Connection,
    session_id: Option<&SessionId>,
    days: u32,
) -> Result<UsageSummaryResult, CoreError> {
    let now = Utc::now();
    let today_start = now.date_naive().and_hms_opt(0, 0, 0).map_or(now, |dt| {
        DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc)
    });
    let window_days = days.max(1);
    let window_start = now - Duration::days(i64::from(window_days));

    let mut stmt = conn.prepare(
        "SELECT id, session_id, idx, status, usage_json, started_at, ended_at
         FROM turns
         WHERE status = 'completed' OR usage_json IS NOT NULL
         ORDER BY started_at ASC, idx ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        let id_raw: String = r.get(0)?;
        let sid_raw: String = r.get(1)?;
        let idx: i64 = r.get(2)?;
        let status: String = r.get(3)?;
        let usage_raw: Option<String> = r.get(4)?;
        let started_raw: String = r.get(5)?;
        let ended_raw: Option<String> = r.get(6)?;
        Ok((
            id_raw,
            sid_raw,
            idx,
            status,
            usage_raw,
            started_raw,
            ended_raw,
        ))
    })?;

    let mut today_acc = UsageAccumulator::default();
    let mut window_acc = UsageAccumulator::default();
    let mut all_acc = UsageAccumulator::default();
    let mut session_acc = UsageAccumulator::default();
    let mut session_turns: Vec<TurnUsageItemDto> = Vec::new();
    let mut model_map: BTreeMap<(String, String), UsageAccumulator> = BTreeMap::new();

    for item in rows {
        let (id_raw, sid_raw, idx_i64, status, usage_raw, started_raw, ended_raw) = item?;
        let turn_id: TurnId = id_raw.parse()?;
        let row_session_id: SessionId = sid_raw.parse()?;
        let idx = u32::try_from(idx_i64.max(0)).unwrap_or(0);
        let usage_val: Option<Value> =
            usage_raw.as_deref().map(serde_json::from_str).transpose()?;
        let started_at = parse_ts(&started_raw)?;
        let ended_at = ended_raw.as_deref().map(parse_ts).transpose()?;
        let effective_ts = ended_at.unwrap_or(started_at);

        let parsed = parse_turn_usage(usage_val.as_ref());

        all_acc.add(
            parsed.input_tokens,
            parsed.output_tokens,
            parsed.cached_tokens,
            parsed.total_tokens,
        );
        if effective_ts >= window_start {
            window_acc.add(
                parsed.input_tokens,
                parsed.output_tokens,
                parsed.cached_tokens,
                parsed.total_tokens,
            );
        }
        if effective_ts >= today_start {
            today_acc.add(
                parsed.input_tokens,
                parsed.output_tokens,
                parsed.cached_tokens,
                parsed.total_tokens,
            );
        }

        let model_key = (
            parsed
                .provider_id
                .clone()
                .unwrap_or_else(|| "unknown".to_owned()),
            parsed.model.clone().unwrap_or_else(|| "unknown".to_owned()),
        );
        model_map.entry(model_key).or_default().add(
            parsed.input_tokens,
            parsed.output_tokens,
            parsed.cached_tokens,
            parsed.total_tokens,
        );

        if session_id.is_some_and(|target| target == &row_session_id) {
            session_acc.add(
                parsed.input_tokens,
                parsed.output_tokens,
                parsed.cached_tokens,
                parsed.total_tokens,
            );
            session_turns.push(TurnUsageItemDto {
                turn_id,
                idx,
                status,
                input_tokens: parsed.input_tokens,
                output_tokens: parsed.output_tokens,
                cached_tokens: parsed.cached_tokens,
                total_tokens: parsed.total_tokens,
                model: parsed.model,
                provider_id: parsed.provider_id,
                started_at,
                ended_at,
            });
        }
    }

    session_turns.sort_by_key(|t| t.idx);

    let mut by_model: Vec<ModelUsageBreakdownDto> = model_map
        .into_iter()
        .map(|((provider_id, model), acc)| ModelUsageBreakdownDto {
            model,
            provider_id,
            input_tokens: acc.input_tokens,
            output_tokens: acc.output_tokens,
            cached_tokens: acc.cached_tokens,
            total_tokens: acc.total_tokens,
            cache_hit_pct: compute_cache_hit_pct(acc.input_tokens, acc.cached_tokens),
            turns: acc.turn_count,
        })
        .collect();
    by_model.sort_by(|a, b| {
        b.total_tokens
            .cmp(&a.total_tokens)
            .then_with(|| b.turns.cmp(&a.turns))
            .then_with(|| a.model.cmp(&b.model))
    });

    let session = session_id.map(|sid| SessionUsageSummaryDto {
        session_id: sid.clone(),
        totals: session_acc.into_totals(),
        turns: session_turns,
    });

    Ok(UsageSummaryResult {
        session,
        today: today_acc.into_totals(),
        last_7_days: window_acc.into_totals(),
        all_time: all_acc.into_totals(),
        days: window_days,
        by_model,
    })
}

fn row_to_turn_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<TurnRecord, CoreError>> {
    let id_raw: String = row.get(0)?;
    let sid_raw: String = row.get(1)?;
    let idx: i64 = row.get(2)?;
    let cp_raw: Option<String> = row.get(3)?;
    let status: String = row.get(4)?;
    let usage_raw: Option<String> = row.get(5)?;
    let started_raw: String = row.get(6)?;
    let ended_raw: Option<String> = row.get(7)?;

    Ok((|| {
        Ok(TurnRecord {
            id: id_raw.parse()?,
            session_id: sid_raw.parse()?,
            idx: u32::try_from(idx.max(0)).unwrap_or(0),
            checkpoint_id: cp_raw.map(|s| s.parse()).transpose()?,
            status,
            usage_json: usage_raw.map(|s| serde_json::from_str(&s)).transpose()?,
            started_at: parse_ts(&started_raw)?,
            ended_at: ended_raw.map(|s| parse_ts(&s)).transpose()?,
        })
    })())
}

fn append_message(
    conn: &mut Connection,
    session_id: &SessionId,
    turn_id: Option<&TurnId>,
    role: &str,
    content_json: &Value,
    tokens: u32,
    tier: &str,
) -> Result<MessageRecord, CoreError> {
    let content_str = serde_json::to_string(content_json)?;
    let tx = conn.transaction()?;
    let next_seq: i64 = tx.query_row(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM messages WHERE session_id = ?1",
        params![session_id.as_str()],
        |r| r.get(0),
    )?;
    let id = MessageId::new();
    tx.execute(
        "INSERT INTO messages (id, session_id, turn_id, seq, role, content_json, tokens, tier)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id.as_str(),
            session_id.as_str(),
            turn_id.map(TurnId::as_str),
            next_seq,
            role,
            content_str,
            i64::from(tokens),
            tier
        ],
    )?;
    tx.commit()?;

    Ok(MessageRecord {
        id,
        session_id: session_id.clone(),
        turn_id: turn_id.cloned(),
        seq: u64::try_from(next_seq.max(0)).unwrap_or(1),
        role: role.to_owned(),
        content_json: content_json.clone(),
        tokens,
        tier: tier.to_owned(),
    })
}

fn list_messages(
    conn: &Connection,
    session_id: &SessionId,
    after_seq: u64,
    limit: usize,
) -> Result<Vec<MessageRecord>, CoreError> {
    let after_i64 = i64::try_from(after_seq).unwrap_or(i64::MAX);
    let limit_i64 = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);
    let mut stmt = conn.prepare(
        "SELECT id, session_id, turn_id, seq, role, content_json, tokens, tier
         FROM messages
         WHERE session_id = ?1 AND seq > ?2
         ORDER BY seq ASC
         LIMIT ?3",
    )?;
    let rows = stmt.query_map(
        params![session_id.as_str(), after_i64, limit_i64],
        row_to_message_record,
    )?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item??);
    }
    Ok(out)
}

fn list_messages_in_range(
    conn: &Connection,
    session_id: &SessionId,
    from_seq: u64,
    to_seq: u64,
) -> Result<Vec<MessageRecord>, CoreError> {
    let from_i64 = i64::try_from(from_seq).unwrap_or(i64::MAX);
    let to_i64 = i64::try_from(to_seq).unwrap_or(i64::MAX);
    let mut stmt = conn.prepare(
        "SELECT id, session_id, turn_id, seq, role, content_json, tokens, tier
         FROM messages
         WHERE session_id = ?1 AND seq >= ?2 AND seq <= ?3
         ORDER BY seq ASC",
    )?;
    let rows = stmt.query_map(
        params![session_id.as_str(), from_i64, to_i64],
        row_to_message_record,
    )?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item??);
    }
    Ok(out)
}

fn latest_message_seq(conn: &Connection, session_id: &SessionId) -> Result<u64, CoreError> {
    let max_seq: Option<i64> = conn.query_row(
        "SELECT MAX(seq) FROM messages WHERE session_id = ?1",
        params![session_id.as_str()],
        |r| r.get(0),
    )?;
    Ok(u64::try_from(max_seq.unwrap_or(0).max(0)).unwrap_or(0))
}

fn truncate_messages_after(
    conn: &Connection,
    session_id: &SessionId,
    max_seq: u64,
) -> Result<usize, CoreError> {
    let max_i64 = i64::try_from(max_seq).unwrap_or(i64::MAX);
    let deleted = conn.execute(
        "DELETE FROM messages WHERE session_id = ?1 AND seq > ?2",
        params![session_id.as_str(), max_i64],
    )?;
    Ok(deleted)
}

fn row_to_message_record(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<MessageRecord, CoreError>> {
    let id_raw: String = row.get(0)?;
    let sid_raw: String = row.get(1)?;
    let tid_raw: Option<String> = row.get(2)?;
    let seq: i64 = row.get(3)?;
    let role: String = row.get(4)?;
    let content_raw: String = row.get(5)?;
    let tokens: i64 = row.get(6)?;
    let tier: String = row.get(7)?;

    Ok((|| {
        Ok(MessageRecord {
            id: id_raw.parse()?,
            session_id: sid_raw.parse()?,
            turn_id: tid_raw.map(|s| s.parse()).transpose()?,
            seq: u64::try_from(seq.max(0)).unwrap_or(0),
            role,
            content_json: serde_json::from_str(&content_raw)?,
            tokens: u32::try_from(tokens.max(0)).unwrap_or(0),
            tier,
        })
    })())
}

fn record_tool_call(
    conn: &Connection,
    record: ToolCallRecord,
) -> Result<ToolCallRecord, CoreError> {
    let args_str = serde_json::to_string(&record.args_json)?;
    let duration_i64 = i64::try_from(record.duration_ms).unwrap_or(i64::MAX);
    conn.execute(
        "INSERT INTO tool_calls (id, turn_id, name, args_json, decision, ok, output_blob, duration_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            record.id.as_str(),
            record.turn_id.as_str(),
            record.name,
            args_str,
            record.decision,
            i32::from(record.ok),
            record.output_blob,
            duration_i64
        ],
    )?;
    Ok(record)
}

fn list_tool_calls(conn: &Connection, turn_id: &TurnId) -> Result<Vec<ToolCallRecord>, CoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, turn_id, name, args_json, decision, ok, output_blob, duration_ms
         FROM tool_calls WHERE turn_id = ?1 ORDER BY rowid ASC",
    )?;
    let rows = stmt.query_map(params![turn_id.as_str()], |r| {
        let id_raw: String = r.get(0)?;
        let tid_raw: String = r.get(1)?;
        let name: String = r.get(2)?;
        let args_raw: String = r.get(3)?;
        let decision: String = r.get(4)?;
        let ok_int: i32 = r.get(5)?;
        let output_blob: Option<String> = r.get(6)?;
        let duration: i64 = r.get(7)?;
        Ok((
            id_raw,
            tid_raw,
            name,
            args_raw,
            decision,
            ok_int,
            output_blob,
            duration,
        ))
    })?;
    let mut out = Vec::new();
    for item in rows {
        let (id_raw, tid_raw, name, args_raw, decision, ok_int, output_blob, duration) = item?;
        out.push(ToolCallRecord {
            id: id_raw.parse()?,
            turn_id: tid_raw.parse()?,
            name,
            args_json: serde_json::from_str(&args_raw)?,
            decision,
            ok: ok_int != 0,
            output_blob,
            duration_ms: u64::try_from(duration.max(0)).unwrap_or(0),
        });
    }
    Ok(out)
}

fn record_compaction(
    conn: &Connection,
    session_id: &SessionId,
    upto_seq: u64,
    summary_json: &Value,
    tokens_before: u32,
    tokens_after: u32,
) -> Result<CompactionRecord, CoreError> {
    let id = format!("cmp_{}", CheckpointId::new().as_str());
    let now = Utc::now();
    let summary_str = serde_json::to_string(summary_json)?;
    conn.execute(
        "INSERT INTO compactions (id, session_id, upto_seq, summary_json, tokens_before, tokens_after, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id,
            session_id.as_str(),
            i64::try_from(upto_seq).unwrap_or(i64::MAX),
            summary_str,
            i64::from(tokens_before),
            i64::from(tokens_after),
            now.to_rfc3339()
        ],
    )?;
    Ok(CompactionRecord {
        id,
        session_id: session_id.clone(),
        upto_seq,
        summary_json: summary_json.clone(),
        tokens_before,
        tokens_after,
        created_at: now,
    })
}

fn latest_compaction(
    conn: &Connection,
    session_id: &SessionId,
) -> Result<Option<CompactionRecord>, CoreError> {
    let row = conn
        .query_row(
            "SELECT id, session_id, upto_seq, summary_json, tokens_before, tokens_after, created_at
             FROM compactions WHERE session_id = ?1 ORDER BY rowid DESC LIMIT 1",
            params![session_id.as_str()],
            |r| {
                let id: String = r.get(0)?;
                let sid_raw: String = r.get(1)?;
                let upto_seq: i64 = r.get(2)?;
                let summary_raw: String = r.get(3)?;
                let tokens_before: i64 = r.get(4)?;
                let tokens_after: i64 = r.get(5)?;
                let ts_raw: String = r.get(6)?;
                Ok((
                    id,
                    sid_raw,
                    upto_seq,
                    summary_raw,
                    tokens_before,
                    tokens_after,
                    ts_raw,
                ))
            },
        )
        .optional()?;

    match row {
        Some((id, sid_raw, upto_seq, summary_raw, tokens_before, tokens_after, ts_raw)) => {
            Ok(Some(CompactionRecord {
                id,
                session_id: sid_raw.parse()?,
                upto_seq: u64::try_from(upto_seq.max(0)).unwrap_or(0),
                summary_json: serde_json::from_str(&summary_raw)?,
                tokens_before: u32::try_from(tokens_before.max(0)).unwrap_or(0),
                tokens_after: u32::try_from(tokens_after.max(0)).unwrap_or(0),
                created_at: parse_ts(&ts_raw)?,
            }))
        }
        None => Ok(None),
    }
}

fn create_checkpoint(
    conn: &Connection,
    session_id: &SessionId,
    turn_id: Option<&TurnId>,
    git_oid: Option<&str>,
    msg_seq: u64,
    kind: &str,
) -> Result<CheckpointRecord, CoreError> {
    let id = CheckpointId::new();
    let now = Utc::now();
    conn.execute(
        "INSERT INTO checkpoints (id, session_id, turn_id, git_oid, msg_seq, kind, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id.as_str(),
            session_id.as_str(),
            turn_id.map(TurnId::as_str),
            git_oid,
            i64::try_from(msg_seq).unwrap_or(i64::MAX),
            kind,
            now.to_rfc3339()
        ],
    )?;
    Ok(CheckpointRecord {
        id,
        session_id: session_id.clone(),
        turn_id: turn_id.cloned(),
        git_oid: git_oid.map(str::to_owned),
        msg_seq,
        kind: kind.to_owned(),
        created_at: now,
    })
}

fn get_checkpoint(conn: &Connection, id: &CheckpointId) -> Result<CheckpointRecord, CoreError> {
    conn.query_row(
        "SELECT id, session_id, turn_id, git_oid, msg_seq, kind, created_at
         FROM checkpoints WHERE id = ?1",
        params![id.as_str()],
        row_to_checkpoint_record,
    )
    .optional()?
    .ok_or_else(|| CoreError::NotFound(format!("checkpoint {id}")))?
}

fn list_checkpoints(
    conn: &Connection,
    session_id: &SessionId,
) -> Result<Vec<CheckpointRecord>, CoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, session_id, turn_id, git_oid, msg_seq, kind, created_at
         FROM checkpoints WHERE session_id = ?1 ORDER BY rowid ASC",
    )?;
    let rows = stmt.query_map(params![session_id.as_str()], row_to_checkpoint_record)?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item??);
    }
    Ok(out)
}

fn row_to_checkpoint_record(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<CheckpointRecord, CoreError>> {
    let id_raw: String = row.get(0)?;
    let sid_raw: String = row.get(1)?;
    let tid_raw: Option<String> = row.get(2)?;
    let git_oid: Option<String> = row.get(3)?;
    let msg_seq: i64 = row.get(4)?;
    let kind: String = row.get(5)?;
    let ts_raw: String = row.get(6)?;

    Ok((|| {
        Ok(CheckpointRecord {
            id: id_raw.parse()?,
            session_id: sid_raw.parse()?,
            turn_id: tid_raw.map(|s| s.parse()).transpose()?,
            git_oid,
            msg_seq: u64::try_from(msg_seq.max(0)).unwrap_or(0),
            kind,
            created_at: parse_ts(&ts_raw)?,
        })
    })())
}

fn record_approval(conn: &Connection, record: ApprovalRecord) -> Result<ApprovalRecord, CoreError> {
    conn.execute(
        "INSERT INTO approvals (id, session_id, tool, pattern, decision, scope, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            record.id.as_str(),
            record.session_id.as_ref().map(SessionId::as_str),
            record.tool,
            record.pattern,
            record.decision,
            record.scope,
            record.created_at.to_rfc3339()
        ],
    )?;
    Ok(record)
}

fn list_approvals(
    conn: &Connection,
    session_id: Option<&SessionId>,
) -> Result<Vec<ApprovalRecord>, CoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, session_id, tool, pattern, decision, scope, created_at
         FROM approvals
         WHERE (?1 IS NULL OR session_id = ?1)
         ORDER BY rowid ASC",
    )?;
    let rows = stmt.query_map(params![session_id.map(SessionId::as_str)], |r| {
        let id_raw: String = r.get(0)?;
        let sid_raw: Option<String> = r.get(1)?;
        let tool: String = r.get(2)?;
        let pattern: String = r.get(3)?;
        let decision: String = r.get(4)?;
        let scope: String = r.get(5)?;
        let ts_raw: String = r.get(6)?;
        Ok((id_raw, sid_raw, tool, pattern, decision, scope, ts_raw))
    })?;

    let mut out = Vec::new();
    for item in rows {
        let (id_raw, sid_raw, tool, pattern, decision, scope, ts_raw) = item?;
        out.push(ApprovalRecord {
            id: id_raw.parse()?,
            session_id: sid_raw.map(|s| s.parse()).transpose()?,
            tool,
            pattern,
            decision,
            scope,
            created_at: parse_ts(&ts_raw)?,
        });
    }
    Ok(out)
}

fn upsert_installed_model(
    conn: &Connection,
    record: InstalledModelRecord,
) -> Result<InstalledModelRecord, CoreError> {
    let meta_str = serde_json::to_string(&record.meta_json)?;
    conn.execute(
        "INSERT INTO installed_models (id, repo, file, path, sha256, bytes, format, quant, meta_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(id) DO UPDATE SET
            repo = excluded.repo,
            file = excluded.file,
            path = excluded.path,
            sha256 = excluded.sha256,
            bytes = excluded.bytes,
            format = excluded.format,
            quant = excluded.quant,
            meta_json = excluded.meta_json",
        params![
            record.id.as_str(),
            record.repo,
            record.file,
            record.path.to_string_lossy().into_owned(),
            record.sha256,
            i64::try_from(record.bytes).unwrap_or(i64::MAX),
            record.format,
            record.quant,
            meta_str
        ],
    )?;
    Ok(record)
}

fn list_installed_models(conn: &Connection) -> Result<Vec<InstalledModelRecord>, CoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, repo, file, path, sha256, bytes, format, quant, meta_json
         FROM installed_models ORDER BY repo ASC, file ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        let id_raw: String = r.get(0)?;
        let repo: String = r.get(1)?;
        let file: String = r.get(2)?;
        let path_raw: String = r.get(3)?;
        let sha256: String = r.get(4)?;
        let bytes: i64 = r.get(5)?;
        let format: String = r.get(6)?;
        let quant: Option<String> = r.get(7)?;
        let meta_raw: String = r.get(8)?;
        Ok((
            id_raw, repo, file, path_raw, sha256, bytes, format, quant, meta_raw,
        ))
    })?;
    let mut out = Vec::new();
    for item in rows {
        let (id_raw, repo, file, path_raw, sha256, bytes, format, quant, meta_raw) = item?;
        out.push(InstalledModelRecord {
            id: id_raw.parse()?,
            repo,
            file,
            path: PathBuf::from(path_raw),
            sha256,
            bytes: u64::try_from(bytes.max(0)).unwrap_or(0),
            format,
            quant,
            meta_json: serde_json::from_str(&meta_raw)?,
        });
    }
    Ok(out)
}

const ROUTING_SENTINEL_ID: &str = "__routing__";

fn upsert_endpoint(
    conn: &Connection,
    record: StoredEndpointRecord,
) -> Result<StoredEndpointRecord, CoreError> {
    let models_str = serde_json::to_string(&record.models_json)?;
    let routing_str = serde_json::to_string(&record.routing_json)?;
    let health_str = record
        .health_json
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    conn.execute(
        "INSERT INTO endpoints (id, kind, base_url, key_ref, models_json, routing_json, health_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(id) DO UPDATE SET
            kind = excluded.kind,
            base_url = excluded.base_url,
            key_ref = excluded.key_ref,
            models_json = excluded.models_json,
            routing_json = excluded.routing_json,
            health_json = excluded.health_json",
        params![
            record.id,
            record.kind,
            record.base_url,
            record.key_ref,
            models_str,
            routing_str,
            health_str
        ],
    )?;
    Ok(record)
}

fn list_endpoints(conn: &Connection) -> Result<Vec<StoredEndpointRecord>, CoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, kind, base_url, key_ref, models_json, routing_json, health_json
         FROM endpoints WHERE id != ?1 ORDER BY rowid ASC",
    )?;
    let rows = stmt.query_map(params![ROUTING_SENTINEL_ID], |r| {
        let id: String = r.get(0)?;
        let kind: String = r.get(1)?;
        let base_url: String = r.get(2)?;
        let key_ref: Option<String> = r.get(3)?;
        let models_raw: String = r.get(4)?;
        let routing_raw: String = r.get(5)?;
        let health_raw: Option<String> = r.get(6)?;
        Ok((
            id,
            kind,
            base_url,
            key_ref,
            models_raw,
            routing_raw,
            health_raw,
        ))
    })?;
    let mut out = Vec::new();
    for item in rows {
        let (id, kind, base_url, key_ref, models_raw, routing_raw, health_raw) = item?;
        out.push(StoredEndpointRecord {
            id,
            kind,
            base_url,
            key_ref,
            models_json: serde_json::from_str(&models_raw)?,
            routing_json: serde_json::from_str(&routing_raw)?,
            health_json: health_raw
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?,
        });
    }
    Ok(out)
}

fn delete_endpoint(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    let changed = conn.execute("DELETE FROM endpoints WHERE id = ?1", params![id])?;
    Ok(changed > 0)
}

fn save_routing_policy(conn: &Connection, policy_json: Value) -> Result<(), CoreError> {
    let routing_str = serde_json::to_string(&policy_json)?;
    conn.execute(
        "INSERT INTO endpoints (id, kind, base_url, key_ref, models_json, routing_json, health_json)
         VALUES (?1, 'system', '', NULL, '[]', ?2, NULL)
         ON CONFLICT(id) DO UPDATE SET routing_json = excluded.routing_json",
        params![ROUTING_SENTINEL_ID, routing_str],
    )?;
    Ok(())
}

fn load_routing_policy(conn: &Connection) -> Result<Option<Value>, CoreError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT routing_json FROM endpoints WHERE id = ?1",
            params![ROUTING_SENTINEL_ID],
            |r| r.get(0),
        )
        .optional()?;
    raw.as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(CoreError::from)
}
