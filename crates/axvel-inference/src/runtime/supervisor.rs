//! Managed sidecar supervisor with dynamic ports, health checks, ring-buffered logs,
//! Job Object cleanup, and bounded exponential-backoff restart support.

use std::collections::VecDeque;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::runtime::adapter::{
    RuntimeKind, RuntimeLaunchSpec, build_launch_args, health_endpoint_url,
};
use crate::runtime::error::RuntimeError;
use crate::runtime::probe::{
    KvResolution, RuntimeCapabilities, probe_binary_capabilities, resolve_kv_fallback,
};
use crate::runtime::process_group::ProcessGuard;

/// Lifecycle state of a supervised runtime sidecar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeState {
    /// Not started.
    Stopped,
    /// Child spawned, waiting for `/health`.
    Starting,
    /// Passed health check and ready to serve inference.
    Ready {
        /// Base URL (`http://host:port`).
        base_url: String,
    },
    /// Failed or exited unexpectedly.
    Failed {
        /// Reason string.
        reason: String,
    },
}

/// Bounded ring buffer capturing stdout/stderr lines from a sidecar.
#[derive(Debug, Clone)]
pub struct LogRingBuffer {
    max_lines: usize,
    lines: VecDeque<String>,
}

impl LogRingBuffer {
    /// Create a ring buffer retaining at most `max_lines`.
    #[must_use]
    pub fn new(max_lines: usize) -> Self {
        Self {
            max_lines: max_lines.max(1),
            lines: VecDeque::with_capacity(max_lines.min(1024)),
        }
    }

    /// Push a log line, evicting the oldest line if full.
    pub fn push(&mut self, line: String) {
        if self.lines.len() >= self.max_lines {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    /// Snapshot all retained log lines in chronological order.
    #[must_use]
    pub fn snapshot(&self) -> Vec<String> {
        self.lines.iter().cloned().collect()
    }
}

/// Policy governing restarts on unexpected sidecar exits.
#[derive(Debug, Clone, Copy)]
pub struct RestartPolicy {
    /// Maximum automatic restarts before transitioning to `Failed`.
    pub max_restarts: u32,
    /// Initial backoff delay before the first restart.
    pub initial_backoff: Duration,
    /// Ceiling for exponential backoff.
    pub max_backoff: Duration,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            max_restarts: 3,
            initial_backoff: Duration::from_millis(250),
            max_backoff: Duration::from_secs(8),
        }
    }
}

impl RestartPolicy {
    /// Compute the exponential backoff delay for zero-based attempt `attempt`.
    #[must_use]
    pub fn backoff_for(&self, attempt: u32) -> Duration {
        let factor = 1_u32.checked_shl(attempt.min(10)).unwrap_or(u32::MAX);
        self.initial_backoff
            .saturating_mul(factor)
            .min(self.max_backoff)
    }
}

/// Bind `127.0.0.1:0` briefly to allocate an unused ephemeral TCP port.
pub fn allocate_ephemeral_port() -> Result<u16, RuntimeError> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

struct RunningSidecar {
    child: Child,
    guard: ProcessGuard,
    spec: RuntimeLaunchSpec,
    kv_resolution: KvResolution,
}

/// Supervisor managing a local inference sidecar process.
pub struct RuntimeSupervisor {
    state: Arc<Mutex<RuntimeState>>,
    logs: Arc<Mutex<LogRingBuffer>>,
    running: Option<RunningSidecar>,
    last_spec: Option<RuntimeLaunchSpec>,
    log_tx: Option<mpsc::UnboundedSender<(String, String)>>,
    client: reqwest::Client,
    health_timeout: Duration,
    restart_policy: RestartPolicy,
}

impl Default for RuntimeSupervisor {
    fn default() -> Self {
        Self::new(500)
    }
}

