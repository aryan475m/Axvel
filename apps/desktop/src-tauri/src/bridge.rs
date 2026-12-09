//! Thin IPC client bridge connecting the Tauri shell to `axveld` (attach, spawn,
//! or in-process fallback) and relaying `EventBus` notifications.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use axvel_agent::{ApprovePolicy, PolicyConfig};
use axvel_core::{AxvelConfig, AxvelPaths};
use axvel_daemon::{DaemonOptions, DaemonService};
use axvel_inference::providers::{
    EndpointConfig, EndpointKind, MemorySecretStore, OpenAiCompatConfig, OpenAiCompatProvider,
    ProviderCaps, ProviderRouter, RoutingPolicy, SecretStore,
};
use axvel_ipc::{AuthToken, IpcClient, IpcEndpoint, IpcError, read_token};
use axvel_protocol::events::EventEnvelope;
use axvel_protocol::methods::{
    ClientKind, DaemonPing, DaemonPingResult, EmptyParams, EventsSubscribe, EventsSubscribeParams,
};
use serde::Serialize;
use serde_json::Value;
use tauri::async_runtime::JoinHandle;
use tokio::sync::{Mutex as AsyncMutex, Notify, RwLock, broadcast, mpsc, watch};
use tracing::{debug, info, warn};
use ulid::Ulid;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Connection snapshot exposed to the desktop frontend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectionStatusDto {
    /// Whether an authenticated `IpcClient` is connected.
    pub connected: bool,
    /// Connection mode (`"attached"`, `"spawned"`, `"embedded"`, `"remote"`, `"disconnected"`).
    pub mode: String,
    /// Active target kind (`"local"` or `"remote"`).
    pub target_kind: String,
    /// Connection lifecycle state (`"connected"`, `"reconnecting"`, `"disconnected"`, `"auth_failed"`).
    pub connection_state: String,
    /// Active remote profile ID when `target_kind == "remote"`.
    pub profile_id: Option<String>,
    /// Active remote profile name when `target_kind == "remote"`.
    pub profile_name: Option<String>,
    /// Active remote WebSocket URL when `target_kind == "remote"`.
    pub url: Option<String>,
    /// Socket/pipe/WebSocket endpoint display name.
    pub endpoint: Option<String>,
    /// Daemon version from `daemon.hello`.
    pub daemon_version: Option<String>,
    /// Host OS reported by `daemon.ping`.
    pub host_os: Option<String>,
    /// Measured `daemon.ping` round-trip latency in milliseconds.
    pub latency_ms: Option<u64>,
    /// Daemon capability flags from `daemon.hello`.
    pub capabilities: Vec<String>,
    /// Last connection error if disconnected.
    pub error: Option<String>,
}

impl Default for ConnectionStatusDto {
    fn default() -> Self {
        Self {
            connected: false,
            mode: "disconnected".to_owned(),
            target_kind: "local".to_owned(),
            connection_state: "disconnected".to_owned(),
            profile_id: None,
            profile_name: None,
            url: None,
            endpoint: None,
            daemon_version: None,
            host_os: None,
            latency_ms: None,
            capabilities: Vec::new(),
            error: None,
        }
    }
}

/// Result of testing a remote WebSocket daemon connection (`daemon_test_connection`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DaemonTestResult {
    /// Whether handshake + `daemon.ping` succeeded within 5 seconds.
    pub ok: bool,
    /// Remote daemon version.
    pub daemon_version: Option<String>,
    /// Remote host OS (`std::env::consts::OS`).
    pub host_os: Option<String>,
    /// Remote host CPU architecture (`std::env::consts::ARCH`).
    pub host_arch: Option<String>,
    /// Remote daemon uptime in seconds.
    pub uptime_secs: Option<u64>,
    /// Measured `daemon.ping` round-trip latency in milliseconds.
    pub latency_ms: Option<u64>,
    /// Actionable failure message when `ok == false`.
    pub error: Option<String>,
}

struct EmbeddedHandle {
    service: Arc<DaemonService>,
    server_task: JoinHandle<()>,
}

impl EmbeddedHandle {
    async fn shutdown(self) {
        self.service.shutdown().await;
        let _ = self.server_task.await;
    }
}

#[derive(Clone, Default)]
enum ConnectTarget {
    #[default]
    Default,
    Embedded {
        root: PathBuf,
    },
    Fixed {
        endpoint: IpcEndpoint,
        token: AuthToken,
    },
    Remote {
        profile_id: String,
        profile_name: String,
        url: String,
        token: AuthToken,
    },
}

impl ConnectTarget {
    fn target_kind(&self) -> &'static str {
        match self {
            Self::Remote { .. } => "remote",
            Self::Default | Self::Embedded { .. } | Self::Fixed { .. } => "local",
        }
    }

    fn remote_meta(&self) -> (Option<String>, Option<String>, Option<String>) {
        match self {
            Self::Remote {
                profile_id,
                profile_name,
                url,
                ..
            } => (
                Some(profile_id.clone()),
                Some(profile_name.clone()),
                Some(url.clone()),
            ),
            Self::Default | Self::Embedded { .. } | Self::Fixed { .. } => (None, None, None),
        }
    }
}

#[derive(Default)]
struct BridgeState {
    client: Option<IpcClient>,
    status: ConnectionStatusDto,
    relay_task: Option<JoinHandle<()>>,
    embedded: Option<EmbeddedHandle>,
    generation: u64,
    target: ConnectTarget,
}

/// Thread-safe bridge managing the `axveld` IPC connection and event relay.
#[derive(Clone)]
pub struct DaemonBridge {
    inner: Arc<RwLock<BridgeState>>,
    connect_lock: Arc<AsyncMutex<()>>,
    event_tx: broadcast::Sender<EventEnvelope>,
    status_tx: watch::Sender<ConnectionStatusDto>,
    daemon_changed_tx: broadcast::Sender<ConnectionStatusDto>,
    last_seq: Arc<AtomicU64>,
    watchdog_wake: Arc<Notify>,
    shutdown_flag: Arc<AtomicBool>,
    watchdog_task: Arc<StdMutex<Option<JoinHandle<()>>>>,
}

