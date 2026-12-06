//! Lightweight async LSP client pool, post-edit diagnostics collector,
//! and go-to-definition support for Axvel.

pub mod client;
pub mod error;
pub mod pool;
pub mod registry;
pub mod transport;

pub use client::{
    DefinitionLocation, LspClient, normalize_display_path, path_to_uri, strip_windows_verbatim,
    uri_to_path,
};
pub use error::LspError;
pub use pool::{FileDiagnosticsReport, LspPool};
pub use registry::{LspRegistry, LspServerSpec, ProbedServer, ResolvedServer, find_binary_in_path};
pub use transport::{LspReader, LspTransport, LspWriter};
