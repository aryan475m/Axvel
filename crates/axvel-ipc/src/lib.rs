//! Cross-platform IPC transport (UDS / Named Pipes), NDJSON framing, token auth,
//! and JSON-RPC server/client for Axvel.

pub mod auth;
pub mod client;
pub mod endpoint;
pub mod error;
pub mod framing;
pub mod server;
pub mod ws_client;
pub mod ws_server;

pub use auth::{AuthToken, load_or_create_token, read_token};
pub use client::IpcClient;
pub use endpoint::IpcEndpoint;
pub use error::IpcError;
pub use server::{ConnectionContext, IpcServer, RpcHandler};
pub use ws_client::validate_ws_url;
pub use ws_server::{HealthProvider, WsHealthSnapshot, WsServer, validate_ws_bind_addr};