impl Default for DaemonBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl DaemonBridge {
    /// Create a disconnected [`DaemonBridge`].
    #[must_use]
    pub fn new() -> Self {
        let (event_tx, _) = broadcast::channel(1024);
        let (status_tx, _) = watch::channel(ConnectionStatusDto::default());
        let (daemon_changed_tx, _) = broadcast::channel(32);
        Self {
            inner: Arc::new(RwLock::new(BridgeState::default())),
            connect_lock: Arc::new(AsyncMutex::new(())),
            event_tx,
            status_tx,
            daemon_changed_tx,
            last_seq: Arc::new(AtomicU64::new(0)),
            watchdog_wake: Arc::new(Notify::new()),
            shutdown_flag: Arc::new(AtomicBool::new(false)),
            watchdog_task: Arc::new(StdMutex::new(None)),
        }
    }

    /// Return the current connection status snapshot.
    pub async fn status(&self) -> ConnectionStatusDto {
        self.inner.read().await.status.clone()
    }

    /// Return the highest event `seq` observed by the bridge.
    #[must_use]
    pub fn last_seq(&self) -> u64 {
        self.last_seq.load(Ordering::SeqCst)
    }

    /// Subscribe to connection status transitions for frontend notifications.
    #[must_use]
    pub fn subscribe_status(&self) -> watch::Receiver<ConnectionStatusDto> {
        self.status_tx.subscribe()
    }

    /// Subscribe to relayed daemon [`EventEnvelope`] notifications.
    #[must_use]
    pub fn subscribe_events_rx(&self) -> broadcast::Receiver<EventEnvelope> {
        self.event_tx.subscribe()
    }

    /// Subscribe to `daemon.changed` target-switch broadcasts.
    #[must_use]
    pub fn subscribe_daemon_changed(&self) -> broadcast::Receiver<ConnectionStatusDto> {
        self.daemon_changed_tx.subscribe()
    }

    /// Connect to a running `axveld`, spawn `axveld` if available, or fall back to an
    /// in-process `DaemonService` wired over `axvel-ipc` (or reconnect using the configured target).
    pub async fn connect_or_reconnect(&self) -> Result<ConnectionStatusDto, String> {
        let _lock = self.connect_lock.lock().await;
        self.reconnect_locked().await
    }

    /// Switch the active target to an authenticated remote WebSocket daemon profile.
    pub async fn switch_to_remote(
        &self,
        profile_id: String,
        profile_name: String,
        url: String,
        token: AuthToken,
    ) -> Result<ConnectionStatusDto, String> {
        let _lock = self.connect_lock.lock().await;
        self.last_seq.store(0, Ordering::SeqCst);
        {
            let mut guard = self.inner.write().await;
            guard.target = ConnectTarget::Remote {
                profile_id,
                profile_name,
                url,
                token,
            };
        }
        let res = self.reconnect_locked().await;
        let snapshot = self.inner.read().await.status.clone();
        let _ = self.daemon_changed_tx.send(snapshot);
        self.watchdog_wake.notify_one();
        res
    }

    /// Switch the active target back to the local embedded/attached daemon.
    pub async fn switch_to_local(&self) -> Result<ConnectionStatusDto, String> {
        self.switch_target_locked(ConnectTarget::Default).await
    }

    #[cfg(test)]
    async fn switch_to_local_embedded(&self, root: &Path) -> Result<ConnectionStatusDto, String> {
        self.switch_target_locked(ConnectTarget::Embedded {
            root: root.to_path_buf(),
        })
        .await
    }

    async fn switch_target_locked(
        &self,
        target: ConnectTarget,
    ) -> Result<ConnectionStatusDto, String> {
        let _lock = self.connect_lock.lock().await;
        self.last_seq.store(0, Ordering::SeqCst);
        {
            let mut guard = self.inner.write().await;
            guard.target = target;
        }
        let res = self.reconnect_locked().await;
        let snapshot = self.inner.read().await.status.clone();
        let _ = self.daemon_changed_tx.send(snapshot);
        self.watchdog_wake.notify_one();
        res
    }

    /// Verify WebSocket handshake + `daemon.ping` within 5 seconds without mutating active bridge state.
    pub async fn test_connection(url: &str, token: &AuthToken) -> DaemonTestResult {
        let fut = async {
            let (client, _rx) = IpcClient::connect_ws(url, token, ClientKind::Desktop)
                .await
                .map_err(format_ws_error)?;
            let started = Instant::now();
            let ping = client
                .call::<DaemonPing>(EmptyParams {})
                .await
                .map_err(|err| format!("daemon.ping failed: {err}"))?;
            let latency_ms = started.elapsed().as_millis() as u64;
            Ok::<_, String>((ping, latency_ms))
        };

        match tokio::time::timeout(Duration::from_secs(5), fut).await {
            Ok(Ok((ping, latency_ms))) => DaemonTestResult {
                ok: true,
                daemon_version: Some(ping.daemon_version),
                host_os: Some(ping.host_os),
                host_arch: Some(ping.host_arch),
                uptime_secs: Some(ping.uptime_secs),
                latency_ms: Some(latency_ms),
                error: None,
            },
            Ok(Err(err)) => DaemonTestResult {
                ok: false,
                daemon_version: None,
                host_os: None,
                host_arch: None,
                uptime_secs: None,
                latency_ms: None,
                error: Some(err),
            },
            Err(_) => DaemonTestResult {
                ok: false,
                daemon_version: None,
                host_os: None,
                host_arch: None,
                uptime_secs: None,
                latency_ms: None,
                error: Some(
                    "connection timed out after 5s — check URL, firewall, or ssh -L tunnel"
                        .to_owned(),
                ),
            },
        }
    }

