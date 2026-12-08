//! Embeddable Axvel daemon service wiring and JSON-RPC 2.0 dispatch.

pub mod catalog;
pub mod error;
pub mod extensions;
pub mod git;
pub mod rpc;
pub mod service;
pub mod workspace;

pub use error::DaemonError;
pub use rpc::DaemonRpcHandler;
pub use service::{DaemonOptions, DaemonService};
