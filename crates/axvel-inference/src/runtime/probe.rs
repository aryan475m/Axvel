//! Binary capability probing (`--help`) and KV cache profile fallback resolution.

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::runtime::error::RuntimeError;

/// Requested KV cache quantization profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KvCacheProfile {
    /// Experimental TurboQuant cache type (e.g. `"turbo4"`, `"turbo8"`).
    TurboQuant(String),
    /// 8-bit quantized KV cache (`q8_0`).
    Q8_0,
    /// 4-bit quantized KV cache (`q4_0`).
    Q4_0,
    /// Unquantized 16-bit floating point KV cache (`f16`).
    F16,
}

impl KvCacheProfile {
    /// CLI `--cache-type-k` / `--cache-type-v` token string.
    #[must_use]
    pub fn as_cache_type(&self) -> &str {
        match self {
            Self::TurboQuant(name) => name.as_str(),
            Self::Q8_0 => "q8_0",
            Self::Q4_0 => "q4_0",
            Self::F16 => "f16",
        }
    }
}

/// Probed feature flags supported by a `llama-server` binary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCapabilities {
    /// Supported `--cache-type-k` / `--cache-type-v` identifiers parsed from `--help`.
    pub supported_cache_types: BTreeSet<String>,
    /// Whether `--flash-attn` / `-fa` is supported (required by llama.cpp for V-cache quantization).
    pub supports_flash_attn: bool,
    /// Whether `--kv-unified` is supported.
    pub supports_kv_unified: bool,
    /// Whether `--cache-reuse` is supported.
    pub supports_cache_reuse: bool,
    /// Whether `--jinja` is supported.
    pub supports_jinja: bool,
}

/// Effective KV cache profile after applying Blueprint R9 fallback rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KvResolution {
    /// Resolved profile actually passed to the runtime.
    pub effective: KvCacheProfile,
    /// Whether flash attention should be enabled.
    pub flash_attn: bool,
    /// Explanation if the requested profile was downgraded.
    pub fallback_reason: Option<String>,
}

/// Parse `llama-server --help` output to discover supported KV cache types and flags.
#[must_use]
pub fn parse_llama_help(help_text: &str) -> RuntimeCapabilities {
    let lower = help_text.to_ascii_lowercase();
    let mut cache_types = BTreeSet::new();

    for token in [
        "f32", "f16", "bf16", "q8_0", "q4_0", "q4_1", "iq4_nl", "q5_0", "q5_1", "turbo8", "turbo4",
        "turbo3", "turbo2",
    ] {
        if contains_word(&lower, token) {
            cache_types.insert(token.to_owned());
        }
    }

    // Also pick up any other `turbo*` tokens advertised in experimental builds.
    for word in lower.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-') {
        if word.starts_with("turbo") && word.len() > 5 {
            cache_types.insert(word.to_owned());
        }
    }

    RuntimeCapabilities {
        supported_cache_types: cache_types,
        supports_flash_attn: lower.contains("--flash-attn") || lower.contains("-fa "),
        supports_kv_unified: lower.contains("--kv-unified"),
        supports_cache_reuse: lower.contains("--cache-reuse"),
        supports_jinja: lower.contains("--jinja"),
    }
}

/// Invoke `<binary> --help` and parse its advertised capabilities.
pub async fn probe_binary_capabilities(binary: &Path) -> Result<RuntimeCapabilities, RuntimeError> {
    let output = Command::new(binary).arg("--help").output().await?;
    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.stderr.is_empty() {
        combined.push('\n');
        combined.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    Ok(parse_llama_help(&combined))
}

/// Resolve the requested [`KvCacheProfile`] along the Blueprint R9 fallback chain:
/// `turbo* -> q8_0/q4_0 -> f16`, enforcing flash attention when quantizing KV caches.
#[must_use]
pub fn resolve_kv_fallback(requested: &KvCacheProfile, caps: &RuntimeCapabilities) -> KvResolution {
    if matches!(requested, KvCacheProfile::F16) {
        return KvResolution {
            effective: KvCacheProfile::F16,
            flash_attn: caps.supports_flash_attn,
            fallback_reason: None,
        };
    }

    let req_name = requested.as_cache_type().to_ascii_lowercase();
    let req_supported = caps.supported_cache_types.contains(&req_name) && caps.supports_flash_attn;
    if req_supported {
        return KvResolution {
            effective: requested.clone(),
            flash_attn: true,
            fallback_reason: None,
        };
    }

    let missing_reason = if !caps.supports_flash_attn {
        format!("flash attention unavailable; cannot enable '{req_name}' KV quantization")
    } else {
        format!("runtime binary does not support '{req_name}' KV cache type")
    };

    if caps.supports_flash_attn {
        if caps.supported_cache_types.contains("q8_0")
            && !matches!(requested, KvCacheProfile::Q8_0 | KvCacheProfile::Q4_0)
        {
            return KvResolution {
                effective: KvCacheProfile::Q8_0,
                flash_attn: true,
                fallback_reason: Some(format!("{missing_reason}; fell back to q8_0")),
            };
        }
        if caps.supported_cache_types.contains("q4_0") && !matches!(requested, KvCacheProfile::Q4_0)
        {
            return KvResolution {
                effective: KvCacheProfile::Q4_0,
                flash_attn: true,
                fallback_reason: Some(format!("{missing_reason}; fell back to q4_0")),
            };
        }
    }

    KvResolution {
        effective: KvCacheProfile::F16,
        flash_attn: caps.supports_flash_attn,
        fallback_reason: Some(format!("{missing_reason}; fell back to f16")),
    }
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|tok| tok == needle)
}
