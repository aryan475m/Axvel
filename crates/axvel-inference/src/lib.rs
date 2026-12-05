//! Hardware probing, live 1 Hz telemetry, inference providers, sidecar supervisor,
//! and GGUF model hub for Axvel.

pub mod error;
pub mod hw;
pub mod models;
pub mod providers;
pub mod runtime;

pub use error::InferenceError;
