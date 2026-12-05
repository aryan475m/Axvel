//! JSON-RPC 2.0 request router dispatching every Milestone 1 daemon method.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use axvel_agent::{AgentError, McpServerStatus};
use axvel_code::{RepoMapIndex, SearchOptions, search_workspace};
use axvel_inference::providers::{
    EndpointConfig, EndpointKind, OpenAiCompatConfig, OpenAiCompatProvider, ProviderCaps,
    RoutingPolicy,
};
use axvel_inference::runtime::{KvCacheProfile, RuntimeKind, RuntimeLaunchSpec, RuntimeState};
use axvel_ipc::{ConnectionContext, RpcHandler};
use axvel_protocol::events::{EventTopic, RuntimeStateData};
use axvel_protocol::jsonrpc::RpcMethod;
use axvel_protocol::jsonrpc::{JsonRpcError, JsonRpcRequest, JsonRpcResponse, error_codes};
use axvel_protocol::methods::{
    AckResult, ApprovalRespond, ApprovalRespondParams, CheckpointList, CheckpointListParams,
    CheckpointListResult, CheckpointSummary, CodeRepoMap, CodeRepoMapParams, CodeRepoMapResult,
    CodeSearch, CodeSearchMatch, CodeSearchParams, CodeSearchResult, DaemonDoctor,
    DaemonDoctorResult, DaemonShutdown, DoctorCheck, EventsSubscribe, EventsSubscribeParams,
    EventsSubscribeResult, EventsUnsubscribe, EventsUnsubscribeParams, HwSnapshot,
    InstalledModelDto, McpList, McpListResult, McpRestart, McpRestartParams, McpServerDto,
    ModelListInstalled, ModelListInstalledResult, ModelRecommend, ModelRecommendParams,
    ModelRecommendResult, ProviderEndpointDto, ProviderList, ProviderListResult,
    ProviderSetRouting, ProviderSetRoutingParams, RuntimeList, RuntimeListResult, RuntimeLogs,
    RuntimeLogsResult, RuntimeStart, RuntimeStartParams, RuntimeStatus, RuntimeStatusResult,
    RuntimeStop, SessionCreate, SessionCreateParams, SessionDelete, SessionDeleteParams,
    SessionGet, SessionGetParams, SessionList, SessionListParams, SessionListResult, SessionRename,
    SessionRenameParams, SkillPointerDto, SkillsList, SkillsListResult, SkillsReload,
    SkillsReloadResult, TurnCancel, TurnCancelParams, TurnRewind, TurnRewindParams, TurnSubmit,
    TurnSubmitParams, TurnSubmitResult,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tracing::warn;

use crate::catalog::{load_runtime_catalog, recommend_models};
use crate::service::DaemonService;

/// JSON-RPC handler wired to a [`DaemonService`].
pub struct DaemonRpcHandler {
    service: Arc<DaemonService>,
}

impl DaemonRpcHandler {
    /// Wrap `service` in an [`RpcHandler`].
    #[must_use]
    pub fn new(service: Arc<DaemonService>) -> Self {
        Self { service }
    }

    async fn dispatch(&self, ctx: &ConnectionContext, req: JsonRpcRequest) -> JsonRpcResponse {
        let id = req.id.clone();
        let params = req.params.unwrap_or(Value::Null);

        let result: Result<Value, JsonRpcError> = match req.method.as_str() {
            DaemonShutdown::METHOD => {
                self.service.request_shutdown();
                ok_json(AckResult { ok: true })
            }
            DaemonDoctor::METHOD => self.handle_doctor().await,
            EventsSubscribe::METHOD => match parse_params::<EventsSubscribeParams>(params) {
                Ok(p) => self.handle_events_subscribe(ctx, p).await,
                Err(e) => Err(e),
            },
            EventsUnsubscribe::METHOD => match parse_params::<EventsUnsubscribeParams>(params) {
                Ok(p) => self.handle_events_unsubscribe(p).await,
                Err(e) => Err(e),
            },
            SessionCreate::METHOD => match parse_params::<SessionCreateParams>(params) {
                Ok(p) => self.handle_session_create(p).await,
                Err(e) => Err(e),
            },
            SessionList::METHOD => match parse_params_default::<SessionListParams>(params) {
                Ok(p) => self.handle_session_list(p).await,
                Err(e) => Err(e),
            },
            SessionGet::METHOD => match parse_params::<SessionGetParams>(params) {
                Ok(p) => self.handle_session_get(p).await,
                Err(e) => Err(e),
            },
            SessionRename::METHOD => match parse_params::<SessionRenameParams>(params) {
                Ok(p) => self.handle_session_rename(p).await,
                Err(e) => Err(e),
            },
            SessionDelete::METHOD => match parse_params::<SessionDeleteParams>(params) {
                Ok(p) => self.handle_session_delete(p).await,
                Err(e) => Err(e),
            },
            TurnSubmit::METHOD => match parse_params::<TurnSubmitParams>(params) {
                Ok(p) => self.handle_turn_submit(p).await,
                Err(e) => Err(e),
            },
            TurnCancel::METHOD => match parse_params::<TurnCancelParams>(params) {
                Ok(p) => self.handle_turn_cancel(p).await,
                Err(e) => Err(e),
            },
            TurnRewind::METHOD => match parse_params::<TurnRewindParams>(params) {
                Ok(p) => self.handle_turn_rewind(p).await,
                Err(e) => Err(e),
            },
            ApprovalRespond::METHOD => match parse_params::<ApprovalRespondParams>(params) {
                Ok(p) => self.handle_approval_respond(p),
                Err(e) => Err(e),
            },
            CheckpointList::METHOD => match parse_params::<CheckpointListParams>(params) {
                Ok(p) => self.handle_checkpoint_list(p).await,
                Err(e) => Err(e),
            },
            HwSnapshot::METHOD => {
                let snap = self.service.hw_cache().get_or_probe();
                ok_json(snap)
            }
            CodeSearch::METHOD => match parse_params::<CodeSearchParams>(params) {
                Ok(p) => handle_code_search(p),
                Err(e) => Err(e),
            },
            CodeRepoMap::METHOD => match parse_params::<CodeRepoMapParams>(params) {
                Ok(p) => handle_code_repo_map(p),
                Err(e) => Err(e),
            },
            RuntimeList::METHOD => self.handle_runtime_list(),
            RuntimeStatus::METHOD => self.handle_runtime_status().await,
            RuntimeStart::METHOD => match parse_params::<RuntimeStartParams>(params) {
                Ok(p) => self.handle_runtime_start(p).await,
                Err(e) => Err(e),
            },
            RuntimeStop::METHOD => self.handle_runtime_stop().await,
            RuntimeLogs::METHOD => self.handle_runtime_logs().await,
            ModelRecommend::METHOD => match parse_params_default::<ModelRecommendParams>(params) {
                Ok(p) => self.handle_model_recommend(p),
                Err(e) => Err(e),
            },
            ModelListInstalled::METHOD => self.handle_model_list_installed().await,
            ProviderList::METHOD => self.handle_provider_list(),
            ProviderSetRouting::METHOD => match parse_params::<ProviderSetRoutingParams>(params) {
                Ok(p) => self.handle_provider_set_routing(p),
                Err(e) => Err(e),
            },
            SkillsList::METHOD => self.handle_skills_list(),
            SkillsReload::METHOD => self.handle_skills_reload(),
            McpList::METHOD => self.handle_mcp_list().await,
            McpRestart::METHOD => match parse_params::<McpRestartParams>(params) {
                Ok(p) => self.handle_mcp_restart(p).await,
                Err(e) => Err(e),
            },
            other => Err(JsonRpcError::new(
                error_codes::METHOD_NOT_FOUND,
                format!("unknown RPC method '{other}'"),
                None,
            )),
        };

        match result {
            Ok(val) => JsonRpcResponse::ok(id, val),
            Err(err) => JsonRpcResponse::err(Some(id), err),
        }
    }

    async fn handle_doctor(&self) -> Result<Value, JsonRpcError> {
        let mut checks = Vec::new();
        let db_ok = self.service.store().schema_version().await;
        match db_ok {
            Ok(ver) => checks.push(DoctorCheck {
                name: "sqlite_store".to_owned(),
                ok: true,
                message: format!("SQLite WAL store ready (schema v{ver})"),
            }),
            Err(err) => checks.push(DoctorCheck {
                name: "sqlite_store".to_owned(),
                ok: false,
                message: err.to_string(),
            }),
        }

        let hw = self.service.hw_cache().get_or_probe();
        checks.push(DoctorCheck {
            name: "hardware_probe".to_owned(),
            ok: true,
            message: format!(
                "{} {} · {} logical cores · {} GPU(s) · backend {:?}",
                hw.os,
                hw.arch,
                hw.cpu.logical_cores,
                hw.gpus.len(),
                hw.recommended_backend
            ),
        });

        let providers = self.service.router().list_endpoints();
        checks.push(DoctorCheck {
            name: "providers".to_owned(),
            ok: true,
            message: format!("{} endpoint(s) registered", providers.len()),
        });

        let healthy = checks.iter().all(|c| c.ok);
        ok_json(DaemonDoctorResult { healthy, checks })
    }

    async fn handle_events_subscribe(
        &self,
        ctx: &ConnectionContext,
        params: EventsSubscribeParams,
    ) -> Result<Value, JsonRpcError> {
        let (sub_id, latest_seq) = self
            .service
            .subscribe_connection(ctx, params.since_seq, params.session_id, params.topics)
            .await
            .map_err(internal_err)?;

        ok_json(EventsSubscribeResult {
            subscription_id: sub_id,
            latest_seq,
        })
    }

    async fn handle_events_unsubscribe(
        &self,
        params: EventsUnsubscribeParams,
    ) -> Result<Value, JsonRpcError> {
        let ok = self
            .service
            .unsubscribe_connection(&params.subscription_id)
            .await;
        ok_json(AckResult { ok })
    }

    async fn handle_session_create(
        &self,
        params: SessionCreateParams,
    ) -> Result<Value, JsonRpcError> {
        let title = params.title.unwrap_or_else(|| {
            params
                .workspace
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("workspace")
                .to_owned()
        });
        let session = self
            .service
            .store()
            .create_session(&params.workspace, title, params.mode, params.profile)
            .await
            .map_err(core_to_rpc)?;
        ok_json(session)
    }

    async fn handle_session_list(&self, params: SessionListParams) -> Result<Value, JsonRpcError> {
        let sessions = self
            .service
            .store()
            .list_sessions(params.workspace.as_deref())
            .await
            .map_err(core_to_rpc)?;
        ok_json(SessionListResult { sessions })
    }

    async fn handle_session_get(&self, params: SessionGetParams) -> Result<Value, JsonRpcError> {
        let session = self
            .service
            .store()
            .get_session(&params.session_id)
            .await
            .map_err(core_to_rpc)?;
        ok_json(session)
    }

    async fn handle_session_rename(
        &self,
        params: SessionRenameParams,
    ) -> Result<Value, JsonRpcError> {
        let session = self
            .service
            .store()
            .rename_session(&params.session_id, params.title)
            .await
            .map_err(core_to_rpc)?;
        ok_json(session)
    }

    async fn handle_session_delete(
        &self,
        params: SessionDeleteParams,
    ) -> Result<Value, JsonRpcError> {
        let ok = self
            .service
            .store()
            .delete_session(&params.session_id)
            .await
            .map_err(core_to_rpc)?;
        ok_json(AckResult { ok })
    }

    async fn handle_turn_submit(&self, params: TurnSubmitParams) -> Result<Value, JsonRpcError> {
        let prepared = self
            .service
            .agent()
            .prepare_turn(&params.session_id)
            .await
            .map_err(agent_to_rpc)?;

        let turn_id = prepared.turn.id.clone();
        let turn_id_log = turn_id.clone();
        let agent = self.service.agent().clone();
        let input = params.input;
        tokio::spawn(async move {
            if let Err(err) = agent.execute_prepared_turn(prepared, input).await {
                warn!("agent turn {turn_id_log} ended with error: {err}");
            }
        });

        ok_json(TurnSubmitResult { turn_id })
    }

    async fn handle_turn_cancel(&self, params: TurnCancelParams) -> Result<Value, JsonRpcError> {
        let ok = self.service.agent().cancel_turn(&params.session_id);
        ok_json(AckResult { ok })
    }

    async fn handle_turn_rewind(&self, params: TurnRewindParams) -> Result<Value, JsonRpcError> {
        self.service
            .agent()
            .rewind_chat(&params.session_id, &params.checkpoint_id)
            .await
            .map_err(agent_to_rpc)?;
        ok_json(AckResult { ok: true })
    }

    fn handle_approval_respond(
        &self,
        params: ApprovalRespondParams,
    ) -> Result<Value, JsonRpcError> {
        self.service
            .agent()
            .approvals()
            .respond(params)
            .map_err(agent_to_rpc)?;
        ok_json(AckResult { ok: true })
    }

    async fn handle_checkpoint_list(
        &self,
        params: CheckpointListParams,
    ) -> Result<Value, JsonRpcError> {
        let rows = self
            .service
            .store()
            .list_checkpoints(&params.session_id)
            .await
            .map_err(core_to_rpc)?;
        let checkpoints = rows
            .into_iter()
            .map(|r| CheckpointSummary {
                id: r.id,
                session_id: r.session_id,
                turn_id: r.turn_id,
                git_oid: r.git_oid,
                msg_seq: r.msg_seq,
                kind: r.kind,
                created_at: r.created_at,
            })
            .collect();
        ok_json(CheckpointListResult { checkpoints })
    }

    fn handle_runtime_list(&self) -> Result<Value, JsonRpcError> {
        let runtimes = load_runtime_catalog(self.service.paths().root()).map_err(internal_err)?;
        ok_json(RuntimeListResult { runtimes })
    }

    async fn handle_runtime_status(&self) -> Result<Value, JsonRpcError> {
        let sup = self.service.runtime_supervisor().lock().await;
        ok_json(runtime_status_dto(&sup))
    }

    async fn handle_runtime_start(
        &self,
        params: RuntimeStartParams,
    ) -> Result<Value, JsonRpcError> {
        let kind = match params.id.as_str() {
            "ovms" => RuntimeKind::Ovms,
            _ => RuntimeKind::LlamaServer,
        };
        let binary_path = params
            .binary_path
            .unwrap_or_else(|| PathBuf::from(&params.id));
        let model_name = params.model_id.unwrap_or_else(|| {
            params
                .model_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("local-model")
                .to_owned()
        });
        let kv_profile = match params.profile.as_deref() {
            Some("q8_0") => KvCacheProfile::Q8_0,
            Some("q4_0") => KvCacheProfile::Q4_0,
            Some(other) if other.starts_with("turbo") => {
                KvCacheProfile::TurboQuant(other.to_owned())
            }
            _ => KvCacheProfile::F16,
        };

        let spec = RuntimeLaunchSpec {
            id: params.id.clone(),
            kind,
            binary_path,
            model_path: params.model_path,
            model_name: model_name.clone(),
            host: "127.0.0.1".to_owned(),
            port: 0,
            ctx_size: params
                .ctx_size
                .unwrap_or(self.service.config().context.context_window),
            parallel_slots: self.service.config().inference.parallel_slots.max(1),
            kv_profile,
            extra_args: Vec::new(),
        };

        let mut sup = self.service.runtime_supervisor().lock().await;
        let base_url = sup
            .start(spec)
            .await
            .map_err(|e| JsonRpcError::new(error_codes::PROVIDER_ERROR, e.to_string(), None))?;
        let status = runtime_status_dto(&sup);
        drop(sup);

        let provider = Arc::new(OpenAiCompatProvider::new(OpenAiCompatConfig {
            id: params.id.clone(),
            base_url: base_url.clone(),
            api_key: None,
            llama_cpp_extras: kind == RuntimeKind::LlamaServer,
            caps: ProviderCaps {
                tools: true,
                grammar: kind == RuntimeKind::LlamaServer,
                vision: false,
                prompt_cache: true,
                slots: kind == RuntimeKind::LlamaServer,
            },
        }));
        self.service.router().upsert(
            EndpointConfig {
                id: params.id.clone(),
                kind: EndpointKind::OpenAiCompat,
                base_url: Some(base_url.clone()),
                key_ref: None,
                is_local: true,
                default_model: Some(model_name.clone()),
                models: vec![model_name],
            },
            provider,
        );

        let ev_payload = serde_json::to_value(RuntimeStateData {
            runtime_id: params.id,
            state: "ready".to_owned(),
            detail: Some(base_url),
        })
        .map_err(internal_err)?;
        let _ = self
            .service
            .event_bus()
            .publish(None, EventTopic::RuntimeState, ev_payload)
            .await;

        ok_json(status)
    }

    async fn handle_runtime_stop(&self) -> Result<Value, JsonRpcError> {
        let mut sup = self.service.runtime_supervisor().lock().await;
        sup.stop().await;
        drop(sup);
        let ev_payload = serde_json::to_value(RuntimeStateData {
            runtime_id: "active".to_owned(),
            state: "stopped".to_owned(),
            detail: None,
        })
        .map_err(internal_err)?;
        let _ = self
            .service
            .event_bus()
            .publish(None, EventTopic::RuntimeState, ev_payload)
            .await;
        ok_json(AckResult { ok: true })
    }

    async fn handle_runtime_logs(&self) -> Result<Value, JsonRpcError> {
        let sup = self.service.runtime_supervisor().lock().await;
        ok_json(RuntimeLogsResult { lines: sup.logs() })
    }

    fn handle_model_recommend(&self, params: ModelRecommendParams) -> Result<Value, JsonRpcError> {
        let hw = self.service.hw_cache().get_or_probe();
        let recommendations = recommend_models(
            self.service.paths().root(),
            &hw,
            params.role.as_deref(),
            params.ctx.unwrap_or(8192),
        )
        .map_err(internal_err)?;
        ok_json(ModelRecommendResult { recommendations })
    }

    async fn handle_model_list_installed(&self) -> Result<Value, JsonRpcError> {
        let rows = self
            .service
            .store()
            .list_installed_models()
            .await
            .map_err(core_to_rpc)?;
        let models = rows
            .into_iter()
            .map(|r| InstalledModelDto {
                id: r.id,
                repo: r.repo,
                file: r.file,
                path: r.path,
                sha256: r.sha256,
                bytes: r.bytes,
                format: r.format,
                quant: r.quant,
            })
            .collect();
        ok_json(ModelListInstalledResult { models })
    }

    fn handle_provider_list(&self) -> Result<Value, JsonRpcError> {
        let providers = self
            .service
            .router()
            .list_endpoints()
            .into_iter()
            .map(|ep| ProviderEndpointDto {
                id: ep.id,
                kind: match ep.kind {
                    EndpointKind::OpenAiCompat => "open_ai_compat".to_owned(),
                    EndpointKind::Anthropic => "anthropic".to_owned(),
                    EndpointKind::Gemini => "gemini".to_owned(),
                    EndpointKind::Mock => "mock".to_owned(),
                },
                base_url: ep.base_url,
                is_local: ep.is_local,
                default_model: ep.default_model,
                models: ep.models,
                healthy: ep.healthy,
                ewma_latency_ms: ep.ewma_latency_ms,
            })
            .collect();
        ok_json(ProviderListResult { providers })
    }

    fn handle_provider_set_routing(
        &self,
        params: ProviderSetRoutingParams,
    ) -> Result<Value, JsonRpcError> {
        let policy: RoutingPolicy = serde_json::from_value(params.policy)
            .map_err(|e| JsonRpcError::new(error_codes::INVALID_PARAMS, e.to_string(), None))?;
        self.service.router().set_policy(policy);
        ok_json(AckResult { ok: true })
    }

    fn handle_skills_list(&self) -> Result<Value, JsonRpcError> {
        let guard = self
            .service
            .agent()
            .skills()
            .read()
            .map_err(|_| internal_err("skill registry lock poisoned"))?;
        let skills = guard
            .pointers()
            .into_iter()
            .map(|p| SkillPointerDto {
                name: p.name,
                trigger: p.trigger,
                source_path: p.source_path,
            })
            .collect();
        ok_json(SkillsListResult { skills })
    }

    fn handle_skills_reload(&self) -> Result<Value, JsonRpcError> {
        let mut guard = self
            .service
            .agent()
            .skills()
            .write()
            .map_err(|_| internal_err("skill registry lock poisoned"))?;
        let diff = guard.reload().map_err(agent_to_rpc)?;
        ok_json(SkillsReloadResult {
            added: diff.added,
            updated: diff.updated,
            removed: diff.removed,
        })
    }

    async fn handle_mcp_list(&self) -> Result<Value, JsonRpcError> {
        let servers: Vec<McpServerStatus> = self.service.agent().mcp().list_servers().await;
        let dtos = servers
            .into_iter()
            .map(|s| McpServerDto {
                name: s.name,
                transport_kind: s.transport_kind,
                connected: s.connected,
                schema_version: s.schema_version,
                tool_count: s.tool_count,
                last_error: s.last_error,
            })
            .collect();
        ok_json(McpListResult { servers: dtos })
    }

    async fn handle_mcp_restart(&self, params: McpRestartParams) -> Result<Value, JsonRpcError> {
        self.service
            .agent()
            .mcp()
            .restart(&params.server)
            .await
            .map_err(agent_to_rpc)?;
        ok_json(AckResult { ok: true })
    }
}

impl RpcHandler for DaemonRpcHandler {
    fn handle<'a>(
        &'a self,
        ctx: &'a ConnectionContext,
        req: JsonRpcRequest,
    ) -> Pin<Box<dyn Future<Output = JsonRpcResponse> + Send + 'a>> {
        Box::pin(self.dispatch(ctx, req))
    }
}

