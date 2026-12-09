//! Error types for `axvel-ipc`.

use thiserror::Error;

/// Errors returned by IPC transport, framing, auth, server, or client layers.
#[derive(Debug, Error)]
pub enum IpcError {
    /// Underlying OS I/O error.
    #[error("ipc I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON serialization or deserialization failed.
    #[error("ipc JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Invalid or malformed endpoint name/path.
    #[error("invalid ipc endpoint '{endpoint}': {reason}")]
    InvalidEndpoint {
        /// Raw endpoint identifier.
        endpoint: String,
        /// Explanation.
        reason: String,
    },

    /// Inbound frame exceeded `MAX_FRAME_BYTES`.
    #[error("ipc frame exceeded max size ({size} > {max} bytes)")]
    FrameTooLarge {
        /// Observed byte count.
        size: usize,
        /// Configured ceiling.
        max: usize,
    },

    /// Unexpected EOF while reading frame or waiting for response.
    #[error("ipc connection closed")]
    ConnectionClosed,

    /// Authentication token missing, unreadable, or rejected.
    #[error("ipc authentication failed: {0}")]
    AuthFailed(String),

    /// Protocol version mismatch during `daemon.hello`.
    #[error("ipc protocol version mismatch: client={client}, daemon={daemon}")]
    VersionMismatch {
        /// Client protocol version.
        client: u32,
        /// Daemon protocol version.
        daemon: u32,
    },

    /// Remote JSON-RPC server returned a structured error.
    #[error("rpc error {code}: {message}")]
    Rpc {
        /// JSON-RPC error code.
        code: i32,
        /// Error message.
        message: String,
        /// Optional structured error payload.
        data: Option<serde_json::Value>,
    },

    /// WebSocket transport or handshake failure.
    #[error("ipc WebSocket transport error: {0}")]
    Transport(String),

    /// Attempted to bind WebSocket listener on a non-loopback address without `--allow-remote`.
    #[error("remote bind forbidden: {0}")]
    RemoteBindForbidden(String),
}

impl IpcError {
    /// Return `true` when this error indicates a dropped or broken local transport.
    #[must_use]
    pub fn is_transport_error(&self) -> bool {
        matches!(
            self,
            Self::ConnectionClosed | Self::Io(_) | Self::Transport(_)
        )
    }
}
