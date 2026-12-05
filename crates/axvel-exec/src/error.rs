//! Error types for `axvel-exec`.

use std::path::PathBuf;

use thiserror::Error;

/// Errors produced by PTY lifecycle, process-tree guards, or sandboxing backends.
#[derive(Debug, Error)]
pub enum ExecError {
    /// Failed to allocate, resize, read, or spawn a PTY session.
    #[error("PTY error: {0}")]
    Pty(String),

    /// Failed to attach or enforce an OS process guard (Job Object / process group).
    #[error("process guard error: {0}")]
    ProcessGuard(String),

    /// Failed to spawn or configure an OS sandbox backend.
    #[error("sandbox error: {0}")]
    Sandbox(String),

    /// Requested terminal session ID does not exist.
    #[error("terminal session not found: {0}")]
    NotFound(String),

    /// Terminal grid dimensions are invalid (`cols == 0` or `rows == 0`).
    #[error("invalid terminal dimensions: {cols}x{rows}")]
    InvalidDimensions {
        /// Requested column count.
        cols: u16,
        /// Requested row count.
        rows: u16,
    },

    /// Requested working directory does not exist or is not a directory.
    #[error("invalid working directory: {}", .0.display())]
    InvalidCwd(PathBuf),

    /// Operation attempted against a terminal session whose stdin/PTY has closed.
    #[error("terminal session closed: {0}")]
    Closed(String),

    /// Underlying I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