fn handle_code_search(params: CodeSearchParams) -> Result<Value, JsonRpcError> {
    let mut opts = SearchOptions::new(params.pattern);
    opts.glob = params.glob;
    opts.case_insensitive = params.case_insensitive;
    opts.max_matches = params.max_matches.unwrap_or(100);
    let matches = search_workspace(&params.workspace, &opts).map_err(internal_err)?;
    let out = matches
        .into_iter()
        .map(|m| CodeSearchMatch {
            path: m.path,
            line: m.line,
            text: m.text,
        })
        .collect();
    ok_json(CodeSearchResult { matches: out })
}

fn handle_code_repo_map(params: CodeRepoMapParams) -> Result<Value, JsonRpcError> {
    let (index, stats) = RepoMapIndex::build(&params.workspace).map_err(internal_err)?;
    let repo_map = index.render(&params.focus, params.budget.unwrap_or(2048));
    ok_json(CodeRepoMapResult {
        repo_map,
        file_count: stats.total_files,
    })
}

fn runtime_status_dto(sup: &axvel_inference::runtime::RuntimeSupervisor) -> RuntimeStatusResult {
    let (state, base_url, detail) = match sup.state() {
        RuntimeState::Stopped => ("stopped".to_owned(), None, None),
        RuntimeState::Starting => ("starting".to_owned(), None, None),
        RuntimeState::Ready { base_url } => ("ready".to_owned(), Some(base_url), None),
        RuntimeState::Failed { reason } => ("failed".to_owned(), None, Some(reason)),
    };
    RuntimeStatusResult {
        state,
        base_url,
        detail,
        port: sup.port(),
        effective_kv_profile: sup
            .kv_resolution()
            .map(|k| k.effective.as_cache_type().to_owned()),
    }
}

