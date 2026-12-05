//! Hardware probe and live telemetry DTOs shared between daemon and clients.

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Complete hardware snapshot captured on the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HardwareSnapshot {
    /// Timestamp when the snapshot was captured.
    pub captured_at: DateTime<Utc>,
    /// Operating system identifier (e.g. `"windows"`, `"linux"`, `"macos"`).
    pub os: String,
    /// CPU architecture (e.g. `"x86_64"`, `"aarch64"`).
    pub arch: String,
    /// CPU topology and SIMD capabilities.
    pub cpu: CpuInfo,
    /// System RAM totals.
    pub memory: MemoryInfo,
    /// Detected GPU adapters.
    pub gpus: Vec<GpuInfo>,
    /// Detected NPU accelerators.
    pub npus: Vec<NpuInfo>,
    /// Recommended inference backend based on detected accelerators.
    pub recommended_backend: ComputeBackend,
}

/// CPU brand, core counts, and vector instruction support.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CpuInfo {
    /// Vendor/brand string reported by the OS.
    pub brand: String,
    /// Physical core count if detectable.
    pub physical_cores: Option<u32>,
    /// Logical hardware thread count.
    pub logical_cores: u32,
    /// Detected SIMD instruction set extensions.
    pub simd: SimdFeatures,
}

/// CPU SIMD feature flags relevant to local inference kernels.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SimdFeatures {
    /// x86 AVX2 support.
    pub avx2: bool,
    /// x86 AVX-512F support.
    pub avx512f: bool,
    /// x86 AMX tile support.
    pub amx: bool,
    /// ARM NEON / ASIMD support.
    pub neon: bool,
}

/// Host system RAM summary in bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MemoryInfo {
    /// Total installed physical RAM in bytes.
    pub total_bytes: u64,
    /// Available physical RAM in bytes at probe time.
    pub available_bytes: u64,
}

/// Recognized GPU hardware vendors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    /// NVIDIA Corporation.
    Nvidia,
    /// Advanced Micro Devices.
    Amd,
    /// Intel Corporation.
    Intel,
    /// Apple Silicon GPU.
    Apple,
    /// Other or unrecognized vendor.
    Other,
}

/// Static description of a detected GPU adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GpuInfo {
    /// Stable adapter index within the probe result.
    pub index: u32,
    /// Human-readable device name.
    pub name: String,
    /// Hardware vendor.
    pub vendor: GpuVendor,
    /// PCI vendor ID if available.
    pub pci_vendor_id: Option<u32>,
    /// PCI device ID if available.
    pub pci_device_id: Option<u32>,
    /// Dedicated video RAM in bytes.
    pub vram_total_bytes: u64,
    /// Shared system memory available to the adapter in bytes.
    pub shared_memory_bytes: u64,
    /// Compute capability (e.g. `"8.9"` for CUDA Ada Lovelace) when available.
    pub compute_capability: Option<String>,
    /// Driver version string if reported.
    pub driver_version: Option<String>,
    /// Whether ROCm/KFD compute nodes were detected for this adapter.
    pub rocm_available: bool,
    /// Whether this adapter is an integrated GPU.
    pub integrated: bool,
}

/// Detected Neural Processing Unit (e.g. Intel AI Boost / NPU).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NpuInfo {
    /// Human-readable accelerator name or device node name.
    pub name: String,
    /// Hardware vendor.
    pub vendor: GpuVendor,
    /// Device path or identifier if present.
    pub device_path: Option<String>,
}

/// Inference runtime backend chosen for local execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ComputeBackend {
    /// llama.cpp with NVIDIA CUDA.
    Cuda,
    /// OpenVINO Model Server (Intel Arc / NPU).
    Ovms,
    /// llama.cpp with Intel SYCL.
    Sycl,
    /// llama.cpp (or MLX) with Apple Metal.
    Metal,
    /// llama.cpp with AMD ROCm.
    Rocm,
    /// llama.cpp with Vulkan compute.
    Vulkan,
    /// CPU-only fallback.
    Cpu,
}

/// Live 1 Hz hardware telemetry sample emitted while clients are subscribed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HardwareTelemetry {
    /// Sample timestamp.
    pub ts: DateTime<Utc>,
    /// Overall host CPU utilization percentage (`0.0..=100.0`).
    pub cpu_utilization_pct: f32,
    /// Used physical RAM in bytes.
    pub ram_used_bytes: u64,
    /// Total physical RAM in bytes.
    pub ram_total_bytes: u64,
    /// Per-GPU live utilization and VRAM readings.
    pub gpus: Vec<GpuTelemetry>,
}

/// Live telemetry metrics for a single GPU adapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GpuTelemetry {
    /// Adapter index matching `GpuInfo::index`.
    pub index: u32,
    /// Adapter name.
    pub name: String,
    /// VRAM currently in use in bytes.
    pub vram_used_bytes: u64,
    /// Total or budgeted VRAM in bytes.
    pub vram_total_bytes: u64,
    /// GPU core utilization percentage if available.
    pub utilization_pct: Option<f32>,
    /// GPU temperature in degrees Celsius if available.
    pub temperature_c: Option<u32>,
}
