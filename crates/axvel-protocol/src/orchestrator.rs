//! Orchestrator & Artifact Review DTOs and typed JSON-RPC 2.0 method contracts.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ids::SessionId;
use crate::jsonrpc::RpcMethod;

/// Versioned artifact category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKindDto {
    /// Structured implementation plan emitted by the Planner role.
    Plan,
    /// Summary of code changes / diffs produced by an execution run.
    DiffSummary,
    /// Automated code & diagnostics review emitted by the Reviewer role.
    ReviewReport,
    /// Post-execution walkthrough or summary artifact.
    Walkthrough,
    /// Specification or design document.
    Spec,
}

/// Review lifecycle status of an artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactStatusDto {
    /// Work-in-progress draft.
    Draft,
    /// Ready for user or reviewer inspection.
    PendingReview,
    /// Explicitly approved.
    Approved,
    /// Reviewer/user requested changes before proceeding.
    ChangesRequested,
}

/// Immutable version metadata entry for a versioned artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactVersionDto {
    /// 1-based monotonic version number.
    pub version: u32,
    /// Hex-encoded BLAKE3 digest of the stored content.
    pub body_hash: String,
    /// Content size in bytes.
    pub bytes: u64,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Anchored inline review comment attached to a specific artifact version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactCommentDto {
    /// Comment identifier (`cmt_<ULID>`).
    pub comment_id: String,
    /// Owning artifact identifier (`art_<ULID>`).
    pub artifact_id: String,
    /// Artifact version this comment is anchored to.
    pub version: u32,
    /// Optional 1-based starting line number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_start: Option<u32>,
    /// Optional 1-based ending line number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_end: Option<u32>,
    /// Optional Markdown heading or logical section anchor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// Author label (e.g. `"user"` or `"reviewer"`).
    pub author: String,
    /// Comment body text.
    pub body: String,
    /// Whether this comment has been resolved.
    pub resolved: bool,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Summary metadata for a stored artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactSummaryDto {
    /// Artifact identifier (`art_<ULID>`).
    pub artifact_id: String,
    /// Owning session identifier.
    pub session_id: String,
    /// Optional owning orchestration run identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// Optional owning task node identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    /// Artifact category.
    pub kind: ArtifactKindDto,
    /// Human-readable title.
    pub title: String,
    /// Latest 1-based version number.
    pub version: u32,
    /// Review status.
    pub status: ArtifactStatusDto,
    /// BLAKE3 digest of the latest version's content.
    pub body_hash: String,
    /// Count of unresolved comments across this artifact.
    pub unresolved_comments: usize,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Full artifact document including resolved content, version lineage, and inline comments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactDocumentDto {
    /// Artifact identifier (`art_<ULID>`).
    pub artifact_id: String,
    /// Owning session identifier.
    pub session_id: String,
    /// Optional owning orchestration run identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// Optional owning task node identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    /// Artifact category.
    pub kind: ArtifactKindDto,
    /// Human-readable title.
    pub title: String,
    /// Returned 1-based version number.
    pub version: u32,
    /// Latest available 1-based version number.
    pub latest_version: u32,
    /// Review status.
    pub status: ArtifactStatusDto,
    /// BLAKE3 digest of the returned version's content.
    pub body_hash: String,
    /// UTF-8 Markdown or text content for `version`.
    pub content: String,
    /// Full version history ordered ascending.
    pub versions: Vec<ArtifactVersionDto>,
    /// Inline comments anchored to `version`.
    pub comments: Vec<ArtifactCommentDto>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Specialized agent role within an orchestration DAG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OrchestratorRoleDto {
    /// Decomposes goals into a task DAG and produces a `plan` artifact.
    Planner,
    /// Executes implementation work with tools, LSP self-heal, and optional worktree isolation.
    Coder,
    /// Inspects produced diffs & diagnostics and emits a `review_report` artifact.
    Reviewer,
    /// Diagnoses and repairs failed `Coder` or verification steps.
    Debugger,
}

/// Lifecycle state of an individual DAG task node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskNodeStatusDto {
    /// Waiting on upstream dependencies.
    Pending,
    /// All dependencies completed; eligible for scheduling.
    Ready,
    /// Actively executing.
    Running,
    /// Awaiting user plan approval before downstream nodes execute.
    WaitingApproval,
    /// Finished successfully.
    Completed,
    /// Exhausted retries or failed fatally.
    Failed,
    /// Explicitly canceled.
    Canceled,
    /// Orphaned while running when the daemon restarted; retryable.
    Interrupted,
}

/// Lifecycle state of an orchestration run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OrchestrationRunStatusDto {
    /// Planner is actively decomposing the goal.
    Planning,
    /// Plan generated and awaiting explicit user approval.
    WaitingApproval,
    /// Task DAG is actively executing.
    Running,
    /// All scheduled DAG nodes completed.
    Completed,
    /// Run failed due to a node failure or conflict.
    Failed,
    /// Explicitly canceled by user or shutdown.
    Canceled,
    /// Interrupted by daemon restart; retryable.
    Interrupted,
}

/// Live concurrency utilization across local and cloud inference semaphore pools.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SlotUtilizationDto {
    /// Currently active local inference slots.
    pub local_in_use: usize,
    /// Configured maximum local inference slots.
    pub local_max: usize,
    /// Currently active cloud inference slots.
    pub cloud_in_use: usize,
    /// Configured maximum cloud inference slots.
    pub cloud_max: usize,
}

