//! Error types for `axvel-core`.

use thiserror::Error;

/// Errors returned by paths, config, logging, SQLite store, blob store, and event bus.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Underlying filesystem or I/O error.
    #[error("core I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Configuration loading or validation failure.
    #[error("configuration error: {0}")]
    Config(String),

    /// Logging subscriber initialization error.
    #[error("logging initialization error: {0}")]
    Logging(String),

    /// SQLite database error.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// SQLite schema migration error.
    #[error("database migration error: {0}")]
    Migration(#[from] rusqlite_migration::Error),

    /// SQLite actor channel closed unexpectedly.
    #[error("sqlite store actor stopped")]
    StoreClosed,

    /// JSON serialization or deserialization failure.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// Protocol primitive validation error.
    #[error("protocol error: {0}")]
    Protocol(#[from] axvel_protocol::ProtocolError),

    /// Content-addressed blob validation or integrity failure.
    #[error("blob error: {0}")]
    Blob(String),

    /// Requested record was not found.
    #[error("not found: {0}")]
    NotFound(String),
}
