//! On-demand 1 Hz live hardware telemetry service (polls only while subscribers exist).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axvel_protocol::hw::{GpuTelemetry, HardwareTelemetry};
use chrono::Utc;
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};
use tokio::sync::{Notify, broadcast};

use crate::hw::nvml;

/// Abstraction over host telemetry sampling so tests can inject deterministic samplers.
pub trait TelemetrySampler: Send + Sync + 'static {
    /// Capture one hardware telemetry sample.
    fn sample(&self) -> HardwareTelemetry;
}

/// Live host telemetry sampler backed by `sysinfo`, NVML, and DXGI (on Windows).
pub struct SystemTelemetrySampler {
    sys: std::sync::Mutex<Option<System>>,
}

impl Default for SystemTelemetrySampler {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemTelemetrySampler {
    /// Construct a new host telemetry sampler.
    #[must_use]
    pub fn new() -> Self {
        let sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::everything())
                .with_memory(MemoryRefreshKind::everything()),
        )
        .ok();
        Self {
            sys: std::sync::Mutex::new(sys),
        }
    }
}

impl TelemetrySampler for SystemTelemetrySampler {
    fn sample(&self) -> HardwareTelemetry {
        let (cpu_pct, ram_used, ram_total) = match self.sys.lock() {
            Ok(mut guard) => match guard.as_mut() {
                Some(sys) => {
                    sys.refresh_cpu_usage();
                    sys.refresh_memory();
                    (
                        sys.global_cpu_usage(),
                        sys.used_memory(),
                        sys.total_memory(),
                    )
                }
                None => (0.0, 0, 0),
            },
            Err(_) => (0.0, 0, 0),
        };

        let gpus = sample_gpus();

        HardwareTelemetry {
            ts: Utc::now(),
            cpu_utilization_pct: cpu_pct,
            ram_used_bytes: ram_used,
            ram_total_bytes: ram_total,
            gpus,
        }
    }
}

fn sample_gpus() -> Vec<GpuTelemetry> {
    let nvml_gpus = nvml::sample_nvml_telemetry();
    if !nvml_gpus.is_empty() {
        return nvml_gpus;
    }

    #[cfg(target_os = "windows")]
    {
        crate::hw::dxgi::sample_dxgi_telemetry()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// Active subscription handle to [`TelemetryService`].
///
/// Dropping all [`TelemetryStream`] handles automatically pauses background sampling.
pub struct TelemetryStream {
    rx: broadcast::Receiver<HardwareTelemetry>,
    subscribers: Arc<AtomicUsize>,
}

impl TelemetryStream {
    /// Wait for the next telemetry sample.
    pub async fn recv(&mut self) -> Option<HardwareTelemetry> {
        loop {
            match self.rx.recv().await {
                Ok(sample) => return Some(sample),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

impl Drop for TelemetryStream {
    fn drop(&mut self) {
        self.subscribers.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Background telemetry service that samples only while `subscriber_count() > 0`.
pub struct TelemetryService {
    tx: broadcast::Sender<HardwareTelemetry>,
    subscribers: Arc<AtomicUsize>,
    wake: Arc<Notify>,
}

impl TelemetryService {
    /// Start a telemetry service with `sampler` and polling `interval` (typically 1 s).
    #[must_use]
    pub fn start(sampler: Arc<dyn TelemetrySampler>, interval: Duration) -> Self {
        let (tx, _) = broadcast::channel(64);
        let subscribers = Arc::new(AtomicUsize::new(0));
        let wake = Arc::new(Notify::new());

        let bg_tx = tx.clone();
        let bg_subs = Arc::clone(&subscribers);
        let bg_wake = Arc::clone(&wake);

        tokio::spawn(async move {
            loop {
                if bg_subs.load(Ordering::Acquire) == 0 {
                    bg_wake.notified().await;
                    continue;
                }

                let sample = sampler.sample();
                let _ = bg_tx.send(sample);

                tokio::time::sleep(interval).await;
            }
        });

        Self {
            tx,
            subscribers,
            wake,
        }
    }

    /// Subscribe to live hardware telemetry updates.
    #[must_use]
    pub fn subscribe(&self) -> TelemetryStream {
        let prev = self.subscribers.fetch_add(1, Ordering::AcqRel);
        if prev == 0 {
            self.wake.notify_one();
        }
        TelemetryStream {
            rx: self.tx.subscribe(),
            subscribers: Arc::clone(&self.subscribers),
        }
    }

    /// Number of currently active telemetry subscribers.
    #[must_use]
    pub fn subscriber_count(&self) -> usize {
        self.subscribers.load(Ordering::Acquire)
    }
}
