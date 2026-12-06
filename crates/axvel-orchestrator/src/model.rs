//! Domain types and protocol conversions for DAG orchestration runs, nodes, and slot telemetry.

use std::path::PathBuf;

use axvel_protocol::orchestrator::{
    ArtifactSummaryDto, OrchestrationRunDto, OrchestrationRunStatusDto, OrchestratorRoleDto,
    SlotUtilizationDto, TaskNodeDto, TaskNodeStatusDto,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::OrchestratorError;

/// Specialized agent role inside a Task DAG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    /// Decomposes a user goal into a structured Task DAG and emits a `plan` artifact.
    Planner,
    /// Executes implementation work with tools, LSP self-heal, and optional worktree isolation.
    Coder,
    /// Inspects produced diffs/diagnostics and emits a `review_report` artifact.
    Reviewer,
    /// Diagnoses and repairs failed implementation or verification steps.
    Debugger,
}

impl AgentRole {
    /// Canonical lowercase role string used in SQLite and `ProviderRouter` RoleMap lookups.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planner => "planner",
            Self::Coder => "coder",
            Self::Reviewer => "reviewer",
            Self::Debugger => "debugger",
        }
    }

    /// Parse role string.
    pub fn parse(raw: &str) -> Result<Self, OrchestratorError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "planner" => Ok(Self::Planner),
            "coder" | "executor" => Ok(Self::Coder),
            "reviewer" => Ok(Self::Reviewer),
            "debugger" => Ok(Self::Debugger),
            other => Err(OrchestratorError::InvalidGraph(format!(
                "unknown orchestrator role '{other}'"
            ))),
        }
    }
}

impl From<OrchestratorRoleDto> for AgentRole {
    fn from(value: OrchestratorRoleDto) -> Self {
        match value {
            OrchestratorRoleDto::Planner => Self::Planner,
            OrchestratorRoleDto::Coder => Self::Coder,
            OrchestratorRoleDto::Reviewer => Self::Reviewer,
            OrchestratorRoleDto::Debugger => Self::Debugger,
        }
    }
}

impl From<AgentRole> for OrchestratorRoleDto {
    fn from(value: AgentRole) -> Self {
        match value {
            AgentRole::Planner => Self::Planner,
            AgentRole::Coder => Self::Coder,
            AgentRole::Reviewer => Self::Reviewer,
            AgentRole::Debugger => Self::Debugger,
        }
    }
}

/// Lifecycle state of an individual DAG node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    /// Waiting on dependencies.
    Pending,
    /// Ready for scheduling.
    Ready,
    /// Currently executing.
    Running,
    /// Plan generated and awaiting user approval.
    WaitingApproval,
    /// Completed successfully.
    Completed,
    /// Failed permanently or exhausted retries.
    Failed,
    /// Explicitly canceled.
    Canceled,
    /// Orphaned while running when daemon restarted; retryable.
    Interrupted,
}

impl NodeStatus {
    /// Canonical lowercase snake_case string persisted in SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Ready => "ready",
            Self::Running => "running",
            Self::WaitingApproval => "waiting_approval",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Interrupted => "interrupted",
        }
    }

    /// Parse from SQLite string.
    pub fn parse(raw: &str) -> Result<Self, OrchestratorError> {
        match raw.trim() {
            "pending" => Ok(Self::Pending),
            "ready" => Ok(Self::Ready),
            "running" => Ok(Self::Running),
            "waiting_approval" => Ok(Self::WaitingApproval),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "canceled" | "cancelled" => Ok(Self::Canceled),
            "interrupted" => Ok(Self::Interrupted),
            other => Err(OrchestratorError::InvalidState(format!(
                "unknown node status '{other}'"
            ))),
        }
    }

    /// Whether the node is in a terminal state that will not run again unless explicitly retried.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Canceled | Self::Interrupted
        )
    }
}

impl From<TaskNodeStatusDto> for NodeStatus {
    fn from(value: TaskNodeStatusDto) -> Self {
        match value {
            TaskNodeStatusDto::Pending => Self::Pending,
            TaskNodeStatusDto::Ready => Self::Ready,
            TaskNodeStatusDto::Running => Self::Running,
            TaskNodeStatusDto::WaitingApproval => Self::WaitingApproval,
            TaskNodeStatusDto::Completed => Self::Completed,
            TaskNodeStatusDto::Failed => Self::Failed,
            TaskNodeStatusDto::Canceled => Self::Canceled,
            TaskNodeStatusDto::Interrupted => Self::Interrupted,
        }
    }
}