impl RuntimeSupervisor {
    /// Create a new runtime supervisor retaining up to `max_log_lines`.
    #[must_use]
    pub fn new(max_log_lines: usize) -> Self {
        Self {
            state: Arc::new(Mutex::new(RuntimeState::Stopped)),
            logs: Arc::new(Mutex::new(LogRingBuffer::new(max_log_lines))),
            running: None,
            last_spec: None,
            log_tx: None,
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            health_timeout: Duration::from_secs(30),
            restart_policy: RestartPolicy::default(),
        }
    }

    /// Attach a channel sink receiving `(runtime_id, line)` for every captured log line.
    #[must_use]
    pub fn with_log_sink(mut self, log_tx: mpsc::UnboundedSender<(String, String)>) -> Self {
        self.log_tx = Some(log_tx);
        self
    }

    /// Override the startup health-check timeout.
    #[must_use]
    pub fn with_health_timeout(mut self, timeout: Duration) -> Self {
        self.health_timeout = timeout;
        self
    }

    /// Override the restart backoff policy.
    #[must_use]
    pub fn with_restart_policy(mut self, policy: RestartPolicy) -> Self {
        self.restart_policy = policy;
        self
    }

    /// Current runtime lifecycle state.
    #[must_use]
    pub fn state(&self) -> RuntimeState {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or(RuntimeState::Stopped)
    }

    /// Snapshot captured stdout/stderr lines.
    #[must_use]
    pub fn logs(&self) -> Vec<String> {
        self.logs.lock().map(|g| g.snapshot()).unwrap_or_default()
    }

    /// Effective KV resolution of the currently running sidecar, if started.
    #[must_use]
    pub fn kv_resolution(&self) -> Option<&KvResolution> {
        self.running.as_ref().map(|r| &r.kv_resolution)
    }

    /// Bound port of the currently running sidecar, if started.
    #[must_use]
    pub fn port(&self) -> Option<u16> {
        self.running.as_ref().map(|r| r.spec.port)
    }

    /// Launch spec of the currently running sidecar, if started.
    #[must_use]
    pub fn active_spec(&self) -> Option<&RuntimeLaunchSpec> {
        self.running.as_ref().map(|r| &r.spec)
    }

    /// Most recent launch spec configured on this supervisor (even if currently stopped).
    #[must_use]
    pub fn last_spec(&self) -> Option<&RuntimeLaunchSpec> {
        self.last_spec.as_ref()
    }

    /// Start the sidecar using automatic `--help` capability probing for `LlamaServer`,
    /// or `start_with_args` for custom processes.
    pub async fn start(&mut self, mut spec: RuntimeLaunchSpec) -> Result<String, RuntimeError> {
        if spec.port == 0 {
            spec.port = allocate_ephemeral_port()?;
        }

        let caps = match spec.kind {
            RuntimeKind::LlamaServer => probe_binary_capabilities(&spec.binary_path)
                .await
                .unwrap_or_default(),
            RuntimeKind::Ovms => RuntimeCapabilities::default(),
        };
        let kv_res = resolve_kv_fallback(&spec.kv_profile, &caps);
        if let Some(reason) = &kv_res.fallback_reason {
            warn!("KV cache profile adjusted for {}: {reason}", spec.id);
        }

        let args = build_launch_args(&spec, &kv_res);
        self.spawn_and_wait(spec, args, kv_res).await
    }

    /// Start a sidecar with explicit CLI arguments and health endpoint URL (useful for tests
    /// or "bring your own binary" wrappers).
    pub async fn start_with_explicit_args(
        &mut self,
        mut spec: RuntimeLaunchSpec,
        args: Vec<String>,
    ) -> Result<String, RuntimeError> {
        if spec.port == 0 {
            spec.port = allocate_ephemeral_port()?;
        }
        let kv_res = KvResolution {
            effective: spec.kv_profile.clone(),
            flash_attn: false,
            fallback_reason: None,
        };
        self.spawn_and_wait(spec, args, kv_res).await
    }

