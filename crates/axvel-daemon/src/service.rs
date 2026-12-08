//! Embeddable daemon service wiring `axvel-core`, `axvel-ipc`, `axvel-inference`,
//! and `axvel-agent`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axvel_agent::{
    AgentRunner, ApprovalBroker, McpHost, PolicyConfig, PolicyEngine, SkillRegistry, ToolRegistry,
};
use axvel_artifacts::ArtifactStore;
use axvel_browser::BrowserManager;
use axvel_core::{AxvelConfig, AxvelPaths, BlobStore, EventBus, Store, StoredEndpointRecord};
use axvel_exec::{PtyEvent, PtyManager};
use axvel_hooks::HookRunner;
use axvel_inference::hw::HardwareProbeCache;
use axvel_inference::providers::{
    AnthropicConfig, AnthropicProvider, EndpointConfig, EndpointKind, GeminiConfig, GeminiProvider,
    KeyringSecretStore, OpenAiCompatConfig, OpenAiCompatProvider, Provider, ProviderCaps,
    ProviderRouter, RoutingPolicy, SecretStore,
};
use axvel_inference::runtime::RuntimeSupervisor;
use axvel_ipc::{AuthToken, ConnectionContext, IpcEndpoint, IpcServer, load_or_create_token};
use axvel_lsp::LspPool;
use axvel_orchestrator::{AgentNodeExecutor, OrchestratorEngine, OrchestratorStore};
use axvel_protocol::events::{EventTopic, RuntimeLogData, TerminalExitData, TerminalOutputData};
use axvel_protocol::ids::SessionId;
use axvel_protocol::jsonrpc::JsonRpcNotification;
use axvel_protocol::methods::DownloadStatusDto;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use ulid::Ulid;

use crate::error::DaemonError;
use crate::rpc::DaemonRpcHandler;

/// Tracked model download job state held by [`DaemonService`].
#[derive(Clone)]
pub struct TrackedDownload {
    /// Current status DTO exposed to `model.downloads`.
    pub status: DownloadStatusDto,
    /// Cancellation token to abort the download.
    pub cancel: CancellationToken,
}

/// Optional wiring overrides when constructing [`DaemonService`].
#[derive(Default)]
pub struct DaemonOptions {
    /// Pre-populated provider router (defaults to an empty `PreferLocal` router).
    pub router: Option<Arc<ProviderRouter>>,
    /// Secret store implementation for provider API keys (defaults to OS keychain).
    pub secrets: Option<Arc<dyn SecretStore>>,
    /// Policy rules & approval mode override.
    pub policy: PolicyConfig,
    /// Optional workspace root for pre-loading workspace skills / local policy.
    pub workspace: Option<std::path::PathBuf>,
    /// Override IPC socket/pipe name (defaults to `config.daemon.socket_name`).
    pub socket_name: Option<String>,
    /// Use an in-memory SQLite store instead of `paths.db_file()`.
    pub in_memory_store: bool,
}

/// Embeddable Axvel daemon owning all runtime state, storage, inference, and agent loops.
pub struct DaemonService {
    paths: AxvelPaths,
    config: AxvelConfig,
    store: Store,
    blobs: BlobStore,
    event_bus: EventBus,
    hw_cache: Arc<HardwareProbeCache>,
    router: Arc<ProviderRouter>,
    secrets: Arc<dyn SecretStore>,
    http_client: reqwest::Client,
    runtime_supervisor: Arc<Mutex<RuntimeSupervisor>>,
    pty_manager: Arc<PtyManager>,
    lsp_pool: Arc<LspPool>,
    hook_runner: Arc<HookRunner>,
    browser_manager: Arc<BrowserManager>,
    downloads: Arc<Mutex<HashMap<String, TrackedDownload>>>,
    agent: AgentRunner,
    artifacts: Arc<ArtifactStore>,
    orchestrator: Arc<OrchestratorEngine>,
    subscriptions: Arc<Mutex<HashMap<String, JoinHandle<()>>>>,
    log_forwarder: Mutex<Option<JoinHandle<()>>>,
    pty_forwarder: Mutex<Option<JoinHandle<()>>>,
    shutdown_token: CancellationToken,
    socket_name: String,
    default_workspace: Option<std::path::PathBuf>,
}

