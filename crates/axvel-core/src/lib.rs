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
pub use config::{AgentConfig, AxvelConfig, BrowserConfig, OrchestratorConfig};
pub use error::CoreError;
pub use events::{EventBus, EventSubscription};
pub use logging::{LogGuard, init_logging};
pub use paths::AxvelPaths;
pub use rusqlite;
pub use store::{
    ApprovalRecord, BlobRecord, CheckpointRecord, CompactionRecord, InstalledModelRecord,
    MessageRecord, Store, StoredEndpointRecord, ToolCallRecord, TurnRecord, WorkspaceRecord,
};
