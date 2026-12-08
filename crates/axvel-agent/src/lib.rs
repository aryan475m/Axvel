//! Policy engine, fixed tools, progressive skills, MCP host, 3-tier context engine,
//! and multi-turn agent loop for Axvel.

pub mod context;
pub mod error;
pub mod loop_runner;
pub mod mcp;
pub mod policy;
pub mod skills;
pub mod snapshot;
pub mod tools;

pub use context::{
    CompactedFileState, CompactionDecision, CompactionSummary, ContextBudgetStatus, ContextEngine,
    FrozenPrefixSnapshot, MessageRecordLite, RecallPointer, TailFileSlice, TailTurn,
    TokenCalibrator, detect_host_shell, format_host_environment_block, host_environment_block,
    parse_and_validate_compaction,
};
pub use error::{AgentError, ToolError};
pub use loop_runner::{AgentRunner, PreparedTurn, SubagentTaskRequest, SubagentTaskResult};
pub use mcp::{
    McpHost, McpServerConfig, McpServerDirectoryEntry, McpServerStatus, McpToolPointer,
    McpToolSchema, McpTransport, ParsedMcpKeyValue, ParsedMcpServer, compact_tool_schema,
    extract_mcp_mentions, is_secret_env_or_header_key, parse_mcp_servers_json,
};
pub use policy::{
    ApprovalBroker, ApprovePolicy, Effects, PolicyConfig, PolicyDecision, PolicyEngine,
    PolicyEvaluation, PolicyRule, RuleMatch,
};
pub use skills::{
    SkillDoc, SkillPointer, SkillRegistry, SkillReloadDiff, SkillScope, extract_slash_skill_slugs,
};
pub use snapshot::{
    WorkspaceSnapshotManifest, build_hunks, capture_workspace_snapshot,
    diff_workspace_against_snapshot, restore_workspace_snapshot,
};
pub use tools::{ReadTracker, Tool, ToolCtx, ToolOutput, ToolRegistry};