impl DaemonService {
    /// Initialize all daemon subsystems from `paths`, `config`, and `opts`.
    pub async fn new(
        paths: AxvelPaths,
        config: AxvelConfig,
        opts: DaemonOptions,
    ) -> Result<Self, DaemonError> {
        paths.ensure_dirs()?;

        let store = if opts.in_memory_store {
            Store::open_in_memory().await?
        } else {
            Store::open(&paths.db_file()).await?
        };

        // Prune leftover zero-message, zero-turn orphan sessions on startup.
        match store.prune_empty_sessions(None).await {
            Ok(0) => {}
            Ok(pruned) => debug!(pruned, "pruned empty orphan sessions on startup"),
            Err(err) => warn!("failed to prune empty orphan sessions on startup: {err}"),
        }

        let blobs = BlobStore::new(paths.blobs_dir())?;
        let event_bus = EventBus::new(store.clone(), config.storage.event_log_max_rows);
        let hw_cache = Arc::new(HardwareProbeCache::new());
        let router = opts
            .router
            .unwrap_or_else(|| Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal)));
        let secrets = opts
            .secrets
            .unwrap_or_else(|| Arc::new(KeyringSecretStore::new()));
        let http_client = reqwest::Client::new();

        // Hydrate persisted endpoints & routing policy from SQLite + SecretStore.
        hydrate_providers(&store, &router, secrets.as_ref()).await;

        let (log_tx, mut log_rx) = mpsc::unbounded_channel::<(String, String)>();
        let runtime_supervisor = Arc::new(Mutex::new(
            RuntimeSupervisor::new(500).with_log_sink(log_tx),
        ));

        let log_bus = event_bus.clone();
        let log_forwarder = tokio::spawn(async move {
            while let Some((runtime_id, line)) = log_rx.recv().await {
                if let Ok(payload) = serde_json::to_value(RuntimeLogData { runtime_id, line }) {
                    let _ = log_bus.publish(None, EventTopic::RuntimeLog, payload).await;
                }
            }
        });

        let (pty_tx, mut pty_rx) = mpsc::unbounded_channel::<PtyEvent>();
        let pty_manager = Arc::new(PtyManager::new(pty_tx));
        let pty_bus = event_bus.clone();
        let pty_forwarder = tokio::spawn(async move {
            while let Some(ev) = pty_rx.recv().await {
                match ev {
                    PtyEvent::Output { id, data } => {
                        let data_b64 = BASE64_STANDARD.encode(&data);
                        if let Ok(payload) =
                            serde_json::to_value(TerminalOutputData { id, data_b64 })
                        {
                            pty_bus.publish_ephemeral(None, EventTopic::TerminalOutput, payload);
                        }
                    }
                    PtyEvent::Exit { id, exit_code } => {
                        if let Ok(payload) =
                            serde_json::to_value(TerminalExitData { id, exit_code })
                        {
                            let _ = pty_bus
                                .publish(None, EventTopic::TerminalExit, payload)
                                .await;
                        }
                    }
                }
            }
        });

        let mut policy_engine = PolicyEngine::new(opts.policy);
        if let Some(ref ws) = opts.workspace {
            let _ = policy_engine.load_project_rules(ws);
        }
        let policy = Arc::new(std::sync::RwLock::new(policy_engine));
        let approvals = Arc::new(ApprovalBroker::new());
        let mut skill_registry =
            SkillRegistry::discover(Some(paths.root()), opts.workspace.as_deref())?;
        let global_disabled =
            crate::extensions::load_disabled_skills_from_file(&paths.config_file())
                .unwrap_or_default();
        let ws_disabled = opts
            .workspace
            .as_deref()
            .and_then(|ws| {
                crate::extensions::load_disabled_skills_from_file(
                    &AxvelPaths::workspace_config_file(ws),
                )
                .ok()
            })
            .unwrap_or_default();
        skill_registry.set_disabled(global_disabled, ws_disabled);
        let _ = skill_registry.reload()?;
        let skills = Arc::new(std::sync::RwLock::new(skill_registry));

        let mcp = Arc::new(McpHost::new());
        if let Err(err) = crate::extensions::sync_mcp_host(
            &paths,
            opts.workspace.as_deref(),
            secrets.as_ref(),
            &mcp,
        )
        .await
        {
            warn!("failed hydrating MCP servers on startup: {}", err.message);
        }
        let tools = Arc::new(ToolRegistry::with_browser_allow_file_urls(
            config.browser.allow_file_urls,
        ));
        let lsp_pool = Arc::new(LspPool::new(config.lsp.clone()));
        let hook_runner = Arc::new(HookRunner::new(paths.config_file()));
        let browser_manager = Arc::new(BrowserManager::new(
            config.browser.clone(),
            blobs.clone(),
            Some(store.clone()),
            Some(event_bus.clone()),
        ));

        let agent = AgentRunner::new(
            store.clone(),
            blobs.clone(),
            event_bus.clone(),
            Arc::clone(&router),
            policy,
            approvals,
            skills,
            mcp,
            tools,
            config.context.clone(),
        )
        .with_max_steps(config.effective_agent_max_steps())
        .with_lsp(Arc::clone(&lsp_pool))
        .with_hooks(Arc::clone(&hook_runner))
        .with_browser(Arc::clone(&browser_manager));

        let artifacts = Arc::new(ArtifactStore::new(store.clone(), blobs.clone()).await?);
        let orch_store = OrchestratorStore::new(store.clone()).await?;
        let executor = Arc::new(AgentNodeExecutor::new(
            agent.clone(),
            Arc::clone(&router),
            config.orchestrator.clone(),
        ));
        let orchestrator = Arc::new(OrchestratorEngine::new(
            orch_store,
            Arc::clone(&artifacts),
            event_bus.clone(),
            paths.clone(),
            config.orchestrator.clone(),
            executor,
        ));
        match orchestrator.recover_interrupted().await {
            Ok(0) => {}
            Ok(count) => debug!(
                recovered = count,
                "marked orphaned orchestrator nodes as interrupted on startup"
            ),
            Err(err) => warn!("failed to recover interrupted orchestrator nodes: {err}"),
        }

        let socket_name = opts
            .socket_name
            .unwrap_or_else(|| config.daemon.socket_name.clone());

        Ok(Self {
            paths,
            config,
            store,
            blobs,
            event_bus,
            hw_cache,
            router,
            secrets,
            http_client,
            runtime_supervisor,
            pty_manager,
            lsp_pool,
            hook_runner,
            browser_manager,
            downloads: Arc::new(Mutex::new(HashMap::new())),
            agent,
            artifacts,
            orchestrator,
            subscriptions: Arc::new(Mutex::new(HashMap::new())),
            log_forwarder: Mutex::new(Some(log_forwarder)),
            pty_forwarder: Mutex::new(Some(pty_forwarder)),
            shutdown_token: CancellationToken::new(),
            socket_name,
            default_workspace: opts.workspace,
        })
    }

    /// Borrow optional default workspace root configured on startup.
    #[must_use]
    pub fn default_workspace(&self) -> Option<&std::path::Path> {
        self.default_workspace.as_deref()
    }

    /// Borrow resolved filesystem paths.
    #[must_use]
    pub fn paths(&self) -> &AxvelPaths {
        &self.paths
    }

    /// Borrow active configuration.
    #[must_use]
    pub fn config(&self) -> &AxvelConfig {
        &self.config
    }

    /// Borrow SQLite store handle.
    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Borrow content-addressed blob store.
    #[must_use]
    pub fn blobs(&self) -> &BlobStore {
        &self.blobs
    }

    /// Borrow lossless event bus.
    #[must_use]
    pub fn event_bus(&self) -> &EventBus {
        &self.event_bus
    }

    /// Borrow hardware probe cache.
    #[must_use]
    pub fn hw_cache(&self) -> &Arc<HardwareProbeCache> {
        &self.hw_cache
    }

    /// Borrow inference provider router.
    #[must_use]
    pub fn router(&self) -> &Arc<ProviderRouter> {
        &self.router
    }

    /// Borrow secret store used for provider API keys.
    #[must_use]
    pub fn secrets(&self) -> &Arc<dyn SecretStore> {
        &self.secrets
    }

    /// Borrow shared HTTP client for downloads and provider probes.
    #[must_use]
    pub fn http_client(&self) -> &reqwest::Client {
        &self.http_client
    }

    /// Borrow active/completed model download tracker.
    #[must_use]
    pub fn downloads(&self) -> &Arc<Mutex<HashMap<String, TrackedDownload>>> {
        &self.downloads
    }

    /// Borrow supervised sidecar runtime manager.
    #[must_use]
    pub fn runtime_supervisor(&self) -> &Arc<Mutex<RuntimeSupervisor>> {
        &self.runtime_supervisor
    }

    /// Borrow cross-platform interactive PTY manager.
    #[must_use]
    pub fn pty_manager(&self) -> &Arc<PtyManager> {
        &self.pty_manager
    }

    /// Borrow lazy per-workspace LSP client pool.
    #[must_use]
    pub fn lsp_pool(&self) -> &Arc<LspPool> {
        &self.lsp_pool
    }

    /// Borrow external lifecycle hook runner.
    #[must_use]
    pub fn hook_runner(&self) -> &Arc<HookRunner> {
        &self.hook_runner
    }

    /// Borrow session-scoped headless CDP browser manager.
    #[must_use]
    pub fn browser_manager(&self) -> &Arc<BrowserManager> {
        &self.browser_manager
    }

    /// Borrow multi-turn agent runner.
    #[must_use]
    pub fn agent(&self) -> &AgentRunner {
        &self.agent
    }

    /// Borrow versioned artifact & inline review comment store.
    #[must_use]
    pub fn artifacts(&self) -> &Arc<ArtifactStore> {
        &self.artifacts
    }

    /// Borrow multi-agent DAG orchestrator engine.
    #[must_use]
    pub fn orchestrator(&self) -> &Arc<OrchestratorEngine> {
        &self.orchestrator
    }

    /// Cancellation token triggered when `daemon.shutdown` or [`Self::request_shutdown`] fires.
    #[must_use]
    pub fn shutdown_token(&self) -> &CancellationToken {
        &self.shutdown_token
    }

    /// Signal the daemon IPC server loop to shut down gracefully.
    pub fn request_shutdown(&self) {
        self.shutdown_token.cancel();
    }

    /// Bind an [`IpcServer`] using the configured or overridden endpoint and auth token.
    pub fn bind_ipc(
        self: &Arc<Self>,
        endpoint_override: Option<IpcEndpoint>,
        token_override: Option<AuthToken>,
    ) -> Result<(IpcServer, IpcEndpoint, AuthToken), DaemonError> {
        let endpoint = endpoint_override.unwrap_or_else(|| {
            IpcEndpoint::from_runtime_dir(&self.paths.run_dir(), &self.socket_name)
        });
        let token = match token_override {
            Some(t) => t,
            None => load_or_create_token(&self.paths.auth_token_file())?,
        };
        let capabilities = vec![
            "sessions".to_owned(),
            "agent_loop".to_owned(),
            "hw_probe".to_owned(),
            "code_intel".to_owned(),
            "skills".to_owned(),
            "mcp".to_owned(),
            "terminal".to_owned(),
            "lsp".to_owned(),
            "hooks".to_owned(),
            "artifacts".to_owned(),
            "orchestrator".to_owned(),
            "browser".to_owned(),
        ];
        let handler = Arc::new(DaemonRpcHandler::new(Arc::clone(self)));
        let server = IpcServer::bind(
            endpoint.clone(),
            token.clone(),
            env!("CARGO_PKG_VERSION"),
            capabilities,
            handler,
        )?;
        Ok((server, endpoint, token))
    }

    /// Subscribe `ctx` to [`EventBus`] notifications, replaying from `since_seq` if provided.
    pub async fn subscribe_connection(
        &self,
        ctx: &ConnectionContext,
        since_seq: Option<u64>,
        session_id: Option<SessionId>,
        topics: Vec<EventTopic>,
    ) -> Result<(String, u64), DaemonError> {
        let (mut rx_sub, latest_seq) = self
            .event_bus
            .subscribe(since_seq, session_id, topics)
            .await?;

        let sub_id = format!("sub_{}", Ulid::generate());
        let sub_id_key = sub_id.clone();
        let conn = ctx.clone();
        let map = Arc::clone(&self.subscriptions);

        let handle = tokio::spawn(async move {
            while let Some(env) = rx_sub.recv().await {
                let Ok(val) = serde_json::to_value(&env) else {
                    continue;
                };
                match conn
                    .notify_with_timeout(
                        JsonRpcNotification::new("event", Some(val)),
                        Duration::from_millis(500),
                    )
                    .await
                {
                    Ok(true) => {}
                    Ok(false) => {
                        debug!("slow IPC event subscriber lagged; dropping notification");
                    }
                    Err(_) => break,
                }
            }
            let mut guard = map.lock().await;
            guard.remove(&sub_id_key);
        });

        let mut guard = self.subscriptions.lock().await;
        guard.insert(sub_id.clone(), handle);
        Ok((sub_id, latest_seq))
    }

    /// Cancel an active event subscription by ID.
    pub async fn unsubscribe_connection(&self, subscription_id: &str) -> bool {
        let mut guard = self.subscriptions.lock().await;
        if let Some(handle) = guard.remove(subscription_id) {
            handle.abort();
            true
        } else {
            false
        }
    }

    /// Gracefully shut down runtime sidecars, MCP child processes, subscriptions, and SQLite.
    pub async fn shutdown(&self) {
        self.shutdown_token.cancel();
        {
            let guard = self.downloads.lock().await;
            for dl in guard.values() {
                dl.cancel.cancel();
            }
        }
        {
            let mut guard = self.subscriptions.lock().await;
            for (_, handle) in guard.drain() {
                handle.abort();
            }
        }
        if let Some(handle) = self.log_forwarder.lock().await.take() {
            handle.abort();
        }
        self.pty_manager.close_all();
        if let Some(handle) = self.pty_forwarder.lock().await.take() {
            handle.abort();
        }
        {
            let mut sup = self.runtime_supervisor.lock().await;
            sup.stop().await;
        }
        self.orchestrator.shutdown_all().await;
        self.lsp_pool.shutdown_all().await;
        self.agent.mcp().shutdown_all().await;
        self.browser_manager.close_all().await;
        self.store.shutdown().await;
    }
}