    /// Connect to an explicit IPC endpoint + auth token (used by tests and custom attach flows).
    pub async fn connect_to_endpoint(
        &self,
        endpoint: IpcEndpoint,
        token: AuthToken,
    ) -> Result<ConnectionStatusDto, String> {
        let _lock = self.connect_lock.lock().await;
        {
            let mut guard = self.inner.write().await;
            guard.target = ConnectTarget::Fixed { endpoint, token };
        }
        self.reconnect_locked().await
    }

    /// Connect using an isolated in-memory embedded daemon (used by integration tests).
    pub async fn connect_embedded(&self, root: &Path) -> Result<ConnectionStatusDto, String> {
        let _lock = self.connect_lock.lock().await;
        {
            let mut guard = self.inner.write().await;
            guard.target = ConnectTarget::Embedded {
                root: root.to_path_buf(),
            };
        }
        self.reconnect_locked().await
    }

    /// Start the background keepalive/reconnect watchdog task (idempotent).
    ///
    /// Safe to invoke synchronously from the main UI thread outside a Tokio runtime context.
    pub fn start_watchdog(&self) {
        if self.shutdown_flag.load(Ordering::SeqCst) {
            return;
        }
        let Ok(mut slot) = self.watchdog_task.lock() else {
            return;
        };
        if slot.is_some() {
            return;
        }
        let runner = self.clone();
        let handle = tauri::async_runtime::spawn(async move {
            runner.watchdog_loop().await;
        });
        *slot = Some(handle);
    }

    /// Probe the connection when the window regains focus and transparently recover if wedged.
    pub async fn recover_on_focus(&self) {
        if self.shutdown_flag.load(Ordering::SeqCst) {
            return;
        }
        let (client_opt, conn_gen, connected) = {
            let guard = self.inner.read().await;
            (
                guard.client.clone(),
                guard.generation,
                guard.status.connected,
            )
        };

        let Some(client) = client_opt.filter(|c| connected && !c.is_closed()) else {
            let _ = self.ensure_connected(Some(conn_gen)).await;
            return;
        };

        let started = Instant::now();
        let probe = tokio::time::timeout(
            Duration::from_secs(2),
            client.call::<DaemonPing>(EmptyParams {}),
        )
        .await;
        match probe {
            Ok(Ok(ping)) => {
                let rtt = started.elapsed().as_millis() as u64;
                self.update_ping_telemetry(ping, rtt).await;
            }
            Ok(Err(err)) if !err.is_transport_error() => {}
            Ok(Err(err)) => {
                warn!("focus recovery probe hit transport error ({err}); reconnecting");
                let _ = self.ensure_connected(Some(conn_gen)).await;
            }
            Err(_) => {
                warn!("focus recovery probe timed out; reconnecting");
                let _ = self.ensure_connected(Some(conn_gen)).await;
            }
        }
    }

    /// Forward an arbitrary JSON-RPC call to the connected daemon, automatically reconnecting
    /// and retrying idempotent reads once on transport drops.
    pub async fn call_raw(&self, method: &str, params: Option<Value>) -> Result<Value, String> {
        let (mut client_opt, mut conn_gen) = {
            let guard = self.inner.read().await;
            (guard.client.clone(), guard.generation)
        };

        if client_opt.as_ref().is_none_or(IpcClient::is_closed) {
            let fresh = self.ensure_connected(Some(conn_gen)).await?;
            client_opt = Some(fresh);
            conn_gen = self.inner.read().await.generation;
        }

        let client = client_opt.ok_or_else(|| "not connected to axveld daemon".to_owned())?;
        match client.call_raw(method, params.clone()).await {
            Ok(val) => Ok(val),
            Err(err) if err.is_transport_error() => {
                warn!("RPC '{method}' failed with transport error ({err}); reconnecting");
                let reconnect_res = self.ensure_connected(Some(conn_gen)).await;
                if let Ok(fresh_client) = reconnect_res
                    && is_idempotent_read(method)
                {
                    return fresh_client
                        .call_raw(method, params)
                        .await
                        .map_err(|retry_err| retry_err.to_string());
                }
                Err(err.to_string())
            }
            Err(err) => Err(err.to_string()),
        }
    }

    /// Gracefully tear down event relays, watchdog, and any embedded daemon.
    pub async fn shutdown(&self) {
        self.shutdown_flag.store(true, Ordering::SeqCst);
        self.watchdog_wake.notify_waiters();
        let _lock = self.connect_lock.lock().await;
        let watchdog_task = self
            .watchdog_task
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(handle) = watchdog_task {
            handle.abort();
        }
        self.disconnect_existing_locked().await;
    }

