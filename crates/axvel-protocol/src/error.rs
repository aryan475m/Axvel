//! Error types for `axvel-protocol`.

use thiserror::Error;

/// Errors produced when constructing or validating protocol primitives.
#[derive(Debug, Error)]
pub enum ProtocolError {
    /// An identifier did not match its expected prefix or ULID payload.
    #[error("invalid {kind} id '{value}': {reason}")]
    InvalidId {
        /// Human-readable identifier type name.
        kind: &'static str,
        /// The raw string that failed validation.
        value: String,
        /// Details explaining why validation failed.
        reason: String,
    },

    /// An unknown event topic string was encountered.
    #[error("unknown event topic: '{0}'")]
    UnknownEventTopic(String),

    /// JSON serialization or deserialization failure.
    #[error("protocol json error: {0}")]
    Json(#[from] serde_json::Error),
}
