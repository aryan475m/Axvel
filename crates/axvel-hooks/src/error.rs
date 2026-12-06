//! Error types for `axvel-hooks`.

use thiserror::Error;

/// Errors returned while loading or executing external lifecycle hooks.
#[derive(Debug, Error)]
pub enum HookError {
    /// Underlying filesystem or process I/O error.
    #[error("hook I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Failed to parse TOML hook configuration.
    #[error("hook configuration error: {0}")]
    Config(String),

    /// JSON serialization or deserialization error.
    #[error("hook JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Invalid glob pattern in a hook `matcher`.
    #[error("invalid hook matcher '{pattern}': {message}")]
    InvalidMatcher {
        /// Raw glob pattern.
        pattern: String,
        /// Glob parse error message.
        message: String,
    },

    /// Hook child process failed to spawn.
    #[error("failed to spawn hook '{name}': {message}")]
    Spawn {
        /// Hook name.
        name: String,
        /// Underlying spawn error message.
        message: String,
    },
}
