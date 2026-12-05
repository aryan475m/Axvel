//! Hardware discovery, cached snapshot access, backend selection, and live telemetry.

pub mod cpu;
#[cfg(target_os = "windows")]
pub mod dxgi;
#[cfg(target_os = "macos")]
pub mod metal;
pub mod nvml;
pub mod sysfs;
pub mod telemetry;
pub mod vulkan;

use std::sync::RwLock;

use axvel_protocol::hw::{ComputeBackend, GpuInfo, GpuVendor, HardwareSnapshot, NpuInfo};
use chrono::Utc;

pub use telemetry::{SystemTelemetrySampler, TelemetrySampler, TelemetryService, TelemetryStream};
pub use vulkan::{VulkanLoaderInfo, probe_vulkan_loader, probe_vulkan_loader_in};

/// Cached hardware snapshot provider (avoids re-probing on repeated RPC calls).
#[derive(Debug, Default)]
pub struct HardwareProbeCache {
    cached: RwLock<Option<HardwareSnapshot>>,
}

impl HardwareProbeCache {
    /// Create an empty hardware probe cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the cached [`HardwareSnapshot`], probing on first call.
    #[must_use]
    pub fn get_or_probe(&self) -> HardwareSnapshot {
        if let Ok(guard) = self.cached.read()
            && let Some(snapshot) = guard.as_ref()
        {
            return snapshot.clone();
        }
        self.refresh()
    }

    /// Force a fresh host hardware probe and update the cache.
    #[must_use]
    pub fn refresh(&self) -> HardwareSnapshot {
        let snapshot = probe_fresh();
        if let Ok(mut guard) = self.cached.write() {
            *guard = Some(snapshot.clone());
        }
        snapshot
    }
}

/// Perform an uncached hardware probe of CPU, RAM, GPUs, and NPUs on the current host.
#[must_use]
pub fn probe_fresh() -> HardwareSnapshot {
    let (cpu, memory) = cpu::probe_cpu_and_memory();
    let nvml_gpus = nvml::probe_nvml();

    #[cfg(target_os = "windows")]
    let (platform_gpus, npus) = (dxgi::probe_dxgi(), Vec::new());

    #[cfg(target_os = "linux")]
    let (platform_gpus, npus) =
        sysfs::probe_linux_sysfs(std::path::Path::new("/sys"), std::path::Path::new("/dev"));

    #[cfg(target_os = "macos")]
    let (platform_gpus, npus) = (metal::probe_metal(), Vec::new());

    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    let (platform_gpus, npus): (Vec<GpuInfo>, Vec<NpuInfo>) = (Vec::new(), Vec::new());

    let gpus = merge_gpus(nvml_gpus, platform_gpus);
    let recommended_backend = select_backend(std::env::consts::OS, &gpus, &npus);

    HardwareSnapshot {
        captured_at: Utc::now(),
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        cpu,
        memory,
        gpus,
        npus,
        recommended_backend,
    }
}

/// Merge NVML-detected NVIDIA GPUs with OS-enumerated adapters (DXGI / sysfs / Metal)
/// without duplicating NVIDIA devices.
#[must_use]
pub fn merge_gpus(nvml_gpus: Vec<GpuInfo>, platform_gpus: Vec<GpuInfo>) -> Vec<GpuInfo> {
    let mut merged = nvml_gpus;

    for mut plat in platform_gpus {
        if plat.vendor == GpuVendor::Nvidia
            && let Some(existing) = merged.iter_mut().find(|nv| {
                nv.vendor == GpuVendor::Nvidia
                    && (nv.pci_device_id == plat.pci_device_id
                        || nv.name.eq_ignore_ascii_case(&plat.name)
                        || plat.pci_device_id.is_none())
            })
        {
            if existing.shared_memory_bytes == 0 {
                existing.shared_memory_bytes = plat.shared_memory_bytes;
            }
            if existing.vram_total_bytes == 0 {
                existing.vram_total_bytes = plat.vram_total_bytes;
            }
            continue;
        }

        plat.index = u32::try_from(merged.len()).unwrap_or(u32::MAX);
        merged.push(plat);
    }

    for (i, gpu) in merged.iter_mut().enumerate() {
        gpu.index = u32::try_from(i).unwrap_or(u32::MAX);
    }
    merged
}

/// Select the preferred local compute backend per Blueprint §5:
/// - NVIDIA -> CUDA
/// - Intel Arc / NPU -> OVMS (preferred)
/// - Apple -> Metal
/// - AMD -> ROCm if detected, otherwise Vulkan
/// - Otherwise -> CPU
#[must_use]
pub fn select_backend(os: &str, gpus: &[GpuInfo], npus: &[NpuInfo]) -> ComputeBackend {
    if gpus.iter().any(|g| g.vendor == GpuVendor::Nvidia) {
        return ComputeBackend::Cuda;
    }

    if gpus.iter().any(|g| g.vendor == GpuVendor::Intel)
        || npus.iter().any(|n| n.vendor == GpuVendor::Intel)
    {
        return ComputeBackend::Ovms;
    }

    if os == "macos" || gpus.iter().any(|g| g.vendor == GpuVendor::Apple) {
        return ComputeBackend::Metal;
    }

    if let Some(amd) = gpus.iter().find(|g| g.vendor == GpuVendor::Amd) {
        return if amd.rocm_available {
            ComputeBackend::Rocm
        } else {
            ComputeBackend::Vulkan
        };
    }

    if !gpus.is_empty() {
        return ComputeBackend::Vulkan;
    }

    ComputeBackend::Cpu
}