impl From<NodeStatus> for TaskNodeStatusDto {
    fn from(value: NodeStatus) -> Self {
        match value {
            NodeStatus::Pending => Self::Pending,
            NodeStatus::Ready => Self::Ready,
            NodeStatus::Running => Self::Running,
            NodeStatus::WaitingApproval => Self::WaitingApproval,
            NodeStatus::Completed => Self::Completed,
            NodeStatus::Failed => Self::Failed,
            NodeStatus::Canceled => Self::Canceled,
            NodeStatus::Interrupted => Self::Interrupted,
        }
    }
}

/// Lifecycle state of an orchestration run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Planner is analyzing the goal and building the Task DAG.
    Planning,
    /// Plan artifact created and waiting for explicit approval.
    WaitingApproval,
    /// DAG nodes are executing.
    Running,
    /// All nodes completed.
    Completed,
    /// Run failed due to an unrecovered node error or merge conflict.
    Failed,
    /// Explicitly canceled.
    Canceled,
    /// Interrupted by daemon restart while active.
    Interrupted,
}

impl RunStatus {
    /// Canonical lowercase snake_case string persisted in SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planning => "planning",
            Self::WaitingApproval => "waiting_approval",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => Self::Failed.raw(),
            Self::Canceled => "canceled",
            Self::Interrupted => "interrupted",
        }
    }

    const fn raw(self) -> &'static str {
        match self {
            Self::Planning => "planning",
            Self::WaitingApproval => "waiting_approval",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Interrupted => "interrupted",
        }
    }

    /// Parse from SQLite string.
    pub fn parse(raw: &str) -> Result<Self, OrchestratorError> {
        match raw.trim() {
            "planning" => Ok(Self::Planning),
            "waiting_approval" => Ok(Self::WaitingApproval),
            "running" => Ok(Self::Running),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "canceled" | "cancelled" => Ok(Self::Canceled),
            "interrupted" => Ok(Self::Interrupted),
            other => Err(OrchestratorError::InvalidState(format!(
                "unknown run status '{other}'"
            ))),
        }
    }
}

impl From<OrchestrationRunStatusDto> for RunStatus {
    fn from(value: OrchestrationRunStatusDto) -> Self {
        match value {
            OrchestrationRunStatusDto::Planning => Self::Planning,
            OrchestrationRunStatusDto::WaitingApproval => Self::WaitingApproval,
            OrchestrationRunStatusDto::Running => Self::Running,
            OrchestrationRunStatusDto::Completed => Self::Completed,
            OrchestrationRunStatusDto::Failed => Self::Failed,
            OrchestrationRunStatusDto::Canceled => Self::Canceled,
            OrchestrationRunStatusDto::Interrupted => Self::Interrupted,
        }
    }
}

impl From<RunStatus> for OrchestrationRunStatusDto {
    fn from(value: RunStatus) -> Self {
        match value {
            RunStatus::Planning => Self::Planning,
            RunStatus::WaitingApproval => Self::WaitingApproval,
            RunStatus::Running => Self::Running,
            RunStatus::Completed => Self::Completed,
            RunStatus::Failed => Self::Failed,
            RunStatus::Canceled => Self::Canceled,
            RunStatus::Interrupted => Self::Interrupted,
        }
    }
}

/// Live inference semaphore utilization across local and cloud pools.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotUtilization {
    /// Local slots currently acquired.
    pub local_in_use: usize,
    /// Maximum local slots configured.
    pub local_max: usize,
    /// Cloud slots currently acquired.
    pub cloud_in_use: usize,
    /// Maximum cloud slots configured.
    pub cloud_max: usize,
}

impl From<SlotUtilization> for SlotUtilizationDto {
    fn from(s: SlotUtilization) -> Self {
        Self {
            local_in_use: s.local_in_use,
            local_max: s.local_max,
            cloud_in_use: s.cloud_in_use,
            cloud_max: s.cloud_max,
        }
    }
}

