//! Error types for `axvel-orchestrator`.

use axvel_agent::AgentError;
use axvel_artifacts::ArtifactError;
use axvel_core::CoreError;
use axvel_inference::providers::ProviderError;
use thiserror::Error;

/// Errors returned by DAG validation, semaphore scheduling, persistence, and execution.
#[derive(Debug, Error)]
pub enum OrchestratorError {
    /// Core SQLite or event bus failure.
    #[error("core error: {0}")]
    Core(#[from] CoreError),

    /// Artifact persistence error.
    #[error("artifact error: {0}")]
    Artifact(#[from] ArtifactError),

    /// Underlying agent loop error.
    #[error("agent error: {0}")]
    Agent(#[from] AgentError),

    /// Inference provider error.
    #[error("provider error: {0}")]
    Provider(#[from] ProviderError),

    /// Task DAG failed structural validation (cycle, unknown dependency, duplicate ID).
    #[error("invalid task graph: {0}")]
    InvalidGraph(String),

    /// Requested run or node was not found.
    #[error("not found: {0}")]
    NotFound(String),

    /// Run or node is not in a valid state for the requested transition.
    #[error("invalid orchestrator state: {0}")]
    InvalidState(String),

    /// Git worktree setup or command execution failed.
    #[error("git worktree error: {0}")]
    Git(String),

    /// Sequential merge of a scratch worktree hit conflicts or dirty main workspace.
    #[error("merge conflict on branch '{branch}': {detail}")]
    MergeConflict {
        /// Scratch branch whose commits could not be cleanly merged.
        branch: String,
        /// Conflicted or dirty file paths.
        files: Vec<String>,
        /// Human-readable conflict description.
        detail: String,
    },

    /// Execution or slot wait was canceled.
    #[error("orchestration canceled")]
    Cancelled,

    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON serialization/deserialization error.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}