/// Persisted node in an orchestration Task DAG.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TaskNodeDto {
    /// Stable node identifier within the run.
    pub id: String,
    /// Short human-readable title.
    pub title: String,
    /// Detailed instructions for the assigned role.
    pub description: String,
    /// Assigned agent role.
    pub role: OrchestratorRoleDto,
    /// Upstream dependency node IDs.
    pub deps: Vec<String>,
    /// Current lifecycle status.
    pub status: TaskNodeStatusDto,
    /// Scratch git worktree branch when isolated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
    /// Identifiers of artifacts produced by this node.
    pub artifact_ids: Vec<String>,
    /// Number of debugger retries attempted so far.
    pub retry_count: u32,
    /// Maximum allowed retries.
    pub max_retries: u32,
    /// Optional concise completion summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_summary: Option<String>,
    /// Error summary if failed or interrupted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Persisted orchestration run record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestrationRunDto {
    /// Run identifier (`run_<ULID>`).
    pub id: String,
    /// Owning session identifier.
    pub session_id: String,
    /// Target workspace root path.
    pub workspace: PathBuf,
    /// User goal prompt.
    pub goal: String,
    /// Current run lifecycle status.
    pub status: OrchestrationRunStatusDto,
    /// Whether the plan skips manual approval gating.
    pub auto_approve_plan: bool,
    /// Configured local slot limit for this run.
    pub max_local_slots: usize,
    /// Configured cloud slot limit for this run.
    pub max_cloud_slots: usize,
    /// Identifier of the generated `plan` artifact, if created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_artifact_id: Option<String>,
    /// Error summary when `status == failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------
// orchestrator.*
// ---------------------------------------------------------------------------

/// `orchestrator.start` RPC method.
pub struct OrchestratorStart;

/// Parameters for `orchestrator.start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorStartParams {
    /// Owning session identifier.
    pub session_id: SessionId,
    /// Workspace root path.
    pub workspace: PathBuf,
    /// Goal to decompose and execute.
    pub goal: String,
    /// Skip manual plan approval when `true` (default `false`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_approve_plan: Option<bool>,
    /// Optional local inference concurrency override for this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_local_slots: Option<usize>,
    /// Optional cloud inference concurrency override for this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cloud_slots: Option<usize>,
}

/// Result returned by `orchestrator.start`, `orchestrator.approve_plan`,
/// `orchestrator.request_plan_changes`, and `orchestrator.retry_node`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorRunResult {
    /// Updated orchestration run.
    pub run: OrchestrationRunDto,
    /// Current Task DAG nodes for the run.
    pub nodes: Vec<TaskNodeDto>,
    /// Current global inference slot utilization.
    pub slots: SlotUtilizationDto,
}

impl RpcMethod for OrchestratorStart {
    const METHOD: &'static str = "orchestrator.start";
    type Params = OrchestratorStartParams;
    type Result = OrchestratorRunResult;
}

/// `orchestrator.list` RPC method.
pub struct OrchestratorList;

/// Parameters for `orchestrator.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorListParams {
    /// Optional session filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
}

/// Result of `orchestrator.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorListResult {
    /// Persisted orchestration runs ordered newest-first.
    pub runs: Vec<OrchestrationRunDto>,
    /// Current global inference slot utilization.
    pub slots: SlotUtilizationDto,
}

impl RpcMethod for OrchestratorList {
    const METHOD: &'static str = "orchestrator.list";
    type Params = OrchestratorListParams;
    type Result = OrchestratorListResult;
}

/// `orchestrator.get` RPC method.
pub struct OrchestratorGet;

/// Parameters for `orchestrator.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorGetParams {
    /// Run identifier.
    pub run_id: String,
}

/// Result of `orchestrator.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorGetResult {
    /// Orchestration run record.
    pub run: OrchestrationRunDto,
    /// Task DAG nodes.
    pub nodes: Vec<TaskNodeDto>,
    /// Artifacts produced by this run.
    pub artifacts: Vec<ArtifactSummaryDto>,
    /// Current global inference slot utilization.
    pub slots: SlotUtilizationDto,
}

impl RpcMethod for OrchestratorGet {
    const METHOD: &'static str = "orchestrator.get";
    type Params = OrchestratorGetParams;
    type Result = OrchestratorGetResult;
}

/// `orchestrator.approve_plan` RPC method.
pub struct OrchestratorApprovePlan;

/// Parameters for `orchestrator.approve_plan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorApprovePlanParams {
    /// Run identifier.
    pub run_id: String,
}

impl RpcMethod for OrchestratorApprovePlan {
    const METHOD: &'static str = "orchestrator.approve_plan";
    type Params = OrchestratorApprovePlanParams;
    type Result = OrchestratorRunResult;
}

/// `orchestrator.request_plan_changes` RPC method.
pub struct OrchestratorRequestPlanChanges;