    async fn watchdog_loop(&self) {
        let mut backoff_ms = 250_u64;
        loop {
            if self.shutdown_flag.load(Ordering::SeqCst) {
                break;
            }

            tokio::select! {
                () = self.watchdog_wake.notified() => {}
                () = tokio::time::sleep(Duration::from_secs(15)) => {}
            }

            if self.shutdown_flag.load(Ordering::SeqCst) {
                break;
            }

            let (client_opt, conn_gen, connected, connection_state) = {
                let guard = self.inner.read().await;
                (
                    guard.client.clone(),
                    guard.generation,
                    guard.status.connected,
                    guard.status.connection_state.clone(),
                )
            };

            if connection_state == "auth_failed" {
                backoff_ms = 250;
                continue;
            }

            let needs_reconnect = match client_opt {
                Some(client) if connected && !client.is_closed() => {
                    let started = Instant::now();
                    let ping = tokio::time::timeout(
                        Duration::from_secs(3),
                        client.call::<DaemonPing>(EmptyParams {}),
                    )
                    .await;
                    match ping {
                        Ok(Ok(ping_res)) => {
                            let rtt = started.elapsed().as_millis() as u64;
                            self.update_ping_telemetry(ping_res, rtt).await;
                            backoff_ms = 250;
                            false
                        }
                        Ok(Err(err)) if !err.is_transport_error() => {
                            backoff_ms = 250;
                            false
                        }
                        Ok(Err(err)) => {
                            warn!("watchdog keepalive failed ({err}); reconnecting");
                            true
                        }
                        Err(_) => {
                            warn!("watchdog keepalive timed out; reconnecting");
                            true
                        }
                    }
                }
                _ => true,
            };

            if needs_reconnect {
                match self.ensure_connected(Some(conn_gen)).await {
                    Ok(_) => backoff_ms = 250,
                    Err(err) => {
                        debug!("watchdog reconnect attempt failed: {err}");
                        if self.inner.read().await.status.connection_state == "auth_failed" {
                            backoff_ms = 250;
                            continue;
                        }
                        tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                        backoff_ms = (backoff_ms * 2).min(5000);
                    }
                }
            }
        }
    }

    async fn ensure_connected(&self, failed_gen: Option<u64>) -> Result<IpcClient, String> {
        let _lock = self.connect_lock.lock().await;
        {
            let guard = self.inner.read().await;
            if guard.status.connected
                && let Some(ref client) = guard.client
                && !client.is_closed()
                && failed_gen.is_none_or(|g| guard.generation > g)
            {
                return Ok(client.clone());
            }
        }

        let status = self.reconnect_locked().await?;
        let guard = self.inner.read().await;
        guard.client.clone().ok_or_else(|| {
            status
                .error
                .unwrap_or_else(|| "reconnect failed".to_owned())
        })
    }

    async fn reconnect_locked(&self) -> Result<ConnectionStatusDto, String> {
        self.disconnect_existing_locked().await;
        let target = { self.inner.read().await.target.clone() };

        match target {
            ConnectTarget::Default => self.connect_default_locked().await,
            ConnectTarget::Embedded { root } => {
                let paths = AxvelPaths::from_root(root);
                let config = AxvelConfig::load(&paths, None, None).unwrap_or_default();
                match start_embedded_daemon(paths, config, true).await {
                    Ok((client, event_rx, display_name, embedded)) => {
                        self.finish_connect_locked(
                            "embedded",
                            display_name,
                            client,
                            event_rx,
                            Some(embedded),
                        )
                        .await
                    }
                    Err(err) => {
                        self.record_disconnected_locked(None, Some(err.clone()))
                            .await;
                        Err(err)
                    }
                }
            }
            ConnectTarget::Fixed { endpoint, token } => {
                let display = endpoint.display_name().to_owned();
                let mut last_err = "connection failed".to_owned();
                for attempt in 0..5 {
                    match IpcClient::connect(&endpoint, &token, ClientKind::Desktop).await {
                        Ok((client, event_rx)) => {
                            return self
                                .finish_connect_locked("attached", display, client, event_rx, None)
                                .await;
                        }
                        Err(err) => {
                            last_err = err.to_string();
                            if attempt < 4 {
                                tokio::time::sleep(Duration::from_millis(100)).await;
                            }
                        }
                    }
                }
                self.record_disconnected_locked(Some(display), Some(last_err.clone()))
                    .await;
                Err(last_err)
            }
            ConnectTarget::Remote {
                profile_id,
                profile_name,
                url,
                token,
            } => {
                self.record_reconnecting_remote_locked(&profile_id, &profile_name, &url, None)
                    .await;
                match IpcClient::connect_ws(&url, &token, ClientKind::Desktop).await {
                    Ok((client, event_rx)) => {
                        self.finish_connect_locked("remote", url, client, event_rx, None)
                            .await
                    }
                    Err(err) => {
                        let state = if matches!(err, IpcError::AuthFailed(_)) {
                            "auth_failed"
                        } else {
                            "reconnecting"
                        };
                        let msg = format_ws_error(err);
                        self.record_remote_failure_locked(
                            profile_id,
                            profile_name,
                            url,
                            state,
                            msg.clone(),
                        )
                        .await;
                        Err(msg)
                    }
                }
            }
        }
    }

    async fn connect_default_locked(&self) -> Result<ConnectionStatusDto, String> {
        let paths = AxvelPaths::resolve().map_err(|e| e.to_string())?;
        let config = AxvelConfig::load(&paths, None, None).unwrap_or_default();
        let endpoint = IpcEndpoint::from_runtime_dir(&paths.run_dir(), &config.daemon.socket_name);

        // 1. Try attaching to an already-running `axveld`.
        if let Ok((client, event_rx)) = try_attach(&paths, &endpoint).await {
            return self
                .finish_connect_locked(
                    "attached",
                    endpoint.display_name().to_owned(),
                    client,
                    event_rx,
                    None,
                )
                .await;
        }

        // 2. Try spawning `axveld` and polling until ready.
        if spawn_axveld_process(&paths) {
            for _ in 0..25 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Ok((client, event_rx)) = try_attach(&paths, &endpoint).await {
                    return self
                        .finish_connect_locked(
                            "spawned",
                            endpoint.display_name().to_owned(),
                            client,
                            event_rx,
                            None,
                        )
                        .await;
                }
            }
            warn!(
                "spawned axveld did not accept connections within 2.5s; falling back to embedded daemon"
            );
        }

