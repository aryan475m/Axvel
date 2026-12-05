//! Policy engine, fixed tools, progressive skills, MCP host, 3-tier context engine,
//! and multi-turn agent loop for Axvel.

pub mod context;
pub mod error;
pub mod loop_runner;
pub mod mcp;
pub mod policy;
pub mod skills;
pub mod tools;

pub use context::{
    CompactedFileState, CompactionDecision, CompactionSummary, ContextBudgetStatus, ContextEngine,
    FrozenPrefixSnapshot, MessageRecordLite, RecallPointer, TailFileSlice, TailTurn,
    TokenCalibrator, parse_and_validate_compaction,
};
pub use error::{AgentError, ToolError};
pub use loop_runner::{AgentRunner, PreparedTurn};
pub use mcp::{
    McpHost, McpServerConfig, McpServerStatus, McpToolPointer, McpToolSchema, McpTransport,
};
pub use policy::{
    ApprovalBroker, ApprovePolicy, Effects, PolicyConfig, PolicyDecision, PolicyEngine,
    PolicyEvaluation, PolicyRule, RuleMatch,
};
pub use skills::{SkillDoc, SkillPointer, SkillRegistry, SkillReloadDiff};
pub use tools::{ReadTracker, Tool, ToolCtx, ToolOutput, ToolRegistry};
