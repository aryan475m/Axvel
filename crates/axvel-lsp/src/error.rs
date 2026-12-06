//! Error types for `axvel-lsp`.

use thiserror::Error;

/// Errors produced by the LSP transport, client lifecycle, or pool.
#[derive(Debug, Error)]
pub enum LspError {
    /// Underlying I/O error spawning or communicating with a language server.
    #[error("LSP I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON serialization or deserialization failure.
    #[error("LSP JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// File path could not be converted into a valid `file://` LSP URI.
    #[error("invalid LSP file URI for path: {0}")]
    InvalidUri(String),

    /// Malformed LSP framing header or JSON-RPC envelope.
    #[error("LSP protocol error: {0}")]
    Protocol(String),

    /// JSON-RPC error response returned by the language server.
    #[error("LSP server error ({code}): {message}")]
    ServerError {
        /// JSON-RPC error code.
        code: i64,
        /// JSON-RPC error message.
        message: String,
    },

    /// Request or initialization timed out.
    #[error("LSP operation timed out")]
    Timeout,

    /// Configured language server binary is not available on this machine.
    #[error("language server '{command}' for '{language_id}' is unavailable")]
    Unavailable {
        /// Language identifier.
        language_id: String,
        /// Expected binary name.
        command: String,
    },

    /// Language server transport closed unexpectedly.
    #[error("LSP transport closed")]
    Closed,
}
