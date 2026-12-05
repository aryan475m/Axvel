//! Error types for `axvel-inference`.

use thiserror::Error;

/// Errors returned by hardware probing, telemetry sampling, and inference subsystems.
#[derive(Debug, Error)]
pub enum InferenceError {
    /// Underlying I/O failure.
    #[error("inference I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Platform hardware probing failure.
    #[error("hardware probe error: {0}")]
    HardwareProbe(String),
}
