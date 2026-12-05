//! Embeddable daemon service wiring `axvel-core`, `axvel-ipc`, `axvel-inference`,
//! and `axvel-agent`.

use std::collections::HashMap;
use std::sync::Arc;

use axvel_agent::{
    AgentRunner, ApprovalBroker, McpHost, PolicyConfig, PolicyEngine, SkillRegistry, ToolRegistry,
};
use axvel_core::{AxvelConfig, AxvelPaths, BlobStore, EventBus, Store};
use axvel_inference::hw::HardwareProbeCache;
use axvel_inference::providers::{ProviderRouter, RoutingPolicy};
use axvel_inference::runtime::RuntimeSupervisor;
use axvel_ipc::{AuthToken, ConnectionContext, IpcEndpoint, IpcServer, load_or_create_token};
use axvel_protocol::events::EventTopic;
use axvel_protocol::ids::SessionId;
use axvel_protocol::jsonrpc::JsonRpcNotification;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use ulid::Ulid;

use crate::error::DaemonError;
use crate::rpc::DaemonRpcHandler;

/// Optional wiring overrides when constructing [`DaemonService`].
#[derive(Default)]
pub struct DaemonOptions {
    /// Pre-populated provider router (defaults to an empty `PreferLocal` router).
    pub router: Option<Arc<ProviderRouter>>,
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
    runtime_supervisor: Arc<Mutex<RuntimeSupervisor>>,
    agent: AgentRunner,
    subscriptions: Arc<Mutex<HashMap<String, JoinHandle<()>>>>,
    shutdown_token: CancellationToken,
    socket_name: String,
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
        let blobs = BlobStore::new(paths.blobs_dir())?;
        let event_bus = EventBus::new(store.clone(), config.storage.event_log_max_rows);
        let hw_cache = Arc::new(HardwareProbeCache::new());
        let router = opts
            .router
            .unwrap_or_else(|| Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal)));
        let runtime_supervisor = Arc::new(Mutex::new(RuntimeSupervisor::default()));

        let mut policy_engine = PolicyEngine::new(opts.policy);
        if let Some(ref ws) = opts.workspace {
            let _ = policy_engine.load_project_rules(ws);
        }
        let policy = Arc::new(std::sync::RwLock::new(policy_engine));
        let approvals = Arc::new(ApprovalBroker::new());
        let skills = Arc::new(std::sync::RwLock::new(SkillRegistry::discover(
            Some(paths.root()),
            opts.workspace.as_deref(),
        )?));
        let mcp = Arc::new(McpHost::new());
        let tools = Arc::new(ToolRegistry::standard());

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
        );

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
            runtime_supervisor,
            agent,
            subscriptions: Arc::new(Mutex::new(HashMap::new())),
            shutdown_token: CancellationToken::new(),
            socket_name,
        })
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

    /// Borrow supervised sidecar runtime manager.
    #[must_use]
    pub fn runtime_supervisor(&self) -> &Arc<Mutex<RuntimeSupervisor>> {
        &self.runtime_supervisor
    }

    /// Borrow multi-turn agent runner.
    #[must_use]
    pub fn agent(&self) -> &AgentRunner {
        &self.agent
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
                if conn
                    .notify(JsonRpcNotification::new("event", Some(val)))
                    .await
                    .is_err()
                {
                    break;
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
            let mut guard = self.subscriptions.lock().await;
            for (_, handle) in guard.drain() {
                handle.abort();
            }
        }
        {
            let mut sup = self.runtime_supervisor.lock().await;
            sup.stop().await;
        }
        self.agent.mcp().shutdown_all().await;
        self.store.shutdown().await;
    }
}