/// Construct a [`Provider`] and [`EndpointConfig`] from a stored endpoint record + keychain secret.
pub fn build_provider_from_record(
    rec: &StoredEndpointRecord,
    secrets: &dyn SecretStore,
) -> Result<(EndpointConfig, Arc<dyn Provider>), DaemonError> {
    let kind = match rec.kind.as_str() {
        "anthropic" => EndpointKind::Anthropic,
        "gemini" => EndpointKind::Gemini,
        _ => EndpointKind::OpenAiCompat,
    };

    let api_key = match rec.key_ref.as_deref() {
        Some(kref) => secrets.get_secret(kref).unwrap_or_else(|err| {
            warn!("failed to read secret '{kref}' from SecretStore: {err}");
            None
        }),
        None => None,
    };

    let is_local = rec
        .routing_json
        .get("is_local")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let default_model = rec
        .routing_json
        .get("default_model")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let models: Vec<String> = serde_json::from_value(rec.models_json.clone()).unwrap_or_default();
    let base_url = if rec.base_url.trim().is_empty() {
        None
    } else {
        Some(rec.base_url.clone())
    };

    let provider: Arc<dyn Provider> = match kind {
        EndpointKind::OpenAiCompat | EndpointKind::Mock => {
            let url = base_url
                .clone()
                .unwrap_or_else(|| "https://api.openai.com".to_owned());
            Arc::new(OpenAiCompatProvider::new(OpenAiCompatConfig {
                id: rec.id.clone(),
                base_url: url,
                api_key,
                llama_cpp_extras: is_local,
                caps: ProviderCaps {
                    tools: true,
                    grammar: false,
                    vision: false,
                    prompt_cache: true,
                    slots: false,
                },
            }))
        }
        EndpointKind::Anthropic => {
            let url = base_url
                .clone()
                .unwrap_or_else(|| "https://api.anthropic.com".to_owned());
            Arc::new(AnthropicProvider::new(AnthropicConfig {
                id: rec.id.clone(),
                base_url: url,
                api_key: api_key.unwrap_or_default(),
            }))
        }
        EndpointKind::Gemini => {
            let url = base_url
                .clone()
                .unwrap_or_else(|| "https://generativelanguage.googleapis.com".to_owned());
            Arc::new(GeminiProvider::new(GeminiConfig {
                id: rec.id.clone(),
                base_url: url,
                api_key: api_key.unwrap_or_default(),
            }))
        }
    };

    let cfg = EndpointConfig {
        id: rec.id.clone(),
        kind,
        base_url,
        key_ref: rec.key_ref.clone(),
        is_local,
        default_model,
        models,
    };
    Ok((cfg, provider))
}

async fn hydrate_providers(store: &Store, router: &ProviderRouter, secrets: &dyn SecretStore) {
    if let Ok(records) = store.list_endpoints().await {
        for rec in records {
            if let Ok((cfg, prov)) = build_provider_from_record(&rec, secrets) {
                router.upsert(cfg, prov);
            }
        }
    }
    if let Ok(Some(policy_val)) = store.load_routing_policy().await
        && let Ok(policy) = serde_json::from_value::<RoutingPolicy>(policy_val)
    {
        router.set_policy(policy);
    }
}
