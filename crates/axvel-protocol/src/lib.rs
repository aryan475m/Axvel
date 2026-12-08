//! Wire protocol, JSON-RPC 2.0 envelopes, typed RPC methods, event topics,
//! prefixed identifiers, and hardware DTOs for Axvel.

pub mod browser;
pub mod error;
pub mod events;
pub mod extensions;
pub mod hw;
pub mod ids;
pub mod jsonrpc;
pub mod methods;
pub mod orchestrator;

/// Current wire protocol version negotiated during `daemon.hello`.
pub const PROTOCOL_VERSION: u32 = 1;

pub use error::ProtocolError;
