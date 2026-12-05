//! Dynamic NVIDIA Management Library (NVML) GPU probe & telemetry.

use axvel_protocol::hw::{GpuInfo, GpuTelemetry, GpuVendor};
use nvml_wrapper::Nvml;
use tracing::debug;

/// Probe NVIDIA GPUs via dynamically loaded NVML (`nvml.dll` / `libnvidia-ml.so`).
///
/// Returns an empty list gracefully when no NVIDIA driver/NVML library is present.
#[must_use]
pub fn probe_nvml() -> Vec<GpuInfo> {
    let Ok(nvml) = Nvml::init() else {
        debug!("NVML not available on this host");
        return Vec::new();
    };

    let driver_version = nvml.sys_driver_version().ok();
    let count = nvml.device_count().unwrap_or(0);
    let mut gpus = Vec::with_capacity(usize::try_from(count).unwrap_or(0));

    for idx in 0..count {
        let Ok(dev) = nvml.device_by_index(idx) else {
            continue;
        };
        let name = dev.name().unwrap_or_else(|_| format!("NVIDIA GPU #{idx}"));
        let mem = dev.memory_info().ok();
        let pci = dev.pci_info().ok();
        let cc = dev
            .cuda_compute_capability()
            .ok()
            .map(|c| format!("{}.{}", c.major, c.minor));

        gpus.push(GpuInfo {
            index: idx,
            name,
            vendor: GpuVendor::Nvidia,
            pci_vendor_id: Some(0x10DE),
            pci_device_id: pci.map(|p| p.pci_device_id >> 16),
            vram_total_bytes: mem.map_or(0, |m| m.total),
            shared_memory_bytes: 0,
            compute_capability: cc,
            driver_version: driver_version.clone(),
            rocm_available: false,
            integrated: false,
        });
    }

    gpus
}

/// Sample live GPU VRAM, utilization, and temperature via NVML if available.
#[must_use]
pub fn sample_nvml_telemetry() -> Vec<GpuTelemetry> {
    let Ok(nvml) = Nvml::init() else {
        return Vec::new();
    };

    let count = nvml.device_count().unwrap_or(0);
    let mut out = Vec::with_capacity(usize::try_from(count).unwrap_or(0));

    for idx in 0..count {
        let Ok(dev) = nvml.device_by_index(idx) else {
            continue;
        };
        let name = dev.name().unwrap_or_else(|_| format!("NVIDIA GPU #{idx}"));
        let mem = dev.memory_info().ok();
        let util = dev.utilization_rates().ok().map(|u| u.gpu as f32);
        let temp = dev
            .temperature(nvml_wrapper::enum_wrappers::device::TemperatureSensor::Gpu)
            .ok();

        out.push(GpuTelemetry {
            index: idx,
            name,
            vram_used_bytes: mem.as_ref().map_or(0, |m| m.used),
            vram_total_bytes: mem.as_ref().map_or(0, |m| m.total),
            utilization_pct: util,
            temperature_c: temp,
        });
    }

    out
}
