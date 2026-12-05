//! Linux sysfs DRM, ROCm KFD, and `/dev/accel` NPU probe.
//!
//! Compiled on all platforms so fixture-based tests run on Windows, macOS, and Linux.

use std::fs;
use std::path::Path;

use axvel_protocol::hw::{GpuInfo, GpuVendor, NpuInfo};

/// Probe GPUs and NPUs from a sysfs root (typically `/sys`) and dev root (typically `/dev`).
#[must_use]
pub fn probe_linux_sysfs(sys_root: &Path, dev_root: &Path) -> (Vec<GpuInfo>, Vec<NpuInfo>) {
    let rocm_available = detect_rocm_kfd(sys_root);
    let gpus = probe_drm_cards(sys_root, rocm_available);
    let npus = probe_accel_npus(sys_root, dev_root);
    (gpus, npus)
}

fn detect_rocm_kfd(sys_root: &Path) -> bool {
    let nodes_dir = sys_root.join("class/kfd/kfd/topology/nodes");
    let Ok(entries) = fs::read_dir(nodes_dir) else {
        return false;
    };

    for entry in entries.flatten() {
        let props_path = entry.path().join("properties");
        let Ok(props) = fs::read_to_string(props_path) else {
            continue;
        };
        // KFD exposes CPU nodes (simd_count == 0) alongside GPU nodes (simd_count > 0).
        let has_simd = props.lines().any(|line| {
            line.strip_prefix("simd_count")
                .and_then(|rest| rest.trim().parse::<u64>().ok())
                .is_some_and(|n| n > 0)
        });
        if has_simd {
            return true;
        }
    }
    false
}

fn probe_drm_cards(sys_root: &Path, rocm_available: bool) -> Vec<GpuInfo> {
    let drm_dir = sys_root.join("class/drm");
    let Ok(entries) = fs::read_dir(drm_dir) else {
        return Vec::new();
    };

    let mut card_paths: Vec<_> = entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            s.starts_with("card") && !s.contains('-') && s[4..].chars().all(|c| c.is_ascii_digit())
        })
        .map(|e| e.path())
        .collect();
    card_paths.sort();

    let mut gpus = Vec::new();
    for (idx, card_path) in card_paths.into_iter().enumerate() {
        let device_dir = card_path.join("device");
        if !device_dir.exists() {
            continue;
        }

        let pci_vendor_id = read_hex_u32(&device_dir.join("vendor"));
        let pci_device_id = read_hex_u32(&device_dir.join("device"));
        let vendor = pci_vendor_id.map_or(GpuVendor::Other, vendor_from_pci_id);

        let vram_total_bytes = read_u64(&device_dir.join("mem_info_vram_total"))
            .or_else(|| read_u64(&device_dir.join("local_memory_total")))
            .unwrap_or(0);
        let shared_memory_bytes = read_u64(&device_dir.join("mem_info_gtt_total")).unwrap_or(0);

        let name = read_trimmed(&device_dir.join("product_name"))
            .or_else(|| read_uevent_prop(&device_dir.join("uevent"), "PCI_ID"))
            .unwrap_or_else(|| default_gpu_name(vendor, pci_device_id));

        let driver_version = read_uevent_prop(&device_dir.join("uevent"), "DRIVER");

        gpus.push(GpuInfo {
            index: u32::try_from(idx).unwrap_or(u32::MAX),
            name,
            vendor,
            pci_vendor_id,
            pci_device_id,
            vram_total_bytes,
            shared_memory_bytes,
            compute_capability: None,
            driver_version,
            rocm_available: vendor == GpuVendor::Amd && rocm_available,
            integrated: vram_total_bytes == 0,
        });
    }

    gpus
}

fn probe_accel_npus(sys_root: &Path, dev_root: &Path) -> Vec<NpuInfo> {
    let mut npus = Vec::new();
    let accel_class = sys_root.join("class/accel");

    if let Ok(entries) = fs::read_dir(&accel_class) {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();

        for path in paths {
            let Some(dev_name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let device_dir = path.join("device");
            let pci_vendor_id = read_hex_u32(&device_dir.join("vendor"));
            let vendor = pci_vendor_id.map_or(GpuVendor::Intel, vendor_from_pci_id);
            let driver = read_uevent_prop(&device_dir.join("uevent"), "DRIVER");
            let name = read_trimmed(&device_dir.join("product_name"))
                .or(driver)
                .unwrap_or_else(|| format!("NPU ({dev_name})"));
            let dev_node = dev_root.join("accel").join(&dev_name);

            npus.push(NpuInfo {
                name,
                vendor,
                device_path: Some(dev_node.display().to_string()),
            });
        }
    } else if let Ok(entries) = fs::read_dir(dev_root.join("accel")) {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let name = path
                .file_name()
                .map_or_else(|| "accel".to_owned(), |n| n.to_string_lossy().into_owned());
            npus.push(NpuInfo {
                name: format!("Intel NPU ({name})"),
                vendor: GpuVendor::Intel,
                device_path: Some(path.display().to_string()),
            });
        }
    }

    npus
}

/// Map a PCI vendor ID to [`GpuVendor`].
#[must_use]
pub const fn vendor_from_pci_id(vendor_id: u32) -> GpuVendor {
    match vendor_id {
        0x10DE => GpuVendor::Nvidia,
        0x1002 => GpuVendor::Amd,
        0x8086 => GpuVendor::Intel,
        0x106B => GpuVendor::Apple,
        _ => GpuVendor::Other,
    }
}

fn default_gpu_name(vendor: GpuVendor, device_id: Option<u32>) -> String {
    let prefix = match vendor {
        GpuVendor::Nvidia => "NVIDIA GPU",
        GpuVendor::Amd => "AMD Radeon GPU",
        GpuVendor::Intel => "Intel Graphics",
        GpuVendor::Apple => "Apple GPU",
        GpuVendor::Other => "PCI GPU",
    };
    match device_id {
        Some(id) => format!("{prefix} (0x{id:04x})"),
        None => prefix.to_owned(),
    }
}

fn read_trimmed(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn read_u64(path: &Path) -> Option<u64> {
    read_trimmed(path)?.parse().ok()
}

fn read_hex_u32(path: &Path) -> Option<u32> {
    let s = read_trimmed(path)?;
    let hex = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(&s);
    u32::from_str_radix(hex, 16).ok()
}

fn read_uevent_prop(path: &Path, key: &str) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    for line in content.lines() {
        if let Some(val) = line.strip_prefix(&format!("{key}=")) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}
