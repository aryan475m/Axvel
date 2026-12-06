//! External lifecycle hooks configuration and JSON stdin/stdout runner for Axvel.

pub mod config;
pub mod error;
pub mod runner;

pub use config::{
    FailMode, HookCommand, HookDefinition, HookEvent, HookSource, ResolvedHook, load_hooks,
};
pub use error::HookError;
pub use runner::{
    HookDecision, HookExecutionRecord, HookOutcome, HookPayload, HookResponse, HookRunner,
    make_static_hook,
};
