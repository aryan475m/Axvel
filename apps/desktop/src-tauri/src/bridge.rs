//! Thin IPC client bridge connecting the Tauri shell to `axveld` (attach, spawn,
//! or in-process fallback) and relaying `EventBus` notifications.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use axvel_agent::{ApprovePolicy, PolicyConfig};
use axvel_core::{AxvelConfig, AxvelPaths};
use axvel_daemon::{DaemonOptions, DaemonService};
use axvel_inference::providers::{
    EndpointConfig, EndpointKind, MemorySecretStore, OpenAiCompatConfig, OpenAiCompatProvider,
    ProviderCaps, ProviderRouter, RoutingPolicy, SecretStore,
};
use axvel_ipc::{AuthToken, IpcClient, IpcEndpoint, read_token};
use axvel_protocol::events::EventEnvelope;
use axvel_protocol::methods::{ClientKind, EventsSubscribe, EventsSubscribeParams};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{RwLock, broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};
use ulid::Ulid;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Connection snapshot exposed to the desktop frontend.
#[derive(Debug, Clone, Serialize)]
pub struct ConnectionStatusDto {
    /// Whether an authenticated `IpcClient` is connected.
    pub connected: bool,
    /// Connection mode (`"attached"`, `"spawned"`, `"embedded"`, `"disconnected"`).
    pub mode: String,
    /// Socket/pipe endpoint display name.
    pub endpoint: Option<String>,
    /// Daemon version from `daemon.hello`.
    pub daemon_version: Option<String>,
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
            endpoint: None,
            daemon_version: None,
            capabilities: Vec::new(),
            error: None,
        }
    }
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

#[derive(Default)]
struct BridgeState {
    client: Option<IpcClient>,
    status: ConnectionStatusDto,
    relay_task: Option<JoinHandle<()>>,
    embedded: Option<EmbeddedHandle>,
}

/// Thread-safe bridge managing the `axveld` IPC connection and event relay.
#[derive(Clone)]
pub struct DaemonBridge {
    inner: Arc<RwLock<BridgeState>>,
    event_tx: broadcast::Sender<EventEnvelope>,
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
        let (event_tx, _) = broadcast::channel(512);
        Self {
            inner: Arc::new(RwLock::new(BridgeState::default())),
            event_tx,
        }
    }

    /// Return the current connection status snapshot.
    pub async fn status(&self) -> ConnectionStatusDto {
        self.inner.read().await.status.clone()
    }

    /// Subscribe to relayed daemon [`EventEnvelope`] notifications.
    #[must_use]
    pub fn subscribe_events_rx(&self) -> broadcast::Receiver<EventEnvelope> {
        self.event_tx.subscribe()
    }

    /// Connect to a running `axveld`, spawn `axveld` if available, or fall back to an
    /// in-process `DaemonService` wired over `axvel-ipc`.
    pub async fn connect_or_reconnect(&self) -> Result<ConnectionStatusDto, String> {
        self.disconnect_existing().await;

        let paths = AxvelPaths::resolve().map_err(|e| e.to_string())?;
        let config = AxvelConfig::load(&paths, None, None).unwrap_or_default();
        let endpoint = IpcEndpoint::from_runtime_dir(&paths.run_dir(), &config.daemon.socket_name);

        // 1. Try attaching to an already-running `axveld`.
        if let Ok((client, event_rx)) = try_attach(&paths, &endpoint).await {
            return self
                .finish_connect(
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
                        .finish_connect(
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
                self.finish_connect("embedded", display_name, client, event_rx, Some(embedded))
                    .await
            }
            Err(err) => {
                let mut state = self.inner.write().await;
                state.status = ConnectionStatusDto {
                    connected: false,
                    mode: "disconnected".to_owned(),
                    endpoint: Some(endpoint.display_name().to_owned()),
                    daemon_version: None,
                    capabilities: Vec::new(),
                    error: Some(err.clone()),
                };
                Err(err)
            }
        }
    }

    /// Connect using an isolated in-memory embedded daemon (used by integration tests).
    pub async fn connect_embedded(&self, root: &Path) -> Result<ConnectionStatusDto, String> {
        self.disconnect_existing().await;
        let paths = AxvelPaths::from_root(root.to_path_buf());
        let config = AxvelConfig::load(&paths, None, None).unwrap_or_default();
        let (client, event_rx, display_name, embedded) =
            start_embedded_daemon(paths, config, true).await?;
        self.finish_connect("embedded", display_name, client, event_rx, Some(embedded))
            .await
    }

    /// Forward an arbitrary JSON-RPC call to the connected daemon.
    pub async fn call_raw(&self, method: &str, params: Option<Value>) -> Result<Value, String> {
        let client = {
            let guard = self.inner.read().await;
            guard.client.clone()
        }
        .ok_or_else(|| "not connected to axveld daemon".to_owned())?;

        client
            .call_raw(method, params)
            .await
            .map_err(|e| e.to_string())
    }

    /// Gracefully tear down event relays and any embedded daemon.
    pub async fn shutdown(&self) {
        self.disconnect_existing().await;
    }

    async fn disconnect_existing(&self) {
        let (relay_task, embedded) = {
            let mut guard = self.inner.write().await;
            guard.client = None;
            guard.status = ConnectionStatusDto::default();
            (guard.relay_task.take(), guard.embedded.take())
        };

        if let Some(handle) = relay_task {
            handle.abort();
        }
        if let Some(emb) = embedded {
            emb.shutdown().await;
        }
    }

    async fn finish_connect(
        &self,
        mode: &str,
        endpoint_display: String,
        client: IpcClient,
        mut event_rx: mpsc::Receiver<EventEnvelope>,
        embedded: Option<EmbeddedHandle>,
    ) -> Result<ConnectionStatusDto, String> {
        let sub = client
            .call::<EventsSubscribe>(EventsSubscribeParams {
                topics: Vec::new(),
                session_id: None,
                since_seq: None,
            })
            .await
            .map_err(|e| format!("events.subscribe failed: {e}"))?;
        debug!(
            "desktop subscribed to daemon events (sub_id={}, latest_seq={})",
            sub.subscription_id, sub.latest_seq
        );

        let hello = client.hello_result().clone();
        let status = ConnectionStatusDto {
            connected: true,
            mode: mode.to_owned(),
            endpoint: Some(endpoint_display),
            daemon_version: Some(hello.daemon_version),
            capabilities: hello.capabilities,
            error: None,
        };

        let event_tx = self.event_tx.clone();
        let inner_ref = Arc::clone(&self.inner);
        let relay_task = tokio::spawn(async move {
            while let Some(env) = event_rx.recv().await {
                let _ = event_tx.send(env);
            }
            let mut guard = inner_ref.write().await;
            if guard.status.connected {
                guard.status.connected = false;
                guard.status.mode = "disconnected".to_owned();
                guard.status.error = Some("IPC event stream closed".to_owned());
                guard.client = None;
            }
        });

        let mut guard = self.inner.write().await;
        guard.client = Some(client);
        guard.status = status.clone();
        guard.relay_task = Some(relay_task);
        guard.embedded = embedded;

        info!(
            "desktop IPC bridge connected ({mode} -> {})",
            status.endpoint.as_deref().unwrap_or("unknown")
        );
        Ok(status)
    }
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
    let server_task = tokio::spawn(async move {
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
}
