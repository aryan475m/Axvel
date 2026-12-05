//! Error types for `axvel-inference::models`.

use thiserror::Error;

/// Errors returned by GGUF parsing, model fit scoring, or downloading.
#[derive(Debug, Error)]
pub enum ModelError {
    /// I/O error on local model or `.part` files.
    #[error("model I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// HTTP download or range-request error.
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    /// JSON state serialization error.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// Invalid or truncated GGUF binary header.
    #[error("invalid GGUF header: {0}")]
    InvalidGguf(String),

    /// Downloaded file failed SHA-256 verification.
    #[error("sha256 mismatch: expected {expected}, got {actual}")]
    Sha256Mismatch {
        /// Expected hex SHA-256 digest.
        expected: String,
        /// Actual computed hex SHA-256 digest.
        actual: String,
    },

    /// Unexpected HTTP status during download or header fetch.
    #[error("download server error ({status}): {message}")]
    Server {
        /// HTTP status code.
        status: u16,
        /// Details.
        message: String,
    },

    /// Download was cancelled via `CancellationToken`.
    #[error("download cancelled")]
    Cancelled,
}