        // 3. Fall back to an embedded `DaemonService` connected over `axvel-ipc`.
        match start_embedded_daemon(paths, config, false).await {
            Ok((client, event_rx, display_name, embedded)) => {
                self.finish_connect_locked(
                    "embedded",
                    display_name,
                    client,
                    event_rx,
                    Some(embedded),
                )
                .await
            }
            Err(err) => {
                self.record_disconnected_locked(
                    Some(endpoint.display_name().to_owned()),
                    Some(err.clone()),
                )
                .await;
                Err(err)
            }
        }
    }

    async fn update_ping_telemetry(&self, ping: DaemonPingResult, rtt_ms: u64) {
        let mut guard = self.inner.write().await;
        let changed = guard.status.host_os.as_deref() != Some(ping.host_os.as_str())
            || guard.status.latency_ms != Some(rtt_ms);
        guard.status.host_os = Some(ping.host_os);
        guard.status.latency_ms = Some(rtt_ms);
        if changed {
            let _ = self.status_tx.send(guard.status.clone());
        }
    }

    async fn record_reconnecting_remote_locked(
        &self,
        profile_id: &str,
        profile_name: &str,
        url: &str,
        error: Option<String>,
    ) {
        let status = ConnectionStatusDto {
            connected: false,
            mode: "disconnected".to_owned(),
            target_kind: "remote".to_owned(),
            connection_state: "reconnecting".to_owned(),
            profile_id: Some(profile_id.to_owned()),
            profile_name: Some(profile_name.to_owned()),
            url: Some(url.to_owned()),
            endpoint: Some(url.to_owned()),
            daemon_version: None,
            host_os: None,
            latency_ms: None,
            capabilities: Vec::new(),
            error,
        };
        let mut state = self.inner.write().await;
        state.client = None;
        state.status = status.clone();
        let _ = self.status_tx.send(status);
    }

    async fn record_remote_failure_locked(
        &self,
        profile_id: String,
        profile_name: String,
        url: String,
        connection_state: &str,
        error: String,
    ) {
        let status = ConnectionStatusDto {
            connected: false,
            mode: "disconnected".to_owned(),
            target_kind: "remote".to_owned(),
            connection_state: connection_state.to_owned(),
            profile_id: Some(profile_id),
            profile_name: Some(profile_name),
            url: Some(url.clone()),
            endpoint: Some(url),
            daemon_version: None,
            host_os: None,
            latency_ms: None,
            capabilities: Vec::new(),
            error: Some(error),
        };
        let mut state = self.inner.write().await;
        state.client = None;
        state.status = status.clone();
        let _ = self.status_tx.send(status);
    }

    async fn record_disconnected_locked(&self, endpoint: Option<String>, error: Option<String>) {
        let mut state = self.inner.write().await;
        let target_kind = state.target.target_kind().to_owned();
        let (profile_id, profile_name, url) = state.target.remote_meta();
        let status = ConnectionStatusDto {
            connected: false,
            mode: "disconnected".to_owned(),
            target_kind,
            connection_state: "disconnected".to_owned(),
            profile_id,
            profile_name,
            url,
            endpoint,
            daemon_version: None,
            host_os: None,
            latency_ms: None,
            capabilities: Vec::new(),
            error,
        };
        state.client = None;
        state.status = status.clone();
        let _ = self.status_tx.send(status);
    }

    async fn disconnect_existing_locked(&self) {
        let (relay_task, embedded) = {
            let mut guard = self.inner.write().await;
            let target_kind = guard.target.target_kind().to_owned();
            let (profile_id, profile_name, url) = guard.target.remote_meta();
            let connection_state = if target_kind == "remote" {
                "reconnecting".to_owned()
            } else {
                "disconnected".to_owned()
            };
            guard.client = None;
            guard.status = ConnectionStatusDto {
                target_kind,
                connection_state,
                profile_id,
                profile_name,
                url: url.clone(),
                endpoint: url,
                ..ConnectionStatusDto::default()
            };
            let _ = self.status_tx.send(guard.status.clone());
            (guard.relay_task.take(), guard.embedded.take())
        };

        if let Some(handle) = relay_task {
            handle.abort();
        }
        if let Some(emb) = embedded {
            emb.shutdown().await;
        }
    }

    async fn finish_connect_locked(
        &self,
        mode: &str,
        endpoint_display: String,
        client: IpcClient,
        mut event_rx: mpsc::Receiver<EventEnvelope>,
        embedded: Option<EmbeddedHandle>,
    ) -> Result<ConnectionStatusDto, String> {
        let prev_seq = self.last_seq.load(Ordering::SeqCst);
        let since_seq = (prev_seq > 0).then_some(prev_seq);
        let sub = client
            .call::<EventsSubscribe>(EventsSubscribeParams {
                topics: Vec::new(),
                session_id: None,
                since_seq,
            })
            .await
            .map_err(|e| format!("events.subscribe failed: {e}"))?;
        if prev_seq == 0 {
            self.last_seq.fetch_max(sub.latest_seq, Ordering::SeqCst);
        }
        debug!(
            "desktop subscribed to daemon events (sub_id={}, since_seq={:?}, latest_seq={})",
            sub.subscription_id, since_seq, sub.latest_seq
        );

        let ping_start = Instant::now();
        let (host_os, latency_ms) = match tokio::time::timeout(
            Duration::from_secs(2),
            client.call::<DaemonPing>(EmptyParams {}),
        )
        .await
        {
            Ok(Ok(ping)) => (
                Some(ping.host_os),
                Some(ping_start.elapsed().as_millis() as u64),
            ),
            _ => (None, None),
        };

        let hello = client.hello_result().clone();
        let mut guard = self.inner.write().await;
        let target_kind = guard.target.target_kind().to_owned();
        let (profile_id, profile_name, url) = guard.target.remote_meta();
        let status = ConnectionStatusDto {
            connected: true,
            mode: mode.to_owned(),
            target_kind,
            connection_state: "connected".to_owned(),
            profile_id,
            profile_name,
            url,
            endpoint: Some(endpoint_display),
            daemon_version: Some(hello.daemon_version),
            host_os,
            latency_ms,
            capabilities: hello.capabilities,
            error: None,
        };

        guard.generation = guard.generation.saturating_add(1);
        let my_gen = guard.generation;

        let event_tx = self.event_tx.clone();
        let inner_ref = Arc::clone(&self.inner);
        let status_tx = self.status_tx.clone();
        let last_seq = Arc::clone(&self.last_seq);
        let watchdog_wake = Arc::clone(&self.watchdog_wake);
        let relay_task = tauri::async_runtime::spawn(async move {
            while let Some(env) = event_rx.recv().await {
                last_seq.fetch_max(env.seq, Ordering::SeqCst);
                let _ = event_tx.send(env);
            }
            let mut guard = inner_ref.write().await;
            if guard.generation == my_gen && guard.status.connected {
                let is_remote = guard.status.target_kind == "remote";
                guard.status.connected = false;
                guard.status.mode = "disconnected".to_owned();
                guard.status.connection_state = if is_remote {
                    "reconnecting".to_owned()
                } else {
                    "disconnected".to_owned()
                };
                guard.status.error = Some(if is_remote {
                    "Remote WebSocket connection dropped; reconnecting…".to_owned()
                } else {
                    "IPC event stream closed".to_owned()
                });
                guard.client = None;
                let _ = status_tx.send(guard.status.clone());
                watchdog_wake.notify_one();
            }
        });

        guard.client = Some(client);
        guard.status = status.clone();
        guard.relay_task = Some(relay_task);
        guard.embedded = embedded;
        let _ = self.status_tx.send(status.clone());

        info!(
            "desktop IPC bridge connected ({mode} -> {})",
            status.endpoint.as_deref().unwrap_or("unknown")
        );
        Ok(status)
    }
}

