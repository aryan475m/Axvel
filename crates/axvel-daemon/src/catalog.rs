//! Embedded & disk-overridable model and runtime registry catalogs (`models.toml`, `runtimes.toml`).

use std::path::Path;

use axvel_inference::models::{
    FitVerdict, GgufMetadata, ModelCandidate, ModelRole, rank_candidates,
};
use axvel_inference::runtime::KvCacheProfile;
use axvel_protocol::hw::HardwareSnapshot;
use axvel_protocol::methods::{ModelRecommendationDto, RuntimeDescriptorDto};
use serde::Deserialize;

use crate::error::DaemonError;

const DEFAULT_MODELS_TOML: &str = include_str!("../../../registry/models.toml");
const DEFAULT_RUNTIMES_TOML: &str = include_str!("../../../registry/runtimes.toml");

#[derive(Debug, Deserialize)]
struct ModelsManifest {
    #[serde(default)]
    models: Vec<ModelCatalogEntry>,
}

#[derive(Debug, Deserialize)]
struct ModelCatalogEntry {
    id: String,
    repo: String,
    file: String,
    role: String,
    quant: String,
    quality_tier: u32,
    weights_bytes: u64,
    n_layers: u32,
    n_kv_heads: u32,
    head_dim: u32,
}

#[derive(Debug, Deserialize)]
struct RuntimesManifest {
    #[serde(default)]
    runtimes: Vec<RuntimeDescriptorDto>,
}

/// Load runtime descriptors from `<axvel_home>/runtimes.toml` or embedded defaults.
pub fn load_runtime_catalog(axvel_home: &Path) -> Result<Vec<RuntimeDescriptorDto>, DaemonError> {
    let override_path = axvel_home.join("runtimes.toml");
    let raw = if override_path.is_file() {
        std::fs::read_to_string(&override_path)?
    } else {
        DEFAULT_RUNTIMES_TOML.to_owned()
    };
    let manifest: RuntimesManifest =
        toml::from_str(&raw).map_err(|e| DaemonError::Catalog(e.to_string()))?;
    Ok(manifest.runtimes)
}

/// Rank catalog models against `hw` for optional `role` and `ctx` length.
pub fn recommend_models(
    axvel_home: &Path,
    hw: &HardwareSnapshot,
    role_filter: Option<&str>,
    ctx: u32,
) -> Result<Vec<ModelRecommendationDto>, DaemonError> {
    let override_path = axvel_home.join("models.toml");
    let raw = if override_path.is_file() {
        std::fs::read_to_string(&override_path)?
    } else {
        DEFAULT_MODELS_TOML.to_owned()
    };
    let manifest: ModelsManifest =
        toml::from_str(&raw).map_err(|e| DaemonError::Catalog(e.to_string()))?;

    let target_role = role_filter.map(parse_role);
    let mut candidates = Vec::new();
    let mut meta_by_id = std::collections::HashMap::new();

    for entry in manifest.models {
        let role = parse_role(&entry.role);
        meta_by_id.insert(
            entry.id.clone(),
            (entry.repo, entry.file, entry.role, entry.quant),
        );
        candidates.push(ModelCandidate {
            id: entry.id,
            role,
            quality_tier: entry.quality_tier,
            weights_bytes: entry.weights_bytes,
            gguf: GgufMetadata {
                version: 3,
                tensor_count: 0,
                architecture: "llama".to_owned(),
                name: None,
                file_type: None,
                block_count: Some(entry.n_layers),
                head_count: Some(entry.n_kv_heads),
                head_count_kv: Some(entry.n_kv_heads),
                embedding_length: Some(entry.n_kv_heads.saturating_mul(entry.head_dim)),
                head_dim: Some(entry.head_dim),
                context_length: Some(ctx.max(512)),
            },
        });
    }

    let ranked = rank_candidates(
        hw,
        &candidates,
        target_role,
        ctx.max(512),
        &KvCacheProfile::F16,
    );
    let best_vram = hw
        .gpus
        .iter()
        .map(|g| g.vram_total_bytes)
        .max()
        .unwrap_or(0);
    let ram_avail = hw.memory.available_bytes;
    let combined = best_vram.saturating_add(ram_avail);

    let out = ranked
        .into_iter()
        .map(|score| {
            let (repo, file, role, quant) = meta_by_id.remove(&score.id).unwrap_or_else(|| {
                (
                    String::new(),
                    String::new(),
                    "coder".to_owned(),
                    String::new(),
                )
            });
            let (verdict, budget_bytes) = match score.verdict {
                FitVerdict::FitsGpu => ("fits_gpu", best_vram),
                FitVerdict::FitsOffload => ("fits_offload", combined),
                FitVerdict::FitsCpu => ("fits_cpu", ram_avail),
                FitVerdict::TooLarge => ("too_large", ram_avail.max(best_vram)),
            };
            let utilization = if budget_bytes == 0 {
                1.0
            } else {
                (score.memory.total_bytes as f64 / budget_bytes as f64) as f32
            };
            ModelRecommendationDto {
                id: score.id,
                repo,
                file,
                role,
                quant,
                quality_tier: u8::try_from(score.quality_tier).unwrap_or(u8::MAX),
                verdict: verdict.to_owned(),
                total_required_bytes: score.memory.total_bytes,
                budget_bytes,
                headroom_bytes: score.headroom_bytes,
                utilization,
            }
        })
        .collect();
    Ok(out)
}

fn parse_role(raw: &str) -> ModelRole {
    match raw.trim().to_ascii_lowercase().as_str() {
        "router" => ModelRole::Router,
        "planner" => ModelRole::Planner,
        _ => ModelRole::Coder,
    }
}
