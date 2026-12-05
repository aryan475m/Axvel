//! Runtime launch adapters (`llama-server` first, `ovms` second).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::runtime::probe::{KvCacheProfile, KvResolution};

/// Supported local inference sidecar runtime kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeKind {
    /// `llama.cpp` `llama-server` (CUDA / Vulkan / SYCL / ROCm / Metal / CPU).
    LlamaServer,
    /// OpenVINO Model Server (`ovms`, preferred for Intel Arc / NPU).
    Ovms,
}

/// Launch specification for a supervised runtime sidecar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeLaunchSpec {
    /// Unique runtime ID (e.g. `"llama-cuda"`).
    pub id: String,
    /// Runtime kind.
    pub kind: RuntimeKind,
    /// Path to executable binary.
    pub binary_path: PathBuf,
    /// Path to local model file (GGUF) or OpenVINO IR model directory.
    pub model_path: PathBuf,
    /// Model name exposed on OpenAI-compatible routes (used by OVMS).
    pub model_name: String,
    /// Bind host (always `127.0.0.1` by default).
    pub host: String,
    /// Dynamically allocated TCP port (if `0`, supervisor allocates an ephemeral port).
    pub port: u16,
    /// Context length (`--ctx-size`).
    pub ctx_size: u32,
    /// Parallel KV slots (`--parallel`).
    pub parallel_slots: u32,
    /// Requested KV cache quantization profile.
    pub kv_profile: KvCacheProfile,
    /// Additional user/manifest flags.
    pub extra_args: Vec<String>,
}

/// Build CLI arguments for the selected [`RuntimeKind`] and resolved KV profile.
#[must_use]
pub fn build_launch_args(spec: &RuntimeLaunchSpec, kv: &KvResolution) -> Vec<String> {
    let mut args = match spec.kind {
        RuntimeKind::LlamaServer => {
            let mut a = vec![
                "--model".to_owned(),
                spec.model_path.display().to_string(),
                "--host".to_owned(),
                spec.host.clone(),
                "--port".to_owned(),
                spec.port.to_string(),
                "--ctx-size".to_owned(),
                spec.ctx_size.to_string(),
                "--parallel".to_owned(),
                spec.parallel_slots.max(1).to_string(),
                "--jinja".to_owned(),
                "--kv-unified".to_owned(),
                "--cache-reuse".to_owned(),
                "256".to_owned(),
            ];
            if kv.flash_attn {
                a.push("--flash-attn".to_owned());
            }
            let cache_type = kv.effective.as_cache_type().to_owned();
            a.extend([
                "--cache-type-k".to_owned(),
                cache_type.clone(),
                "--cache-type-v".to_owned(),
                cache_type,
            ]);
            a
        }
        RuntimeKind::Ovms => vec![
            "--rest_port".to_owned(),
            spec.port.to_string(),
            "--rest_bind_address".to_owned(),
            spec.host.clone(),
            "--model_path".to_owned(),
            spec.model_path.display().to_string(),
            "--model_name".to_owned(),
            spec.model_name.clone(),
        ],
    };

    args.extend(spec.extra_args.iter().cloned());
    args
}

/// Health-check HTTP URL for the given runtime kind.
#[must_use]
pub fn health_endpoint_url(kind: RuntimeKind, host: &str, port: u16) -> String {
    match kind {
        RuntimeKind::LlamaServer => format!("http://{host}:{port}/health"),
        RuntimeKind::Ovms => format!("http://{host}:{port}/v2/health/ready"),
    }
}
