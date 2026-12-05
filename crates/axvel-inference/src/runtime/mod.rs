//! Supervised local inference sidecar runtime management (`llama-server`, `ovms`).

pub mod adapter;
pub mod error;
pub mod probe;
pub mod process_group;
pub mod supervisor;

pub use adapter::{RuntimeKind, RuntimeLaunchSpec, build_launch_args, health_endpoint_url};
pub use error::RuntimeError;
pub use probe::{
    KvCacheProfile, KvResolution, RuntimeCapabilities, parse_llama_help, probe_binary_capabilities,
    resolve_kv_fallback,
};
pub use process_group::ProcessGuard;
pub use supervisor::{
    LogRingBuffer, RestartPolicy, RuntimeState, RuntimeSupervisor, allocate_ephemeral_port,
};
