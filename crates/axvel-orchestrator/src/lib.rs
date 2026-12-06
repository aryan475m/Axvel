//! Persistent Task DAG orchestrator, role-specialized agents, bounded inference
//! slot semaphore, and scratch worktree merge coordination for Axvel.

pub mod dag;
pub mod engine;
pub mod error;
pub mod executor;
pub mod model;
pub mod semaphore;
pub mod store;
pub mod worktree;

pub use dag::{compute_stages, ready_nodes, validate_dag};
pub use engine::OrchestratorEngine;
pub use error::OrchestratorError;
pub use executor::{
    AgentNodeExecutor, DebuggerContext, NodeExecContext, NodeExecOutput, NodeExecutor, PlanOutput,
    PlannedTask, PlannerContext, ReviewOutput, role_system_prompt,
};
pub use model::{
    AgentRole, NodeStatus, OrchestrationRun, RunSnapshot, RunStatus, SlotUtilization,
    StartRunRequest, TaskNode,
};
pub use semaphore::{InferenceSemaphore, SlotPermit, SlotPool};
pub use store::OrchestratorStore;
pub use worktree::{MergeOutcome, WorktreeCoordinator, WorktreeLease};
