//! macOS Metal GPU probe using `objc2-metal`.

use axvel_protocol::hw::{GpuInfo, GpuVendor};
use objc2_metal::{MTLCreateSystemDefaultDevice, MTLDevice};

/// Probe the default Metal GPU device on macOS.
#[must_use]
pub fn probe_metal() -> Vec<GpuInfo> {
    let Some(device) = MTLCreateSystemDefaultDevice() else {
        return Vec::new();
    };

    let name = device.name().to_string();
    let working_set = device.recommendedMaxWorkingSetSize();
    let unified = device.hasUnifiedMemory();

    vec![GpuInfo {
        index: 0,
        name,
        vendor: GpuVendor::Apple,
        pci_vendor_id: Some(0x106B),
        pci_device_id: None,
        vram_total_bytes: working_set,
        shared_memory_bytes: if unified { working_set } else { 0 },
        compute_capability: None,
        driver_version: None,
        rocm_available: false,
        integrated: unified,
    }]
}
