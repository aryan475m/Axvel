//! Error types for `axvel-browser`.

use std::path::PathBuf;

use axvel_core::CoreError;
use axvel_protocol::ids::SessionId;
use thiserror::Error;

/// Errors returned by browser discovery, URL safety policy, CDP launch, and page actions.
#[derive(Debug, Error)]
pub enum BrowserError {
    /// No compatible Chromium-based browser executable was discovered on the host.
    #[error("{0}")]
    NoBrowserFound(String),

    /// Explicitly configured browser executable path does not exist or is not a file.
    #[error("configured browser executable not found: {}", .0.display())]
    ExecutableNotFound(PathBuf),

    /// Target URL uses a disallowed scheme or violates URL safety rules.
    #[error("blocked URL '{url}': {reason}")]
    UrlBlocked {
        /// Original URL string.
        url: String,
        /// Explanation of why it was blocked.
        reason: String,
    },

    /// External non-localhost URL requires interactive approval under policy.
    #[error("browser navigation to external host '{host}' requires approval ({url})")]
    ApprovalRequired {
        /// Target URL.
        url: String,
        /// Parsed host.
        host: String,
    },

    /// Requested browser session is not active.
    #[error("no active browser session for {0}")]
    SessionNotFound(SessionId),

    /// Invalid or missing caller parameters.
    #[error("invalid browser parameters: {0}")]
    InvalidInput(String),

    /// Failed to launch or attach to the headless Chromium process.
    #[error("failed to launch browser: {0}")]
    LaunchFailed(String),

    /// Chromium DevTools Protocol command or page action failed.
    #[error("CDP error: {0}")]
    Cdp(String),

    /// Browser launch or CDP operation timed out.
    #[error("browser operation timed out: {0}")]
    Timeout(String),

    /// Core blob or event store error.
    #[error("core error: {0}")]
    Core(#[from] CoreError),

    /// Filesystem or process I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