/// Single node in an orchestration Task DAG.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskNode {
    /// Node identifier unique within the owning run.
    pub id: String,
    /// Concise node title.
    pub title: String,
    /// Detailed role instructions.
    pub description: String,
    /// Assigned specialized role.
    pub role: AgentRole,
    /// Upstream dependency node IDs.
    pub deps: Vec<String>,
    /// Current lifecycle status.
    pub status: NodeStatus,
    /// Scratch git worktree branch if isolated.
    pub worktree_branch: Option<String>,
    /// Artifacts produced by this node.
    pub artifact_ids: Vec<String>,
    /// Debugger retries attempted so far.
    pub retry_count: u32,
    /// Maximum allowed retries.
    pub max_retries: u32,
    /// Concise output summary when completed.
    pub output_summary: Option<String>,
    /// Failure or interruption detail.
    pub error: Option<String>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

impl TaskNode {
    /// Create a new pending node with timestamps initialized to `Utc::now()`.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
        role: AgentRole,
        deps: Vec<String>,
        max_retries: u32,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: id.into(),
            title: title.into(),
            description: description.into(),
            role,
            deps,
            status: NodeStatus::Pending,
            worktree_branch: None,
            artifact_ids: Vec::new(),
            retry_count: 0,
            max_retries,
            output_summary: None,
            error: None,
            created_at: now,
            updated_at: now,
        }
    }
}

impl From<TaskNode> for TaskNodeDto {
    fn from(n: TaskNode) -> Self {
        Self {
            id: n.id,
            title: n.title,
            description: n.description,
            role: n.role.into(),
            deps: n.deps,
            status: n.status.into(),
            worktree_branch: n.worktree_branch,
            artifact_ids: n.artifact_ids,
            retry_count: n.retry_count,
            max_retries: n.max_retries,
            output_summary: n.output_summary,
            error: n.error,
            created_at: n.created_at,
            updated_at: n.updated_at,
        }
    }
}

/// Top-level persisted orchestration run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrchestrationRun {
    /// Run identifier (`run_<ULID>`).
    pub id: String,
    /// Owning session identifier.
    pub session_id: String,
    /// Target workspace root path.
    pub workspace: PathBuf,
    /// Goal prompt.
    pub goal: String,
    /// Current lifecycle status.
    pub status: RunStatus,
    /// Whether plan approval is bypassed.
    pub auto_approve_plan: bool,
    /// Maximum local inference slots for this run.
    pub max_local_slots: usize,
    /// Maximum cloud inference slots for this run.
    pub max_cloud_slots: usize,
    /// Generated plan artifact ID, if created.
    pub plan_artifact_id: Option<String>,
    /// Failure message if failed.
    pub error: Option<String>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

impl From<OrchestrationRun> for OrchestrationRunDto {
    fn from(r: OrchestrationRun) -> Self {
        Self {
            id: r.id,
            session_id: r.session_id,
            workspace: r.workspace,
            goal: r.goal,
            status: r.status.into(),
            auto_approve_plan: r.auto_approve_plan,
            max_local_slots: r.max_local_slots,
            max_cloud_slots: r.max_cloud_slots,
            plan_artifact_id: r.plan_artifact_id,
            error: r.error,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// Parameters for launching a new orchestration run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartRunRequest {
    /// Owning session identifier.
    pub session_id: String,
    /// Target workspace root path.
    pub workspace: PathBuf,
    /// User goal prompt.
    pub goal: String,
    /// Whether execution proceeds immediately after planning without manual approval.
    pub auto_approve_plan: bool,
    /// Optional per-run local slot limit override.
    pub max_local_slots: Option<usize>,
    /// Optional per-run cloud slot limit override.
    pub max_cloud_slots: Option<usize>,
}

/// Snapshot of a run, its DAG nodes, artifacts, and live slot utilization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSnapshot {
    /// Orchestration run record.
    pub run: OrchestrationRun,
    /// All nodes in the run's Task DAG.
    pub nodes: Vec<TaskNode>,
    /// Artifacts associated with the run.
    pub artifacts: Vec<ArtifactSummaryDto>,
    /// Current global inference slot utilization.
    pub slots: SlotUtilization,
}
