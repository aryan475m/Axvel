//! Error types for `axvel-artifacts`.

use axvel_core::CoreError;
use thiserror::Error;

/// Errors returned by [`crate::ArtifactStore`] operations.
#[derive(Debug, Error)]
pub enum ArtifactError {
    /// Underlying SQLite or BLAKE3 blob store failure.
    #[error("core storage error: {0}")]
    Core(#[from] CoreError),

    /// Requested artifact or comment does not exist.
    #[error("not found: {0}")]
    NotFound(String),

    /// Caller supplied invalid parameters (e.g. empty body or inverted line range).
    #[error("invalid artifact input: {0}")]
    InvalidInput(String),

    /// Requested artifact version does not exist.
    #[error("artifact '{artifact_id}' has no version v{version}")]
    InvalidVersion {
        /// Target artifact identifier.
        artifact_id: String,
        /// Requested 1-based version number.
        version: u32,
    },

    /// Stored artifact blob did not contain valid UTF-8.
    #[error("artifact content is not valid UTF-8: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),

    /// JSON serialization or deserialization failure.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}
