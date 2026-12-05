use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axvel_inference::hw::sysfs::probe_linux_sysfs;
use axvel_inference::hw::telemetry::{SystemTelemetrySampler, TelemetrySampler, TelemetryService};
use axvel_inference::hw::{HardwareProbeCache, merge_gpus, probe_fresh, select_backend};
use axvel_protocol::hw::{ComputeBackend, GpuInfo, GpuVendor, HardwareTelemetry};
use chrono::Utc;
use tempfile::TempDir;

#[test]
fn host_probe_and_cache_return_valid_snapshot() {
    let snap = probe_fresh();
    assert!(!snap.os.is_empty());
    assert!(!snap.arch.is_empty());
    assert!(snap.cpu.logical_cores >= 1);
    assert!(snap.memory.total_bytes > 0);

    let cache = HardwareProbeCache::new();
    let first = cache.get_or_probe();
    let second = cache.get_or_probe();
    assert_eq!(first.captured_at, second.captured_at);
}

#[test]
fn sysfs_fixtures_and_backend_selection() {
    // 1. AMD GPU + ROCm KFD topology
    let dir = TempDir::new().expect("tempdir");
    let sys = dir.path().join("sys");
    let dev = dir.path().join("dev");

    let card0 = sys.join("class/drm/card0/device");
    std::fs::create_dir_all(&card0).expect("mkdir card0");
    std::fs::write(card0.join("vendor"), "0x1002\n").expect("vendor");
    std::fs::write(card0.join("device"), "0x744c\n").expect("device");
    std::fs::write(card0.join("mem_info_vram_total"), "25753026560\n").expect("vram");
    std::fs::write(card0.join("uevent"), "DRIVER=amdgpu\n").expect("uevent");

    let kfd_node = sys.join("class/kfd/kfd/topology/nodes/1");
    std::fs::create_dir_all(&kfd_node).expect("mkdir kfd");
    std::fs::write(
        kfd_node.join("properties"),
        "cpu_cores_count 0\nsimd_count 96\n",
    )
    .expect("kfd props");

    let (gpus, npus) = probe_linux_sysfs(&sys, &dev);
    assert_eq!(gpus.len(), 1);
    assert_eq!(gpus[0].vendor, GpuVendor::Amd);
    assert!(gpus[0].rocm_available);
    assert_eq!(gpus[0].vram_total_bytes, 25_753_026_560);
    assert_eq!(select_backend("linux", &gpus, &npus), ComputeBackend::Rocm);

    // 2. AMD GPU without ROCm falls back to Vulkan
    std::fs::remove_dir_all(sys.join("class/kfd")).expect("remove kfd");
    let (gpus_no_rocm, _) = probe_linux_sysfs(&sys, &dev);
    assert!(!gpus_no_rocm[0].rocm_available);
    assert_eq!(
        select_backend("linux", &gpus_no_rocm, &[]),
        ComputeBackend::Vulkan
    );

    // 3. Intel NPU via /sys/class/accel + /dev/accel selects OVMS
    let accel0 = sys.join("class/accel/accel0/device");
    std::fs::create_dir_all(&accel0).expect("mkdir accel");
    std::fs::write(accel0.join("vendor"), "0x8086\n").expect("intel vendor");
    std::fs::write(accel0.join("uevent"), "DRIVER=intel_vpu\n").expect("npu uevent");
    std::fs::create_dir_all(dev.join("accel")).expect("mkdir dev/accel");
    std::fs::write(dev.join("accel/accel0"), "").expect("dev node");

    let (_, npus_intel) = probe_linux_sysfs(&sys, &dev);
    assert_eq!(npus_intel.len(), 1);
    assert_eq!(npus_intel[0].vendor, GpuVendor::Intel);
    assert_eq!(
        select_backend("linux", &[], &npus_intel),
        ComputeBackend::Ovms
    );

    // 4. NVIDIA overrides everything via merge_gpus + select_backend
    let nv = vec![GpuInfo {
        index: 0,
        name: "NVIDIA GeForce RTX 4090".into(),
        vendor: GpuVendor::Nvidia,
        pci_vendor_id: Some(0x10DE),
        pci_device_id: Some(0x2684),
        vram_total_bytes: 24 * 1024 * 1024 * 1024,
        shared_memory_bytes: 0,
        compute_capability: Some("8.9".into()),
        driver_version: Some("560.35".into()),
        rocm_available: false,
        integrated: false,
    }];
    let plat = vec![GpuInfo {
        index: 0,
        name: "NVIDIA GeForce RTX 4090".into(),
        vendor: GpuVendor::Nvidia,
        pci_vendor_id: Some(0x10DE),
        pci_device_id: Some(0x2684),
        vram_total_bytes: 24 * 1024 * 1024 * 1024,
        shared_memory_bytes: 16 * 1024 * 1024 * 1024,
        compute_capability: None,
        driver_version: None,
        rocm_available: false,
        integrated: false,
    }];
    let merged = merge_gpus(nv, plat);
    assert_eq!(
        merged.len(),
        1,
        "NVML + platform NVIDIA GPU must deduplicate"
    );
    assert_eq!(merged[0].shared_memory_bytes, 16 * 1024 * 1024 * 1024);
    assert_eq!(
        select_backend("windows", &merged, &[]),
        ComputeBackend::Cuda
    );

    // 5. Apple / CPU fallback
    assert_eq!(select_backend("macos", &[], &[]), ComputeBackend::Metal);
    assert_eq!(select_backend("linux", &[], &[]), ComputeBackend::Cpu);
}

struct CountingSampler {
    calls: Arc<AtomicUsize>,
}

impl TelemetrySampler for CountingSampler {
    fn sample(&self) -> HardwareTelemetry {
        self.calls.fetch_add(1, Ordering::Relaxed);
        HardwareTelemetry {
            ts: Utc::now(),
            cpu_utilization_pct: 12.5,
            ram_used_bytes: 1024,
            ram_total_bytes: 4096,
            gpus: vec![],
        }
    }
}

#[tokio::test]
async fn telemetry_polls_only_while_subscribed() {
    let calls = Arc::new(AtomicUsize::new(0));
    let svc = TelemetryService::start(
        Arc::new(CountingSampler {
            calls: Arc::clone(&calls),
        }),
        Duration::from_millis(20),
    );

    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(
        calls.load(Ordering::Relaxed),
        0,
        "must not poll with zero subscribers"
    );

    let mut sub = svc.subscribe();
    assert_eq!(svc.subscriber_count(), 1);

    let s1 = tokio::time::timeout(Duration::from_secs(1), sub.recv())
        .await
        .expect("timeout")
        .expect("sample");
    assert_eq!(s1.ram_total_bytes, 4096);

    drop(sub);
    assert_eq!(svc.subscriber_count(), 0);
    tokio::time::sleep(Duration::from_millis(35)).await;
    let settled = calls.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        calls.load(Ordering::Relaxed),
        settled,
        "must pause polling after last subscriber drops"
    );
}

#[test]
fn live_system_telemetry_sampler_smoke() {
    let sampler = SystemTelemetrySampler::new();
    let sample = sampler.sample();
    assert!(sample.ram_total_bytes > 0);
}