fn parse_params<T: DeserializeOwned>(params: Value) -> Result<T, JsonRpcError> {
    serde_json::from_value(params)
        .map_err(|e| JsonRpcError::new(error_codes::INVALID_PARAMS, e.to_string(), None))
}

fn parse_params_default<T: DeserializeOwned + Default>(params: Value) -> Result<T, JsonRpcError> {
    if params.is_null() {
        return Ok(T::default());
    }
    parse_params(params)
}

fn ok_json<T: Serialize>(val: T) -> Result<Value, JsonRpcError> {
    serde_json::to_value(val).map_err(internal_err)
}

fn internal_err(err: impl std::fmt::Display) -> JsonRpcError {
    JsonRpcError::new(error_codes::INTERNAL_ERROR, err.to_string(), None)
}

fn core_to_rpc(err: axvel_core::CoreError) -> JsonRpcError {
    let code = match err {
        axvel_core::CoreError::NotFound(_) => error_codes::NOT_FOUND,
        _ => error_codes::INTERNAL_ERROR,
    };
    JsonRpcError::new(code, err.to_string(), None)
}

fn agent_to_rpc(err: AgentError) -> JsonRpcError {
    let code = match &err {
        AgentError::PolicyDenied(_) | AgentError::ApprovalDenied(_) => error_codes::POLICY_DENIED,
        AgentError::SessionBusy(_) => error_codes::BUSY,
        AgentError::Cancelled | AgentError::ApprovalCancelled => error_codes::CANCELLED,
        AgentError::Provider(_) => error_codes::PROVIDER_ERROR,
        AgentError::Tool(axvel_agent::ToolError::NotFound(_)) => error_codes::NOT_FOUND,
        AgentError::Core(axvel_core::CoreError::NotFound(_)) => error_codes::NOT_FOUND,
        _ => error_codes::INTERNAL_ERROR,
    };
    JsonRpcError::new(code, err.to_string(), None)
}
