//! Core paths, layered TOML configuration, structured logging, SQLite store,
//! content-addressed blob storage, and lossless event bus for Axvel.

pub mod blobs;
pub mod config;
pub mod error;
pub mod events;
pub mod logging;
pub mod paths;
pub mod store;

pub use blobs::{BlobEntry, BlobStore};
pub use config::{
    AgentConfig, AxvelConfig, BrowserConfig, McpConfig, McpServerFileEntry, OrchestratorConfig,
    SkillsConfig,
};
pub use error::CoreError;
pub use events::{EventBus, EventSubscription};
pub use logging::{LogGuard, build_env_filter, build_env_filter_from_spec, init_logging};
pub use paths::AxvelPaths;
pub use rusqlite;
pub use store::{
    ApprovalRecord, BlobRecord, CheckpointRecord, CompactionRecord, InstalledModelRecord,
    MessageRecord, Store, StoredEndpointRecord, ToolCallRecord, TurnRecord, WorkspaceRecord,
    WorkspaceUpsertInput, normalize_workspace_path,
};
