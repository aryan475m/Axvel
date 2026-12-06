//! Error types for `axvel-daemon`.

use axvel_agent::AgentError;
use axvel_artifacts::ArtifactError;
use axvel_browser::BrowserError;
use axvel_code::CodeError;
use axvel_core::CoreError;
use axvel_exec::ExecError;
use axvel_inference::providers::ProviderError;
use axvel_inference::runtime::RuntimeError;
use axvel_ipc::IpcError;
use axvel_orchestrator::OrchestratorError;
use thiserror::Error;

/// Errors returned by [`crate::DaemonService`] startup, wiring, or RPC dispatch.
#[derive(Debug, Error)]
pub enum DaemonError {
    /// Core configuration, SQLite store, or blob failure.
    #[error("core error: {0}")]
    Core(#[from] CoreError),

    /// IPC transport or authentication setup failure.
    #[error("ipc error: {0}")]
    Ipc(#[from] IpcError),

    /// Agent runtime or policy error.
    #[error("agent error: {0}")]
    Agent(#[from] AgentError),

    /// Inference provider error.
    #[error("provider error: {0}")]
    Provider(#[from] ProviderError),

    /// Supervised local runtime error.
    #[error("runtime error: {0}")]
    Runtime(#[from] RuntimeError),

    /// Code intelligence error.
    #[error("code error: {0}")]
    Code(#[from] CodeError),

    /// PTY / process isolation error.
    #[error("exec error: {0}")]
    Exec(#[from] ExecError),

    /// Versioned artifact persistence error.
    #[error("artifact error: {0}")]
    Artifact(#[from] ArtifactError),

    /// Headless browser automation error.
    #[error("browser error: {0}")]
    Browser(#[from] BrowserError),

    /// Multi-agent DAG orchestrator error.
    #[error("orchestrator error: {0}")]
    Orchestrator(#[from] OrchestratorError),

    /// Manifest or configuration parsing error.
    #[error("catalog error: {0}")]
    Catalog(String),

    /// Git status or worktree operation failed.
    #[error("git error: {0}")]
    Git(String),

    /// I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
