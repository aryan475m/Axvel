//! Cross-platform IPC transport (UDS / Named Pipes), NDJSON framing, token auth,
//! and JSON-RPC server/client for Axvel.

pub mod auth;
pub mod client;
pub mod endpoint;
pub mod error;
pub mod framing;
pub mod server;

pub use auth::{AuthToken, load_or_create_token, read_token};
pub use client::IpcClient;
pub use endpoint::IpcEndpoint;
pub use error::IpcError;
pub use server::{ConnectionContext, IpcServer, RpcHandler};