fn format_ws_error(err: IpcError) -> String {
    match err {
        IpcError::AuthFailed(msg) => format!("authentication failed: {msg}"),
        other => other.to_string(),
    }
}

fn is_idempotent_read(method: &str) -> bool {
    matches!(
        method,
        "session.list"
            | "session.get"
            | "session.messages"
            | "provider.list"
            | "provider.get_routing"
            | "model.list"
            | "model.list_installed"
            | "model.recommend"
            | "model.downloads"
            | "hw.snapshot"
            | "git.status"
            | "git.worktree.list"
            | "runtime.list"
            | "runtime.status"
            | "runtime.logs"
            | "policy.get"
            | "skills.list"
            | "mcp.list"
            | "checkpoint.list"
            | "checkpoint.diff"
            | "daemon.doctor"
            | "daemon.ping"
            | "terminal.list"
            | "terminal.history"
    )
}

async fn try_attach(
    paths: &AxvelPaths,
    endpoint: &IpcEndpoint,
) -> Result<(IpcClient, mpsc::Receiver<EventEnvelope>), String> {
    let token = read_token(&paths.auth_token_file()).map_err(|e| e.to_string())?;
    IpcClient::connect(endpoint, &token, ClientKind::Desktop)
        .await
        .map_err(|e| e.to_string())
}

fn find_axveld_executable() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        "axveld.exe"
    } else {
        "axveld"
    };

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(bin_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }

    Some(PathBuf::from(bin_name))
}

fn spawn_axveld_process(paths: &AxvelPaths) -> bool {
    let Some(exe) = find_axveld_executable() else {
        return false;
    };

    let mut cmd = Command::new(&exe);
    cmd.arg("--home")
        .arg(paths.root())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    match cmd.spawn() {
        Ok(_child) => {
            info!("spawned axveld binary from {}", exe.display());
            true
        }
        Err(err) => {
            debug!("could not spawn {}: {err}", exe.display());
            false
        }
    }
}

async fn start_embedded_daemon(
    paths: AxvelPaths,
    config: AxvelConfig,
    in_memory_store: bool,
) -> Result<
    (
        IpcClient,
        mpsc::Receiver<EventEnvelope>,
        String,
        EmbeddedHandle,
    ),
    String,
