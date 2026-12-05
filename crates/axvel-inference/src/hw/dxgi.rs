//! Windows DXGI adapter enumeration & live local VRAM budget/usage probing.

#![allow(unsafe_code)]

use axvel_protocol::hw::{GpuInfo, GpuTelemetry, GpuVendor};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND,
    DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIFactory1,
};
use windows::core::Interface;

use crate::hw::sysfs::vendor_from_pci_id;

/// Probe hardware GPU adapters via Windows DXGI.
#[must_use]
pub fn probe_dxgi() -> Vec<GpuInfo> {
    // SAFETY: `CreateDXGIFactory1` initializes a COM `IDXGIFactory1` interface pointer
    // with no preconditions beyond standard Windows DXGI runtime availability.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };

    let mut gpus = Vec::new();
    let mut adapter_idx: u32 = 0;

    loop {
        // SAFETY: `factory` is a valid `IDXGIFactory1` COM object and `adapter_idx` is a
        // sequential enumeration index; `DXGI_ERROR_NOT_FOUND` terminates the loop.
        let adapter = match unsafe { factory.EnumAdapters1(adapter_idx) } {
            Ok(a) => a,
            Err(err) if err.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(_) => break,
        };
        adapter_idx += 1;

        // SAFETY: `adapter` is a valid `IDXGIAdapter1` returned by `EnumAdapters1`.
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };

        if (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0 {
            continue;
        }

        let name = utf16_cstr(&desc.Description);
        let vendor = vendor_from_pci_id(desc.VendorId);
        let dedicated_vram = u64::try_from(desc.DedicatedVideoMemory).unwrap_or(0);
        let shared_mem = u64::try_from(desc.SharedSystemMemory).unwrap_or(0);
        let integrated =
            dedicated_vram == 0 || (vendor == GpuVendor::Intel && shared_mem > dedicated_vram);

        gpus.push(GpuInfo {
            index: u32::try_from(gpus.len()).unwrap_or(u32::MAX),
            name,
            vendor,
            pci_vendor_id: Some(desc.VendorId),
            pci_device_id: Some(desc.DeviceId),
            vram_total_bytes: dedicated_vram,
            shared_memory_bytes: shared_mem,
            compute_capability: None,
            driver_version: None,
            rocm_available: false,
            integrated,
        });
    }

    gpus
}

/// Sample live local video memory usage via `IDXGIAdapter3::QueryVideoMemoryInfo`.
#[must_use]
pub fn sample_dxgi_telemetry() -> Vec<GpuTelemetry> {
    // SAFETY: `CreateDXGIFactory1` creates a valid `IDXGIFactory1` COM object.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    let mut adapter_idx: u32 = 0;

    loop {
        // SAFETY: `factory` is a valid `IDXGIFactory1` and `adapter_idx` enumerates adapters.
        let adapter = match unsafe { factory.EnumAdapters1(adapter_idx) } {
            Ok(a) => a,
            Err(_) => break,
        };
        adapter_idx += 1;

        // SAFETY: `adapter` is a valid `IDXGIAdapter1`.
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0 {
            continue;
        }

        let Ok(adapter3) = adapter.cast::<IDXGIAdapter3>() else {
            continue;
        };

        let mut mem_info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: `adapter3` is a valid `IDXGIAdapter3` and `mem_info` points to valid writable stack memory.
        let queried = unsafe {
            adapter3.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut mem_info)
        };
        if queried.is_err() {
            continue;
        }

        let total = if desc.DedicatedVideoMemory > 0 {
            u64::try_from(desc.DedicatedVideoMemory).unwrap_or(mem_info.Budget)
        } else {
            mem_info.Budget
        };

        out.push(GpuTelemetry {
            index: u32::try_from(out.len()).unwrap_or(u32::MAX),
            name: utf16_cstr(&desc.Description),
            vram_used_bytes: mem_info.CurrentUsage,
            vram_total_bytes: total,
            utilization_pct: None,
            temperature_c: None,
        });
    }

    out
}

fn utf16_cstr(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end]).trim().to_owned()
}
