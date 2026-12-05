//! KV-cache memory formula, hardware fit scoring, and candidate model ranking.

use std::cmp::Ordering;

use axvel_protocol::hw::HardwareSnapshot;
use serde::{Deserialize, Serialize};

use crate::models::gguf::GgufMetadata;
use crate::runtime::probe::KvCacheProfile;

/// Default runtime/CUDA/Metal/graph scratch overhead reserved during fit scoring (512 MiB).
pub const DEFAULT_OVERHEAD_BYTES: u64 = 512 * 1024 * 1024;

/// Bytes per KV element ($b_{cache}$) for a [`KvCacheProfile`].
#[must_use]
pub const fn kv_bytes_per_element(profile: &KvCacheProfile) -> f64 {
    match profile {
        KvCacheProfile::F16 => 2.0,
        KvCacheProfile::Q8_0 => 1.0,
        KvCacheProfile::Q4_0 | KvCacheProfile::TurboQuant(_) => 0.5,
    }
}

/// Compute KV cache bytes using Blueprint §5:
/// $$KV = 2 \cdot n_{layers} \cdot n_{kv\_heads} \cdot d_{head} \cdot ctx \cdot b_{cache}$$
#[must_use]
pub fn estimate_kv_bytes(meta: &GgufMetadata, ctx: u32, profile: &KvCacheProfile) -> u64 {
    let layers = u64::from(meta.block_count.unwrap_or(32));
    let kv_heads = u64::from(meta.head_count_kv.or(meta.head_count).unwrap_or(8));
    let head_dim = u64::from(meta.head_dim.unwrap_or(128));
    let b_cache = kv_bytes_per_element(profile);

    let elements = 2.0 * (layers as f64) * (kv_heads as f64) * (head_dim as f64) * f64::from(ctx);
    let bytes = (elements * b_cache).ceil();
    if bytes.is_finite() && bytes >= 0.0 {
        bytes as u64
    } else {
        u64::MAX
    }
}

/// Total memory requirement breakdown for running a model at a given context window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEstimate {
    /// Model weights size on disk / in memory.
    pub weights_bytes: u64,
    /// Estimated KV cache allocation at target `ctx`.
    pub kv_bytes: u64,
    /// Compute runtime & scratch buffer overhead.
    pub overhead_bytes: u64,
    /// Total estimated bytes (`weights + kv + overhead`).
    pub total_bytes: u64,
}

/// Compute `need = weights_bytes + KV + overhead`.
#[must_use]
pub fn estimate_memory_need(
    weights_bytes: u64,
    meta: &GgufMetadata,
    ctx: u32,
    profile: &KvCacheProfile,
    overhead_bytes: u64,
) -> MemoryEstimate {
    let kv_bytes = estimate_kv_bytes(meta, ctx, profile);
    let total_bytes = weights_bytes
        .saturating_add(kv_bytes)
        .saturating_add(overhead_bytes);
    MemoryEstimate {
        weights_bytes,
        kv_bytes,
        overhead_bytes,
        total_bytes,
    }
}

/// Model execution fit tier relative to host VRAM + RAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitVerdict {
    /// Fits completely within dedicated GPU VRAM.
    FitsGpu,
    /// Exceeds VRAM alone, but fits with partial CPU offload (VRAM + RAM).
    FitsOffload,
    /// Fits in system RAM only (no discrete VRAM or CPU fallback).
    FitsCpu,
    /// Exceeds available host memory.
    TooLarge,
}

/// Target role for model recommendation ranking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    /// Primary coding/agentic model.
    Coder,
    /// Lightweight router / compaction / triage model.
    Router,
    /// Reasoning / planning model.
    Planner,
}

/// Candidate model metadata considered by [`rank_candidates`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelCandidate {
    /// Logical identifier (e.g. `"qwen2.5-coder-7b-q4_k_m"`).
    pub id: String,
    /// Intended role.
    pub role: ModelRole,
    /// Relative quality tier (higher = better quality).
    pub quality_tier: u32,
    /// Weight file size in bytes.
    pub weights_bytes: u64,
    /// Parsed GGUF metadata.
    pub gguf: GgufMetadata,
}

/// Computed fit score and headroom for a [`ModelCandidate`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FitScore {
    /// Candidate model ID.
    pub id: String,
    /// Candidate role.
    pub role: ModelRole,
    /// Candidate quality tier.
    pub quality_tier: u32,
    /// Computed memory requirement breakdown.
    pub memory: MemoryEstimate,
    /// Fit classification against host hardware.
    pub verdict: FitVerdict,
    /// Remaining headroom bytes against the governing memory pool (VRAM for `FitsGpu`,
    /// otherwise available RAM / combined pool).
    pub headroom_bytes: i64,
}

/// Evaluate how well `candidate` fits on `hw` at context `ctx` and `profile`.
#[must_use]
pub fn score_model_fit(
    hw: &HardwareSnapshot,
    candidate: &ModelCandidate,
    ctx: u32,
    profile: &KvCacheProfile,
) -> FitScore {
    let memory = estimate_memory_need(
        candidate.weights_bytes,
        &candidate.gguf,
        ctx,
        profile,
        DEFAULT_OVERHEAD_BYTES,
    );

    let best_vram = hw
        .gpus
        .iter()
        .map(|g| g.vram_total_bytes)
        .max()
        .unwrap_or(0);
    let ram_avail = hw.memory.available_bytes;
    let combined = best_vram.saturating_add(ram_avail);

    let (verdict, budget) = if best_vram > 0 && memory.total_bytes <= best_vram {
        (FitVerdict::FitsGpu, best_vram)
    } else if best_vram > 0 && memory.total_bytes <= combined {
        (FitVerdict::FitsOffload, combined)
    } else if memory.total_bytes <= ram_avail {
        (FitVerdict::FitsCpu, ram_avail)
    } else {
        (FitVerdict::TooLarge, ram_avail.max(best_vram))
    };

    let headroom_bytes = if budget >= memory.total_bytes {
        i64::try_from(budget - memory.total_bytes).unwrap_or(i64::MAX)
    } else {
        -i64::try_from(memory.total_bytes - budget).unwrap_or(i64::MAX)
    };

    FitScore {
        id: candidate.id.clone(),
        role: candidate.role,
        quality_tier: candidate.quality_tier,
        memory,
        verdict,
        headroom_bytes,
    }
}

/// Rank candidate models by:
/// 1. Matching `role` first (if specified),
/// 2. Best [`FitVerdict`] (`FitsGpu` > `FitsOffload` > `FitsCpu` > `TooLarge`),
/// 3. Highest `quality_tier`,
/// 4. Highest remaining `headroom_bytes`.
#[must_use]
pub fn rank_candidates(
    hw: &HardwareSnapshot,
    candidates: &[ModelCandidate],
    preferred_role: Option<ModelRole>,
    ctx: u32,
    profile: &KvCacheProfile,
) -> Vec<FitScore> {
    let mut scores: Vec<FitScore> = candidates
        .iter()
        .map(|c| score_model_fit(hw, c, ctx, profile))
        .collect();

    scores.sort_by(|a, b| {
        if let Some(target) = preferred_role {
            let a_match = a.role == target;
            let b_match = b.role == target;
            if a_match != b_match {
                return b_match.cmp(&a_match);
            }
        }

        match a.verdict.cmp(&b.verdict) {
            Ordering::Equal => {}
            ord => return ord,
        }

        match b.quality_tier.cmp(&a.quality_tier) {
            Ordering::Equal => {}
            ord => return ord,
        }

        b.headroom_bytes.cmp(&a.headroom_bytes)
    });

    scores
}