    async fn spawn_and_wait(
        &mut self,
        spec: RuntimeLaunchSpec,
        args: Vec<String>,
        kv_resolution: KvResolution,
    ) -> Result<String, RuntimeError> {
        self.stop().await;
        self.last_spec = Some(spec.clone());

        let mut attempt: u32 = 0;
        loop {
            match self
                .try_spawn_once(&spec, &args, kv_resolution.clone())
                .await
            {
                Ok(base_url) => return Ok(base_url),
                Err(err) => {
                    if attempt >= self.restart_policy.max_restarts {
                        if let Ok(mut st) = self.state.lock() {
                            *st = RuntimeState::Failed {
                                reason: err.to_string(),
                            };
                        }
                        return Err(err);
                    }
                    let delay = self.restart_policy.backoff_for(attempt);
                    attempt += 1;
                    warn!(
                        "runtime {} failed startup attempt {attempt}: {err}; retrying in {:?}",
                        spec.id, delay
                    );
                    tokio::time::sleep(delay).await;
                }
            }
        }
    }

    async fn try_spawn_once(
        &mut self,
        spec: &RuntimeLaunchSpec,
        args: &[String],
        kv_resolution: KvResolution,
    ) -> Result<String, RuntimeError> {
        if let Ok(mut st) = self.state.lock() {
            *st = RuntimeState::Starting;
        }

        let mut cmd = Command::new(&spec.binary_path);
        cmd.args(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);

        #[cfg(unix)]
        {
            cmd.process_group(0);
        }

        let mut child = cmd.spawn()?;
        let guard = ProcessGuard::attach(&child)?;

        if let Some(stdout) = child.stdout.take() {
            spawn_log_reader(
                stdout,
                Arc::clone(&self.logs),
                "stdout",
                spec.id.clone(),
                self.log_tx.clone(),
            );
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_log_reader(
                stderr,
                Arc::clone(&self.logs),
                "stderr",
                spec.id.clone(),
                self.log_tx.clone(),
            );
        }

        let health_url = health_endpoint_url(spec.kind, &spec.host, spec.port);
        let deadline = Instant::now() + self.health_timeout;

        loop {
            if let Some(status) = child.try_wait()? {
                return Err(RuntimeError::ExitedEarly {
                    status: status.to_string(),
                });
            }

            if let Ok(resp) = self.client.get(&health_url).send().await
                && resp.status().is_success()
            {
                let base_url = format!("http://{}:{}", spec.host, spec.port);
                if let Ok(mut st) = self.state.lock() {
                    *st = RuntimeState::Ready {
                        base_url: base_url.clone(),
                    };
                }
                info!("runtime {} ready at {base_url}", spec.id);
                self.running = Some(RunningSidecar {
                    child,
                    guard,
                    spec: spec.clone(),
                    kv_resolution,
                });
                return Ok(base_url);
            }

            if Instant::now() >= deadline {
                let mut guard_mut = guard;
                guard_mut.terminate();
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(RuntimeError::HealthTimeout {
                    timeout_ms: u64::try_from(self.health_timeout.as_millis()).unwrap_or(u64::MAX),
                });
            }

            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Gracefully terminate the running sidecar if any.
    pub async fn stop(&mut self) {
        if let Some(mut sidecar) = self.running.take() {
            sidecar.guard.terminate();
            if let Err(err) = sidecar.child.kill().await {
                debug!("sidecar kill returned: {err}");
            }
            let _ = sidecar.child.wait().await;
        }
        if let Ok(mut st) = self.state.lock() {
            *st = RuntimeState::Stopped;
        }
    }
}

fn spawn_log_reader<R>(
    reader: R,
    logs: Arc<Mutex<LogRingBuffer>>,
    stream_name: &'static str,
    runtime_id: String,
    log_tx: Option<mpsc::UnboundedSender<(String, String)>>,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let formatted = format!("[{stream_name}] {line}");
            if let Ok(mut buf) = logs.lock() {
                buf.push(formatted.clone());
            }
            if let Some(ref tx) = log_tx {
                let _ = tx.send((runtime_id.clone(), formatted));
            }
        }
    });
}
