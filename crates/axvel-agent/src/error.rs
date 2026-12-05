//! Error types for `axvel-agent`.

use axvel_code::CodeError;
use axvel_core::CoreError;
use axvel_inference::providers::ProviderError;
use axvel_protocol::ids::SessionId;
use thiserror::Error;

/// Errors returned by tools in `axvel-agent`.
#[derive(Debug, Error)]
pub enum ToolError {
    /// Invalid or missing tool call arguments.
    #[error("invalid tool arguments: {0}")]
    InvalidArgs(String),

    /// Target resource, skill, or MCP server/tool was not found.
    #[error("not found: {0}")]
    NotFound(String),

    /// Tool execution failed.
    #[error("tool execution error: {0}")]
    Execution(String),

    /// Code intelligence or patch engine failure.
    #[error("code error: {0}")]
    Code(#[from] CodeError),

    /// Core store or blob failure.
    #[error("core error: {0}")]
    Core(#[from] CoreError),

    /// Underlying filesystem or process I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Shell or external command exceeded its timeout.
    #[error("command timed out after {0}s")]
    Timeout(u64),
}

/// Top-level error type for policy, skills, MCP, context engine, and agent loop.
#[derive(Debug, Error)]
pub enum AgentError {
    /// Action denied by policy rules.
    #[error("policy denied: {0}")]
    PolicyDenied(String),

    /// Action denied by user or approval broker.
    #[error("approval denied: {0}")]
    ApprovalDenied(String),

    /// Approval request was cancelled or expired.
    #[error("approval cancelled")]
    ApprovalCancelled,

    /// Tool execution error.
    #[error("tool error: {0}")]
    Tool(#[from] ToolError),

    /// Skill discovery or loading failure.
    #[error("skill error: {0}")]
    Skill(String),

    /// MCP transport or protocol failure.
    #[error("mcp error: {0}")]
    Mcp(String),

    /// Context budgeting or compaction failure.
    #[error("context error: {0}")]
    Context(String),

    /// Inference provider failure.
    #[error("provider error: {0}")]
    Provider(#[from] ProviderError),

    /// Core persistence or event bus failure.
    #[error("core error: {0}")]
    Core(#[from] CoreError),

    /// Code intelligence or patch engine failure.
    #[error("code error: {0}")]
    Code(#[from] CodeError),

    /// JSON serialization or deserialization failure.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// Underlying I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Agent loop reached maximum reasoning/tool steps per turn.
    #[error("turn exceeded step limit ({0} steps)")]
    StepLimitExceeded(usize),

    /// Another turn is already active on the target session.
    #[error("session {0} already has an active turn")]
    SessionBusy(SessionId),

    /// Turn or operation was cancelled.
    #[error("operation cancelled")]
    Cancelled,
}
