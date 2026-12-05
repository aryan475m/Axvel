//! CPU topology, memory, and SIMD capability detection (`sysinfo` + `std::arch`).

use axvel_protocol::hw::{CpuInfo, MemoryInfo, SimdFeatures};
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

/// Probe CPU brand, core counts, SIMD flags, and system RAM using `sysinfo`.
#[must_use]
pub fn probe_cpu_and_memory() -> (CpuInfo, MemoryInfo) {
    let physical_cores = System::physical_core_count()
        .ok()
        .and_then(|n| u32::try_from(n).ok());

    let Ok(sys) = System::new_with_specifics(
        RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::everything())
            .with_memory(MemoryRefreshKind::everything()),
    ) else {
        return (
            CpuInfo {
                brand: "Unknown CPU".to_owned(),
                physical_cores,
                logical_cores: 1,
                simd: detect_simd(),
            },
            MemoryInfo {
                total_bytes: 0,
                available_bytes: 0,
            },
        );
    };

    let cpus = sys.cpus();
    let brand = cpus
        .first()
        .map(|c| c.brand().trim().to_owned())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "Unknown CPU".to_owned());

    let logical_cores = u32::try_from(cpus.len()).unwrap_or(1).max(1);

    let cpu = CpuInfo {
        brand,
        physical_cores,
        logical_cores,
        simd: detect_simd(),
    };

    let memory = MemoryInfo {
        total_bytes: sys.total_memory(),
        available_bytes: sys.available_memory(),
    };

    (cpu, memory)
}

/// Detect SIMD instruction set extensions supported by the host CPU.
#[must_use]
pub fn detect_simd() -> SimdFeatures {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        SimdFeatures {
            avx2: std::arch::is_x86_feature_detected!("avx2"),
            avx512f: std::arch::is_x86_feature_detected!("avx512f"),
            // `std::arch::is_x86_feature_detected!("amx-tile")` is still nightly-only (`x86_amx_intrinsics`).
            amx: false,
            neon: false,
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        SimdFeatures {
            avx2: false,
            avx512f: false,
            amx: false,
            neon: std::arch::is_aarch64_feature_detected!("neon"),
        }
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")))]
    {
        SimdFeatures::default()
    }
}
