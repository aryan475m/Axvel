//! Error types for `axvel-inference::runtime`.

use thiserror::Error;

/// Errors returned by capability probing, process guarding, or sidecar supervision.
#[derive(Debug, Error)]
pub enum RuntimeError {
    /// Underlying process or I/O error.
    #[error("runtime I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// HTTP health-check error.
    #[error("runtime health check http error: {0}")]
    Http(#[from] reqwest::Error),

    /// Invalid launch configuration or missing binary.
    #[error("invalid runtime configuration: {0}")]
    Config(String),

    /// Sidecar exited unexpectedly before passing health checks.
    #[error("runtime exited prematurely (status: {status})")]
    ExitedEarly {
        /// Exit description.
        status: String,
    },

    /// Health check timed out before the sidecar became ready.
    #[error("runtime health check timed out after {timeout_ms} ms")]
    HealthTimeout {
        /// Timeout in milliseconds.
        timeout_ms: u64,
    },

    /// Platform process-group / Job Object error.
    #[error("process guard error: {0}")]
    ProcessGuard(String),
}