> {
    paths.ensure_dirs().map_err(|e| e.to_string())?;

    let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));
    if let Ok(base_url) = std::env::var("AXVEL_OPENAI_BASE_URL")
        && !base_url.trim().is_empty()
    {
        let model = std::env::var("AXVEL_MODEL").unwrap_or_else(|_| "default".to_owned());
        let api_key = std::env::var("OPENAI_API_KEY").ok();
        let provider = Arc::new(OpenAiCompatProvider::new(OpenAiCompatConfig {
            id: "openai-compat".to_owned(),
            base_url: base_url.clone(),
            api_key,
            llama_cpp_extras: true,
            caps: ProviderCaps {
                tools: true,
                grammar: false,
                vision: false,
                prompt_cache: true,
                slots: false,
            },
        }));
        router.upsert(
            EndpointConfig {
                id: "openai-compat".to_owned(),
                kind: EndpointKind::OpenAiCompat,
                base_url: Some(base_url),
                key_ref: None,
                is_local: true,
                default_model: Some(model.clone()),
                models: vec![model],
            },
            provider,
        );
    }

    let secrets: Option<Arc<dyn SecretStore>> = if in_memory_store {
        Some(Arc::new(MemorySecretStore::new()))
    } else {
        None
    };

    let socket_name = format!("desktop-{}", Ulid::generate());
    let service = Arc::new(
        DaemonService::new(
            paths.clone(),
            config,
            DaemonOptions {
                router: Some(router),
                secrets,
                policy: PolicyConfig {
                    approve_policy: ApprovePolicy::Strict,
                    rules: Vec::new(),
                },
                workspace: None,
                socket_name: Some(socket_name.clone()),
                in_memory_store,
            },
        )
        .await
        .map_err(|e| e.to_string())?,
    );

    let endpoint = IpcEndpoint::from_runtime_dir(&paths.run_dir(), &socket_name);
    let token = AuthToken::generate();
    let (server, bound_ep, bound_tok) = service
        .bind_ipc(Some(endpoint), Some(token))
        .map_err(|e| e.to_string())?;
    let display = bound_ep.display_name().to_owned();

    let shutdown = service.shutdown_token().clone();
    let server_task = tauri::async_runtime::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, event_rx) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Desktop)
        .await
        .map_err(|e| e.to_string())?;

    Ok((
        client,
        event_rx,
        display,
        EmbeddedHandle {
            service,
            server_task,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axvel_protocol::hw::HardwareSnapshot;
    use axvel_protocol::methods::{SessionCreateParams, SessionMode, SessionSummary};
    use serde_json::json;

    #[test]
    fn sync_startup_watchdog_and_shutdown_do_not_require_tokio_context() {
        assert!(
            tokio::runtime::Handle::try_current().is_err(),
            "test must run outside any Tokio runtime context"
        );

        let bridge = DaemonBridge::new();
        let _status_rx = bridge.subscribe_status();
        let _events_rx = bridge.subscribe_events_rx();
        assert_eq!(bridge.last_seq(), 0);

        // Mirrors synchronous `Builder::setup` hook (and verifies idempotency).
        bridge.start_watchdog();
        bridge.start_watchdog();

        let status = tauri::async_runtime::block_on(bridge.status());
        assert!(!status.connected);
        assert_eq!(status.mode, "disconnected");

        // Mirrors synchronous `RunEvent::Exit` hook.
        tauri::async_runtime::block_on(bridge.shutdown());
    }

    #[tokio::test]
    async fn embedded_bridge_handshakes_calls_rpc_and_streams_events() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let bridge = DaemonBridge::new();
        let mut rx = bridge.subscribe_events_rx();

        let status = bridge
            .connect_embedded(tmp.path())
            .await
            .expect("connect embedded bridge");
        assert!(status.connected);
        assert_eq!(status.mode, "embedded");

        let hw_val = bridge
            .call_raw("hw.snapshot", Some(serde_json::json!({})))
            .await
            .expect("hw.snapshot rpc");
        let hw: HardwareSnapshot = serde_json::from_value(hw_val).expect("parse hw snapshot");
        assert!(hw.cpu.logical_cores >= 1);

        let create_params = serde_json::to_value(SessionCreateParams {
            workspace: tmp.path().to_path_buf(),
            mode: SessionMode::Direct,
            title: Some("bridge test".to_owned()),
            profile: None,
        })
        .expect("serialize params");
        let session_val = bridge
            .call_raw("session.create", Some(create_params))
            .await
            .expect("session.create rpc");
        let session: SessionSummary =
            serde_json::from_value(session_val).expect("parse session summary");
        assert_eq!(session.title, "bridge test");

        // Trigger a turn against an empty router so turn.started + turn.failed stream back.
        let _ = bridge
            .call_raw(
                "turn.submit",
                Some(serde_json::json!({
                    "session_id": session.id,
                    "input": [{ "type": "text", "text": "hello" }]
                })),
            )
            .await
            .expect("turn.submit");

        let ev = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("event timeout")
            .expect("event payload");
        assert_eq!(ev.session_id.as_ref(), Some(&session.id));

        bridge.shutdown().await;
    }

    #[tokio::test]
    async fn bridge_auto_reconnects_replays_missed_events_and_retries_rpc() {
        use axvel_protocol::events::EventTopic;
        use axvel_protocol::methods::SessionListResult;

        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = AxvelPaths::from_root(tmp.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        let config = AxvelConfig::load(&paths, None, None).unwrap_or_default();

        let service = Arc::new(
            DaemonService::new(
                paths.clone(),
                config,
                DaemonOptions {
                    router: Some(Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal))),
                    secrets: Some(Arc::new(MemorySecretStore::new())),
                    policy: PolicyConfig {
                        approve_policy: ApprovePolicy::Strict,
                        rules: Vec::new(),
                    },
                    workspace: None,
                    socket_name: Some(format!("reconnect-test-{}", Ulid::generate())),
                    in_memory_store: false,
                },
            )
            .await
            .expect("daemon service"),
        );

        let (server1, endpoint, token) = service.bind_ipc(None, None).expect("bind ipc 1");
        let cancel1 = tokio_util::sync::CancellationToken::new();
        let cancel1_srv = cancel1.clone();
        let server1_task = tokio::spawn(async move {
            let _ = server1.serve(cancel1_srv).await;
        });

        let bridge = DaemonBridge::new();
        let mut rx = bridge.subscribe_events_rx();

        let status = bridge
            .connect_to_endpoint(endpoint.clone(), token.clone())
            .await
            .expect("initial connect_to_endpoint");
        assert!(status.connected);
        assert_eq!(status.mode, "attached");

        let create_params = serde_json::to_value(SessionCreateParams {
            workspace: tmp.path().to_path_buf(),
            mode: SessionMode::Direct,
            title: Some("persist across drop".to_owned()),
            profile: None,
        })
        .expect("serialize params");
        let created_val = bridge
            .call_raw("session.create", Some(create_params))
            .await
            .expect("session.create");
        let created: SessionSummary =
            serde_json::from_value(created_val).expect("parse created session");

        // Emit event #1 while connected and verify receipt.
        let ev1 = service
            .event_bus()
            .publish(
                None,
                EventTopic::RuntimeLog,
                json!({ "runtime_id": "test", "line": "before-disconnect" }),
            )
            .await
            .expect("publish ev1");
        let got1 = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("ev1 timeout")
            .expect("ev1 payload");
        assert_eq!(got1.seq, ev1.seq);
        assert!(bridge.last_seq() >= ev1.seq);

        // Force IPC disconnect by shutting down IPC server #1.
        cancel1.cancel();
        let _ = server1_task.await;
        tokio::time::sleep(Duration::from_millis(80)).await;

        // Publish event #2 while the IPC server is down (simulating missed events during drop).
        let ev2 = service
            .event_bus()
            .publish(
                None,
                EventTopic::RuntimeLog,
                json!({ "runtime_id": "test", "line": "missed-during-drop" }),
            )
            .await
            .expect("publish ev2");

        // Rebind IPC server #2 on the exact same endpoint & token backed by the same service.
        let (server2, _, _) = service
            .bind_ipc(Some(endpoint), Some(token))
            .expect("bind ipc 2");
        let cancel2 = tokio_util::sync::CancellationToken::new();
        let cancel2_srv = cancel2.clone();
        let server2_task = tokio::spawn(async move {
            let _ = server2.serve(cancel2_srv).await;
        });

        // Without calling connect_or_reconnect(), issue an RPC call and verify transparent recovery.
        let list_val = bridge
            .call_raw("session.list", Some(json!({})))
            .await
            .expect("session.list should auto-reconnect and succeed");
        let listed: SessionListResult =
            serde_json::from_value(list_val).expect("parse session.list");
        assert!(listed.sessions.iter().any(|s| s.id == created.id));
        assert!(bridge.status().await.connected);

        // Verify missed event #2 was replayed via `since_seq`.
        let mut replayed = None;
        for _ in 0..5 {
            if let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await
                && ev.seq == ev2.seq
            {
                replayed = Some(ev);
                break;
            }
        }
        let replayed = replayed.expect("missed event #2 should be replayed after reconnect");
        assert_eq!(
            replayed.data.get("line").and_then(Value::as_str),
            Some("missed-during-drop")
        );
        assert!(bridge.last_seq() >= ev2.seq);

        bridge.shutdown().await;
        cancel2.cancel();
        let _ = server2_task.await;
        service.shutdown().await;
    }

    #[tokio::test]
    async fn bridge_switches_between_local_and_remote_ws_and_broadcasts_daemon_changed() {
        use std::net::{IpAddr, Ipv4Addr, SocketAddr};

        let local_tmp = tempfile::tempdir().expect("local tempdir");
        let remote_tmp = tempfile::tempdir().expect("remote tempdir");
        let remote_paths = AxvelPaths::from_root(remote_tmp.path().to_path_buf());
        remote_paths.ensure_dirs().expect("ensure remote dirs");
        let remote_config = AxvelConfig::load(&remote_paths, None, None).unwrap_or_default();

        let remote_service = Arc::new(
            DaemonService::new(
                remote_paths,
                remote_config,
                DaemonOptions {
                    router: Some(Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal))),
                    secrets: Some(Arc::new(MemorySecretStore::new())),
                    policy: PolicyConfig {
                        approve_policy: ApprovePolicy::Strict,
                        rules: Vec::new(),
                    },
                    workspace: None,
                    socket_name: None,
                    in_memory_store: true,
                },
            )
            .await
            .expect("remote service"),
        );

        let remote_token = AuthToken::generate();
        let (ws_server, ws_addr) = remote_service
            .bind_ws(
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
                remote_token.clone(),
                false,
            )
            .await
            .expect("bind remote ws");
        let ws_cancel = tokio_util::sync::CancellationToken::new();
        let ws_srv_cancel = ws_cancel.clone();
        let ws_task = tokio::spawn(async move { ws_server.serve(ws_srv_cancel).await });
        let ws_url = format!("ws://{ws_addr}");

        let bridge = DaemonBridge::new();
        let mut changed_rx = bridge.subscribe_daemon_changed();

        let local_status = bridge
            .connect_embedded(local_tmp.path())
            .await
            .expect("connect local embedded");
        assert_eq!(local_status.target_kind, "local");
        assert_eq!(local_status.mode, "embedded");

        let remote_status = bridge
            .switch_to_remote(
                "rem_test_1".to_owned(),
                "Lab Box".to_owned(),
                ws_url.clone(),
                remote_token.clone(),
            )
            .await
            .expect("switch to remote");
        assert!(remote_status.connected);
        assert_eq!(remote_status.target_kind, "remote");
        assert_eq!(remote_status.mode, "remote");
        assert_eq!(remote_status.connection_state, "connected");
        assert_eq!(remote_status.profile_id.as_deref(), Some("rem_test_1"));
        assert_eq!(remote_status.profile_name.as_deref(), Some("Lab Box"));
        assert_eq!(remote_status.url.as_deref(), Some(ws_url.as_str()));
        assert_eq!(remote_status.host_os.as_deref(), Some(std::env::consts::OS));
        assert!(remote_status.latency_ms.is_some());

        let changed_ev = tokio::time::timeout(Duration::from_secs(2), changed_rx.recv())
            .await
            .expect("daemon.changed timeout")
            .expect("daemon.changed payload");
        assert_eq!(changed_ev.target_kind, "remote");
        assert_eq!(changed_ev.profile_name.as_deref(), Some("Lab Box"));

        // Verify RPC executes against the remote daemon.
        let ping_val = bridge
            .call_raw("daemon.ping", Some(serde_json::json!({})))
            .await
            .expect("remote daemon.ping");
        let ping: DaemonPingResult = serde_json::from_value(ping_val).expect("parse ping");
        assert_eq!(ping.host_os, std::env::consts::OS);

        // Switch back to local embedded and verify daemon.changed broadcasts local target.
        let switched_local = bridge
            .switch_to_local_embedded(local_tmp.path())
            .await
            .expect("switch_to_local_embedded");
        assert!(switched_local.connected);
        assert_eq!(switched_local.target_kind, "local");
        assert_eq!(switched_local.mode, "embedded");
        let changed_ev2 = tokio::time::timeout(Duration::from_secs(2), changed_rx.recv())
            .await
            .expect("daemon.changed local timeout")
            .expect("daemon.changed local payload");
        assert_eq!(changed_ev2.target_kind, "local");

        bridge.shutdown().await;
        ws_cancel.cancel();
        let _ = ws_task.await;
        remote_service.shutdown().await;
    }
}