/// Parameters for `orchestrator.request_plan_changes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorRequestPlanChangesParams {
    /// Run identifier.
    pub run_id: String,
    /// Revision instructions fed back into the Planner.
    pub feedback: String,
}

impl RpcMethod for OrchestratorRequestPlanChanges {
    const METHOD: &'static str = "orchestrator.request_plan_changes";
    type Params = OrchestratorRequestPlanChangesParams;
    type Result = OrchestratorRunResult;
}

/// `orchestrator.retry_node` RPC method.
pub struct OrchestratorRetryNode;

/// Parameters for `orchestrator.retry_node`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorRetryNodeParams {
    /// Run identifier.
    pub run_id: String,
    /// Task node identifier to retry.
    pub node_id: String,
}

impl RpcMethod for OrchestratorRetryNode {
    const METHOD: &'static str = "orchestrator.retry_node";
    type Params = OrchestratorRetryNodeParams;
    type Result = OrchestratorRunResult;
}

/// `orchestrator.cancel` RPC method.
pub struct OrchestratorCancel;

/// Parameters for `orchestrator.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorCancelParams {
    /// Run identifier.
    pub run_id: String,
}

/// Result of `orchestrator.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrchestratorCancelResult {
    /// Whether cancellation transitioned active work.
    pub ok: bool,
    /// Updated orchestration run.
    pub run: OrchestrationRunDto,
    /// Current global inference slot utilization.
    pub slots: SlotUtilizationDto,
}

impl RpcMethod for OrchestratorCancel {
    const METHOD: &'static str = "orchestrator.cancel";
    type Params = OrchestratorCancelParams;
    type Result = OrchestratorCancelResult;
}

// ---------------------------------------------------------------------------
// artifacts.*
// ---------------------------------------------------------------------------

/// `artifacts.list` RPC method.
pub struct ArtifactsList;

/// Parameters for `artifacts.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactsListParams {
    /// Optional session filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// Optional run filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

/// Result of `artifacts.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactsListResult {
    /// Matching artifact summaries ordered newest-first.
    pub artifacts: Vec<ArtifactSummaryDto>,
}

impl RpcMethod for ArtifactsList {
    const METHOD: &'static str = "artifacts.list";
    type Params = ArtifactsListParams;
    type Result = ArtifactsListResult;
}

/// `artifacts.get` RPC method.
pub struct ArtifactsGet;

/// Parameters for `artifacts.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactsGetParams {
    /// Artifact identifier.
    pub artifact_id: String,
    /// Optional 1-based version number (defaults to latest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
}

/// Result of `artifacts.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactsGetResult {
    /// Full artifact document with version history and comments.
    pub artifact: ArtifactDocumentDto,
}

impl RpcMethod for ArtifactsGet {
    const METHOD: &'static str = "artifacts.get";
    type Params = ArtifactsGetParams;
    type Result = ArtifactsGetResult;
}

/// `artifacts.comment` RPC method.
pub struct ArtifactsComment;

/// Parameters for `artifacts.comment`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactsCommentParams {
    /// Artifact identifier.
    pub artifact_id: String,
    /// Optional 1-based version number (defaults to latest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    /// Optional 1-based starting line number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_start: Option<u32>,
    /// Optional 1-based ending line number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_end: Option<u32>,
    /// Optional Markdown heading or section name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// Optional author label (defaults to `"user"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Comment body.
    pub body: String,
}

/// Result of `artifacts.comment`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactsCommentResult {
    /// Newly created comment.
    pub comment: ArtifactCommentDto,
}

impl RpcMethod for ArtifactsComment {
    const METHOD: &'static str = "artifacts.comment";
    type Params = ArtifactsCommentParams;
    type Result = ArtifactsCommentResult;
}

/// `artifacts.resolve_comment` RPC method.
pub struct ArtifactsResolveComment;

/// Parameters for `artifacts.resolve_comment`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactsResolveCommentParams {
    /// Comment identifier.
    pub comment_id: String,
    /// Optional target resolved state (defaults to `true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<bool>,
}

/// Result of `artifacts.resolve_comment`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactsResolveCommentResult {
    /// Updated comment.
    pub comment: ArtifactCommentDto,
}

impl RpcMethod for ArtifactsResolveComment {
    const METHOD: &'static str = "artifacts.resolve_comment";
    type Params = ArtifactsResolveCommentParams;
    type Result = ArtifactsResolveCommentResult;
}

/// `artifacts.set_status` RPC method.
pub struct ArtifactsSetStatus;

/// Parameters for `artifacts.set_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactsSetStatusParams {
    /// Artifact identifier.
    pub artifact_id: String,
    /// New lifecycle status.
    pub status: ArtifactStatusDto,
}

/// Result of `artifacts.set_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactsSetStatusResult {
    /// Updated artifact summary.
    pub artifact: ArtifactSummaryDto,
}

impl RpcMethod for ArtifactsSetStatus {
    const METHOD: &'static str = "artifacts.set_status";
    type Params = ArtifactsSetStatusParams;
    type Result = ArtifactsSetStatusResult;
}
