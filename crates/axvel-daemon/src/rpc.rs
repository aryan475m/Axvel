//! JSON-RPC 2.0 request router dispatching every Milestone 1 daemon method.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use axvel_agent::{AgentError, ApprovePolicy, McpServerStatus};
use axvel_code::{RepoMapIndex, SearchOptions, search_workspace};
use axvel_core::{InstalledModelRecord, StoredEndpointRecord};
use axvel_inference::models::{
    DownloadProgress, DownloadRequest, compute_file_sha256, download_with_resume,
    resolve_hf_lfs_sha256,
};
use axvel_inference::providers::{
    EndpointConfig, EndpointKind, OpenAiCompatConfig, OpenAiCompatProvider, ProviderCaps,
    RoutingPolicy,
};
use axvel_inference::runtime::{KvCacheProfile, RuntimeKind, RuntimeLaunchSpec, RuntimeState};
use axvel_ipc::{ConnectionContext, RpcHandler};
use axvel_protocol::events::{DownloadProgressData, EventTopic, RuntimeStateData};
use axvel_protocol::ids::ModelId;
use axvel_protocol::jsonrpc::RpcMethod;
use axvel_protocol::jsonrpc::{JsonRpcError, JsonRpcRequest, JsonRpcResponse, error_codes};
use axvel_protocol::methods::{
    AckResult, ApprovalRespond, ApprovalRespondParams, AutonomyLevel, CheckpointCreate,
    CheckpointCreateParams, CheckpointDiff, CheckpointDiffParams, CheckpointList,
    CheckpointListParams, CheckpointListResult, CheckpointSummary, CodeRepoMap, CodeRepoMapParams,
    CodeRepoMapResult, CodeSearch, CodeSearchMatch, CodeSearchParams, CodeSearchResult,
    DaemonDoctor, DaemonDoctorResult, DaemonShutdown, DoctorCheck, DownloadStatusDto,
    EventsSubscribe, EventsSubscribeParams, EventsSubscribeResult, EventsUnsubscribe,
    EventsUnsubscribeParams, GitStatus, GitStatusParams, GitWorktreeAttach,
    GitWorktreeAttachParams, GitWorktreeCreate, GitWorktreeCreateParams, GitWorktreeCreateResult,
    GitWorktreeList, GitWorktreeListParams, GitWorktreeListResult, GitWorktreeRemove,
    GitWorktreeRemoveParams, HwSnapshot, InstalledModelDto, McpList, McpListResult, McpRestart,
    McpRestartParams, McpServerDto, ModelCancelDownload, ModelCancelDownloadParams, ModelDownload,
    ModelDownloadParams, ModelDownloadResult, ModelDownloads, ModelDownloadsResult,
    ModelListInstalled, ModelListInstalledResult, ModelRecommend, ModelRecommendParams,
    ModelRecommendResult, PolicyGet, PolicyGetParams, PolicySet, PolicySetParams,
    PolicyStatusResult, ProviderEndpointDto, ProviderGetRouting, ProviderGetRoutingResult,
    ProviderList, ProviderListResult, ProviderRemove, ProviderRemoveParams, ProviderSetRouting,
    ProviderSetRoutingParams, ProviderTest, ProviderTestParams, ProviderTestResult, ProviderUpsert,
    ProviderUpsertParams, RuntimeList, RuntimeListResult, RuntimeLogs, RuntimeLogsResult,
    RuntimeRestart, RuntimeStart, RuntimeStartParams, RuntimeStatus, RuntimeStatusResult,
    RuntimeStop, SessionCreate, SessionCreateParams, SessionDelete, SessionDeleteParams,
    SessionGet, SessionGetParams, SessionList, SessionListParams, SessionListResult,
    SessionMessageDto, SessionMessages, SessionMessagesParams, SessionMessagesResult,
    SessionRename, SessionRenameParams, SessionUpdate, SessionUpdateParams, SkillPointerDto,
    SkillsList, SkillsListResult, SkillsReload, SkillsReloadResult, TurnCancel, TurnCancelParams,
    TurnRewind, TurnRewindParams, TurnSubmit, TurnSubmitParams, TurnSubmitResult,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::warn;
use ulid::Ulid;

use crate::catalog::{load_runtime_catalog, recommend_models};
use crate::git::{
    git_status, git_working_tree_diff, git_worktree_create, git_worktree_list, git_worktree_remove,
};
use crate::service::{DaemonService, TrackedDownload, build_provider_from_record};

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
            SessionUpdate::METHOD => match parse_params::<SessionUpdateParams>(params) {
                Ok(p) => self.handle_session_update(p).await,
                Err(e) => Err(e),
            },
            SessionMessages::METHOD => match parse_params::<SessionMessagesParams>(params) {
                Ok(p) => self.handle_session_messages(p).await,
                Err(e) => Err(e),
            },
            SessionDelete::METHOD => match parse_params::<SessionDeleteParams>(params) {
                Ok(p) => self.handle_session_delete(p).await,
                Err(e) => Err(e),
            },
            PolicyGet::METHOD => match parse_params_default::<PolicyGetParams>(params) {
                Ok(p) => self.handle_policy_get(p),
                Err(e) => Err(e),
            },
            PolicySet::METHOD => match parse_params::<PolicySetParams>(params) {
                Ok(p) => self.handle_policy_set(p),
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
            CheckpointCreate::METHOD => match parse_params::<CheckpointCreateParams>(params) {
                Ok(p) => self.handle_checkpoint_create(p).await,
                Err(e) => Err(e),
            },
            CheckpointDiff::METHOD => match parse_params::<CheckpointDiffParams>(params) {
                Ok(p) => self.handle_checkpoint_diff(p).await,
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
            RuntimeRestart::METHOD => self.handle_runtime_restart().await,
            RuntimeLogs::METHOD => self.handle_runtime_logs().await,
            ModelRecommend::METHOD => match parse_params_default::<ModelRecommendParams>(params) {
                Ok(p) => self.handle_model_recommend(p),
                Err(e) => Err(e),
            },
            ModelListInstalled::METHOD => self.handle_model_list_installed().await,
            ModelDownload::METHOD => match parse_params::<ModelDownloadParams>(params) {
                Ok(p) => self.handle_model_download(p).await,
                Err(e) => Err(e),
            },
            ModelCancelDownload::METHOD => {
                match parse_params::<ModelCancelDownloadParams>(params) {
                    Ok(p) => self.handle_model_cancel_download(p).await,
                    Err(e) => Err(e),
                }
            }
            ModelDownloads::METHOD => self.handle_model_downloads().await,
            ProviderList::METHOD => self.handle_provider_list(),
            ProviderUpsert::METHOD => match parse_params::<ProviderUpsertParams>(params) {
                Ok(p) => self.handle_provider_upsert(p).await,
                Err(e) => Err(e),
            },
            ProviderRemove::METHOD => match parse_params::<ProviderRemoveParams>(params) {
                Ok(p) => self.handle_provider_remove(p).await,
                Err(e) => Err(e),
            },
            ProviderTest::METHOD => match parse_params::<ProviderTestParams>(params) {
                Ok(p) => self.handle_provider_test(p).await,
                Err(e) => Err(e),
            },
            ProviderGetRouting::METHOD => self.handle_provider_get_routing(),
            ProviderSetRouting::METHOD => match parse_params::<ProviderSetRoutingParams>(params) {
                Ok(p) => self.handle_provider_set_routing(p).await,
                Err(e) => Err(e),
            },
            GitStatus::METHOD => match parse_params::<GitStatusParams>(params) {
                Ok(p) => self.handle_git_status(p).await,
                Err(e) => Err(e),
            },
            GitWorktreeList::METHOD => match parse_params::<GitWorktreeListParams>(params) {
                Ok(p) => self.handle_git_worktree_list(p).await,
                Err(e) => Err(e),
            },
            GitWorktreeCreate::METHOD => match parse_params::<GitWorktreeCreateParams>(params) {
                Ok(p) => self.handle_git_worktree_create(p).await,
                Err(e) => Err(e),
            },
            GitWorktreeAttach::METHOD => match parse_params::<GitWorktreeAttachParams>(params) {
                Ok(p) => self.handle_git_worktree_attach(p).await,
                Err(e) => Err(e),
            },
            GitWorktreeRemove::METHOD => match parse_params::<GitWorktreeRemoveParams>(params) {
                Ok(p) => self.handle_git_worktree_remove(p).await,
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

    async fn handle_session_update(
        &self,
        params: SessionUpdateParams,
    ) -> Result<Value, JsonRpcError> {
        let profile_arg = if params.clear_profile {
            Some(None)
        } else {
            params.profile.map(Some)
        };
        let session = self
            .service
            .store()
            .update_session(&params.session_id, params.mode, profile_arg)
            .await
            .map_err(core_to_rpc)?;
        ok_json(session)
    }

    async fn handle_session_messages(
        &self,
        params: SessionMessagesParams,
    ) -> Result<Value, JsonRpcError> {
        let _ = self
            .service
            .store()
            .get_session(&params.session_id)
            .await
            .map_err(core_to_rpc)?;
        let rows = self
            .service
            .store()
            .list_messages(&params.session_id, 0, 10_000)
            .await
            .map_err(core_to_rpc)?;
        let messages = rows
            .into_iter()
            .map(|r| SessionMessageDto {
                seq: r.seq,
                role: r.role,
                content: r.content_json,
                turn_id: r.turn_id,
            })
            .collect();
        ok_json(SessionMessagesResult { messages })
    }

    fn handle_policy_get(&self, params: PolicyGetParams) -> Result<Value, JsonRpcError> {
        let policy = self
            .service
            .agent()
            .policy()
            .read()
            .map_err(|_| internal_err("policy lock poisoned"))?;
        let eff = policy.effective_approve_policy(params.session_id.as_ref());
        ok_json(PolicyStatusResult {
            autonomy: AutonomyLevel::from(eff),
            rules_count: policy.rule_count(),
        })
    }

    fn handle_policy_set(&self, params: PolicySetParams) -> Result<Value, JsonRpcError> {
        let mut policy = self
            .service
            .agent()
            .policy()
            .write()
            .map_err(|_| internal_err("policy lock poisoned"))?;
        let approve = ApprovePolicy::from(params.autonomy);
        if let Some(sid) = params.session_id {
            policy.set_session_approve_policy(sid, approve);
        } else {
            policy.set_approve_policy(approve);
        }
        ok_json(PolicyStatusResult {
            autonomy: params.autonomy,
            rules_count: policy.rule_count(),
        })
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
            .rewind(&params.session_id, &params.checkpoint_id, params.scope)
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

    async fn handle_checkpoint_create(
        &self,
        params: CheckpointCreateParams,
    ) -> Result<Value, JsonRpcError> {
        let cp = self
            .service
            .agent()
            .create_manual_checkpoint(&params.session_id)
            .await
            .map_err(agent_to_rpc)?;
        ok_json(CheckpointSummary {
            id: cp.id,
            session_id: cp.session_id,
            turn_id: cp.turn_id,
            git_oid: cp.git_oid,
            msg_seq: cp.msg_seq,
            kind: cp.kind,
            created_at: cp.created_at,
        })
    }

    async fn handle_checkpoint_diff(
        &self,
        params: CheckpointDiffParams,
    ) -> Result<Value, JsonRpcError> {
        let mut diff = self
            .service
            .agent()
            .diff_session(
                &params.session_id,
                params.checkpoint_id.as_ref(),
                params.against.as_ref(),
            )
            .await
            .map_err(agent_to_rpc)?;

        // If the session has no snapshot diff yet, fall back to live Git working tree diff.
        if diff.files.is_empty()
            && params.checkpoint_id.is_none()
            && params.against.is_none()
            && let Ok(session) = self.service.store().get_session(&params.session_id).await
            && let Ok(git_diff) = git_working_tree_diff(&session.workspace_root).await
        {
            diff = git_diff;
        }
        ok_json(diff)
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

    async fn handle_runtime_restart(&self) -> Result<Value, JsonRpcError> {
        let last_spec = {
            let sup = self.service.runtime_supervisor().lock().await;
            sup.last_spec().cloned()
        };
        let Some(mut spec) = last_spec else {
            return Err(JsonRpcError::new(
                error_codes::NOT_FOUND,
                "no previous runtime launch spec to restart".to_owned(),
                None,
            ));
        };
        spec.port = 0;

        let mut sup = self.service.runtime_supervisor().lock().await;
        let base_url = sup
            .start(spec.clone())
            .await
            .map_err(|e| JsonRpcError::new(error_codes::PROVIDER_ERROR, e.to_string(), None))?;
        let status = runtime_status_dto(&sup);
        drop(sup);

        let provider = Arc::new(OpenAiCompatProvider::new(OpenAiCompatConfig {
            id: spec.id.clone(),
            base_url: base_url.clone(),
            api_key: None,
            llama_cpp_extras: spec.kind == RuntimeKind::LlamaServer,
            caps: ProviderCaps {
                tools: true,
                grammar: spec.kind == RuntimeKind::LlamaServer,
                vision: false,
                prompt_cache: true,
                slots: spec.kind == RuntimeKind::LlamaServer,
            },
        }));
        self.service.router().upsert(
            EndpointConfig {
                id: spec.id.clone(),
                kind: EndpointKind::OpenAiCompat,
                base_url: Some(base_url.clone()),
                key_ref: None,
                is_local: true,
                default_model: Some(spec.model_name.clone()),
                models: vec![spec.model_name],
            },
            provider,
        );

        if let Ok(ev_payload) = serde_json::to_value(RuntimeStateData {
            runtime_id: spec.id,
            state: "ready".to_owned(),
            detail: Some(base_url),
        }) {
            let _ = self
                .service
                .event_bus()
                .publish(None, EventTopic::RuntimeState, ev_payload)
                .await;
        }
        ok_json(status)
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

    async fn handle_model_download(
        &self,
        params: ModelDownloadParams,
    ) -> Result<Value, JsonRpcError> {
        let repo = params.repo.trim().to_owned();
        let file = params.file.trim().to_owned();
        if repo.is_empty() || file.is_empty() {
            return Err(JsonRpcError::new(
                error_codes::INVALID_PARAMS,
                "repo and file must be non-empty".to_owned(),
                None,
            ));
        }

        let clean_file_name = std::path::Path::new(&file)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&file)
            .to_owned();
        let repo_slug = repo.replace(['/', '\\'], "__");
        let dest_path = self
            .service
            .paths()
            .models_dir()
            .join(repo_slug)
            .join(&clean_file_name);
        let download_id = format!("dl_{}", Ulid::generate());
        let cancel = CancellationToken::new();
        let url = params
            .url
            .clone()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| format!("https://huggingface.co/{repo}/resolve/main/{file}"));
        let format_str = params.format.clone().unwrap_or_else(|| "gguf".to_owned());

        let initial_status = DownloadStatusDto {
            download_id: download_id.clone(),
            repo: repo.clone(),
            file: clean_file_name.clone(),
            dest_path: dest_path.clone(),
            bytes_done: 0,
            total_bytes: None,
            rate: 0.0,
            status: "downloading".to_owned(),
            error: None,
        };
        {
            let mut map = self.service.downloads().lock().await;
            map.insert(
                download_id.clone(),
                TrackedDownload {
                    status: initial_status.clone(),
                    cancel: cancel.clone(),
                },
            );
        }

        let service = Arc::clone(&self.service);
        let dl_id = download_id.clone();
        let dest_clone = dest_path.clone();
        let model_id_opt = params.id.clone();
        let quant_opt = params.quant.clone();
        let sha_override = params.sha256.clone();

        tokio::spawn(async move {
            let expected_sha = match sha_override.filter(|s| !s.trim().is_empty()) {
                Some(s) => Ok(s.trim().to_ascii_lowercase()),
                None => resolve_hf_lfs_sha256(service.http_client(), &repo, &file).await,
            };

            let sha = match expected_sha {
                Ok(s) => s,
                Err(err) => {
                    update_download_terminal(
                        &service,
                        &dl_id,
                        &repo,
                        &clean_file_name,
                        "failed",
                        0,
                        None,
                        0.0,
                        Some(err.to_string()),
                    )
                    .await;
                    return;
                }
            };

            let (prog_tx, mut prog_rx) = mpsc::channel::<DownloadProgress>(32);
            let prog_svc = Arc::clone(&service);
            let prog_dl_id = dl_id.clone();
            let prog_repo = repo.clone();
            let prog_file = clean_file_name.clone();
            let prog_task = tokio::spawn(async move {
                while let Some(p) = prog_rx.recv().await {
                    {
                        let mut map = prog_svc.downloads().lock().await;
                        if let Some(entry) = map.get_mut(&prog_dl_id) {
                            entry.status.bytes_done = p.bytes_done;
                            entry.status.total_bytes = p.total_bytes;
                            entry.status.rate = p.bytes_per_sec;
                            entry.status.status = "downloading".to_owned();
                        }
                    }
                    if let Ok(payload) = serde_json::to_value(DownloadProgressData {
                        download_id: prog_dl_id.clone(),
                        repo: prog_repo.clone(),
                        file: prog_file.clone(),
                        status: "downloading".to_owned(),
                        bytes: p.bytes_done,
                        total: p.total_bytes,
                        rate: p.bytes_per_sec,
                        error: None,
                    }) {
                        let _ = prog_svc
                            .event_bus()
                            .publish(None, EventTopic::DownloadProgress, payload)
                            .await;
                    }
                }
            });

            let res = download_with_resume(
                service.http_client(),
                DownloadRequest {
                    url,
                    dest_path: dest_clone.clone(),
                    expected_sha256: sha,
                    chunks: service.config().inference.download_chunks.max(1),
                    progress_tx: Some(prog_tx),
                },
                cancel.clone(),
            )
            .await;

            let _ = prog_task.await;

            match res {
                Ok(final_path) => {
                    let meta_bytes = tokio::fs::metadata(&final_path)
                        .await
                        .map(|m| m.len())
                        .unwrap_or(0);
                    let final_sha = compute_file_sha256(&final_path).await.unwrap_or_default();
                    let raw_id =
                        model_id_opt.unwrap_or_else(|| format!("mdl_{}", Ulid::generate()));
                    let parsed_id: ModelId = raw_id.parse().unwrap_or_else(|_| ModelId::new());
                    let _ = service
                        .store()
                        .upsert_installed_model(InstalledModelRecord {
                            id: parsed_id,
                            repo: repo.clone(),
                            file: clean_file_name.clone(),
                            path: final_path,
                            sha256: final_sha,
                            bytes: meta_bytes,
                            format: format_str,
                            quant: quant_opt,
                            meta_json: json!({}),
                        })
                        .await;
                    update_download_terminal(
                        &service,
                        &dl_id,
                        &repo,
                        &clean_file_name,
                        "completed",
                        meta_bytes,
                        Some(meta_bytes),
                        0.0,
                        None,
                    )
                    .await;
                }
                Err(err) => {
                    let status = if matches!(err, axvel_inference::models::ModelError::Cancelled) {
                        "cancelled"
                    } else {
                        "failed"
                    };
                    let err_msg = if status == "cancelled" {
                        None
                    } else {
                        Some(err.to_string())
                    };
                    update_download_terminal(
                        &service,
                        &dl_id,
                        &repo,
                        &clean_file_name,
                        status,
                        0,
                        None,
                        0.0,
                        err_msg,
                    )
                    .await;
                }
            }
        });

        ok_json(ModelDownloadResult {
            download_id,
            dest_path,
            status: "downloading".to_owned(),
        })
    }

    async fn handle_model_cancel_download(
        &self,
        params: ModelCancelDownloadParams,
    ) -> Result<Value, JsonRpcError> {
        let mut map = self.service.downloads().lock().await;
        if let Some(entry) = map.get_mut(&params.download_id) {
            entry.cancel.cancel();
            entry.status.status = "cancelled".to_owned();
            return ok_json(AckResult { ok: true });
        }
        ok_json(AckResult { ok: false })
    }

    async fn handle_model_downloads(&self) -> Result<Value, JsonRpcError> {
        let map = self.service.downloads().lock().await;
        let downloads = map.values().map(|d| d.status.clone()).collect();
        ok_json(ModelDownloadsResult { downloads })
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
                has_api_key: ep.has_api_key,
            })
            .collect();
        ok_json(ProviderListResult { providers })
    }

    async fn handle_provider_upsert(
        &self,
        params: ProviderUpsertParams,
    ) -> Result<Value, JsonRpcError> {
        let id = params.id.trim().to_owned();
        if id.is_empty() || id == "__routing__" {
            return Err(JsonRpcError::new(
                error_codes::INVALID_PARAMS,
                "invalid provider id".to_owned(),
                None,
            ));
        }

        let existing_cfg = self.service.router().get_endpoint_config(&id);
        let key_ref_name = format!("provider:{id}:api_key");
        let key_ref = if let Some(raw_key) = params.api_key.as_deref() {
            let trimmed = raw_key.trim();
            if !trimmed.is_empty() {
                self.service
                    .secrets()
                    .set_secret(&key_ref_name, trimmed)
                    .map_err(|e| internal_err(format!("secret store write failed: {e}")))?;
                Some(key_ref_name)
            } else {
                existing_cfg.and_then(|c| c.key_ref)
            }
        } else {
            existing_cfg.and_then(|c| c.key_ref)
        };

        let kind_norm = match params.kind.trim().to_ascii_lowercase().as_str() {
            "anthropic" => "anthropic",
            "gemini" => "gemini",
            _ => "open_ai_compat",
        };
        let default_base = match kind_norm {
            "anthropic" => "https://api.anthropic.com",
            "gemini" => "https://generativelanguage.googleapis.com",
            _ => "https://api.openai.com/v1",
        };
        let base_url = params
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_base)
            .to_owned();

        let mut models: Vec<String> = params
            .models
            .into_iter()
            .map(|m| m.trim().to_owned())
            .filter(|m| !m.is_empty())
            .collect();
        let default_model = params
            .default_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if let Some(ref dm) = default_model
            && !models.contains(dm)
        {
            models.insert(0, dm.clone());
        }

        let rec = StoredEndpointRecord {
            id: id.clone(),
            kind: kind_norm.to_owned(),
            base_url,
            key_ref,
            models_json: json!(models),
            routing_json: json!({
                "is_local": params.is_local,
                "default_model": default_model,
            }),
            health_json: None,
        };

        let (cfg, provider) = build_provider_from_record(&rec, self.service.secrets().as_ref())
            .map_err(internal_err)?;
        self.service
            .store()
            .upsert_endpoint(rec)
            .await
            .map_err(core_to_rpc)?;
        self.service.router().upsert(cfg.clone(), provider);

        ok_json(ProviderEndpointDto {
            id: cfg.id,
            kind: kind_norm.to_owned(),
            base_url: cfg.base_url,
            is_local: cfg.is_local,
            default_model: cfg.default_model,
            models: cfg.models,
            healthy: true,
            ewma_latency_ms: None,
            has_api_key: cfg.key_ref.is_some(),
        })
    }

    async fn handle_provider_remove(
        &self,
        params: ProviderRemoveParams,
    ) -> Result<Value, JsonRpcError> {
        if let Some(cfg) = self.service.router().get_endpoint_config(&params.id)
            && let Some(kref) = cfg.key_ref
        {
            let _ = self.service.secrets().delete_secret(&kref);
        }
        let removed_router = self.service.router().remove(&params.id);
        let removed_db = self
            .service
            .store()
            .delete_endpoint(&params.id)
            .await
            .map_err(core_to_rpc)?;
        ok_json(AckResult {
            ok: removed_router || removed_db,
        })
    }

    async fn handle_provider_test(
        &self,
        params: ProviderTestParams,
    ) -> Result<Value, JsonRpcError> {
        let Some(cfg) = self.service.router().get_endpoint_config(&params.id) else {
            return Err(JsonRpcError::new(
                error_codes::NOT_FOUND,
                format!("provider '{}' not found", params.id),
                None,
            ));
        };

        let api_key = cfg
            .key_ref
            .as_deref()
            .and_then(|k| self.service.secrets().get_secret(k).ok().flatten());

        match cfg.kind {
            EndpointKind::OpenAiCompat => {
                match self
                    .service
                    .router()
                    .probe_models(&params.id, api_key.as_deref())
                    .await
                {
                    Ok(models) => {
                        let lat = self.service.router().ewma_latency_ms(&params.id);
                        let count = models.len();
                        ok_json(ProviderTestResult {
                            ok: true,
                            latency_ms: lat,
                            models,
                            message: format!("Connected ({count} models discovered)"),
                        })
                    }
                    Err(err) => ok_json(ProviderTestResult {
                        ok: false,
                        latency_ms: None,
                        models: cfg.models,
                        message: err.to_string(),
                    }),
                }
            }
            EndpointKind::Anthropic => {
                let base = cfg
                    .base_url
                    .as_deref()
                    .unwrap_or("https://api.anthropic.com")
                    .trim_end_matches('/');
                let url = if base.ends_with("/v1") {
                    format!("{base}/models")
                } else {
                    format!("{base}/v1/models")
                };
                let start = Instant::now();
                let mut req = self
                    .service
                    .http_client()
                    .get(&url)
                    .header("anthropic-version", "2023-06-01");
                if let Some(ref k) = api_key {
                    req = req.header("x-api-key", k);
                }
                match req.send().await {
                    Ok(resp) if resp.status().is_success() => {
                        let lat = start.elapsed().as_secs_f64() * 1000.0;
                        self.service.router().record_latency(&params.id, lat);
                        let body: Value = resp.json().await.unwrap_or(Value::Null);
                        let models: Vec<String> = body
                            .get("data")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|v| {
                                        v.get("id").and_then(Value::as_str).map(str::to_owned)
                                    })
                                    .collect()
                            })
                            .filter(|v: &Vec<String>| !v.is_empty())
                            .unwrap_or_else(|| cfg.models.clone());
                        ok_json(ProviderTestResult {
                            ok: true,
                            latency_ms: Some(lat),
                            models,
                            message: "Anthropic endpoint reachable".to_owned(),
                        })
                    }
                    Ok(resp) => {
                        self.service.router().set_healthy(&params.id, false);
                        ok_json(ProviderTestResult {
                            ok: false,
                            latency_ms: None,
                            models: cfg.models,
                            message: format!("HTTP {}", resp.status()),
                        })
                    }
                    Err(err) => {
                        self.service.router().set_healthy(&params.id, false);
                        ok_json(ProviderTestResult {
                            ok: false,
                            latency_ms: None,
                            models: cfg.models,
                            message: err.to_string(),
                        })
                    }
                }
            }
            EndpointKind::Gemini => {
                let base = cfg
                    .base_url
                    .as_deref()
                    .unwrap_or("https://generativelanguage.googleapis.com")
                    .trim_end_matches('/');
                let url = format!("{base}/v1beta/models");
                let start = Instant::now();
                let mut req = self.service.http_client().get(&url);
                if let Some(ref k) = api_key {
                    req = req.header("x-goog-api-key", k);
                }
                match req.send().await {
                    Ok(resp) if resp.status().is_success() => {
                        let lat = start.elapsed().as_secs_f64() * 1000.0;
                        self.service.router().record_latency(&params.id, lat);
                        let body: Value = resp.json().await.unwrap_or(Value::Null);
                        let models: Vec<String> = body
                            .get("models")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|v| {
                                        v.get("name").and_then(Value::as_str).map(|s| {
                                            s.strip_prefix("models/").unwrap_or(s).to_owned()
                                        })
                                    })
                                    .collect()
                            })
                            .filter(|v: &Vec<String>| !v.is_empty())
                            .unwrap_or_else(|| cfg.models.clone());
                        ok_json(ProviderTestResult {
                            ok: true,
                            latency_ms: Some(lat),
                            models,
                            message: "Gemini endpoint reachable".to_owned(),
                        })
                    }
                    Ok(resp) => {
                        self.service.router().set_healthy(&params.id, false);
                        ok_json(ProviderTestResult {
                            ok: false,
                            latency_ms: None,
                            models: cfg.models,
                            message: format!("HTTP {}", resp.status()),
                        })
                    }
                    Err(err) => {
                        self.service.router().set_healthy(&params.id, false);
                        ok_json(ProviderTestResult {
                            ok: false,
                            latency_ms: None,
                            models: cfg.models,
                            message: err.to_string(),
                        })
                    }
                }
            }
            EndpointKind::Mock => ok_json(ProviderTestResult {
                ok: true,
                latency_ms: Some(0.1),
                models: cfg.models,
                message: "In-process mock provider ready".to_owned(),
            }),
        }
    }

    fn handle_provider_get_routing(&self) -> Result<Value, JsonRpcError> {
        let policy = self.service.router().policy();
        let val = serde_json::to_value(policy).map_err(internal_err)?;
        ok_json(ProviderGetRoutingResult { policy: val })
    }

    async fn handle_provider_set_routing(
        &self,
        params: ProviderSetRoutingParams,
    ) -> Result<Value, JsonRpcError> {
        let policy: RoutingPolicy = serde_json::from_value(params.policy.clone())
            .map_err(|e| JsonRpcError::new(error_codes::INVALID_PARAMS, e.to_string(), None))?;
        self.service.router().set_policy(policy);
        self.service
            .store()
            .save_routing_policy(params.policy)
            .await
            .map_err(core_to_rpc)?;
        ok_json(AckResult { ok: true })
    }

    async fn handle_git_status(&self, params: GitStatusParams) -> Result<Value, JsonRpcError> {
        let status = git_status(&params.workspace).await;
        ok_json(status)
    }

    async fn handle_git_worktree_list(
        &self,
        params: GitWorktreeListParams,
    ) -> Result<Value, JsonRpcError> {
        let worktrees = git_worktree_list(&params.workspace)
            .await
            .map_err(internal_err)?;
        ok_json(GitWorktreeListResult { worktrees })
    }

    async fn handle_git_worktree_create(
        &self,
        params: GitWorktreeCreateParams,
    ) -> Result<Value, JsonRpcError> {
        let worktree = git_worktree_create(
            self.service.paths(),
            &params.workspace,
            &params.branch,
            params.base_ref.as_deref(),
        )
        .await
        .map_err(internal_err)?;

        let session = if let Some(ref sid) = params.session_id {
            let updated = self
                .service
                .store()
                .update_session_workspace(sid, &worktree.path)
                .await
                .map_err(core_to_rpc)?;
            self.service.agent().invalidate_session_runtime(sid).await;
            Some(updated)
        } else {
            None
        };

        ok_json(GitWorktreeCreateResult { worktree, session })
    }

    async fn handle_git_worktree_attach(
        &self,
        params: GitWorktreeAttachParams,
    ) -> Result<Value, JsonRpcError> {
        let updated = self
            .service
            .store()
            .update_session_workspace(&params.session_id, &params.worktree_path)
            .await
            .map_err(core_to_rpc)?;
        self.service
            .agent()
            .invalidate_session_runtime(&params.session_id)
            .await;
        ok_json(updated)
    }

    async fn handle_git_worktree_remove(
        &self,
        params: GitWorktreeRemoveParams,
    ) -> Result<Value, JsonRpcError> {
        git_worktree_remove(&params.workspace, &params.worktree_path, params.force)
            .await
            .map_err(internal_err)?;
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
    let spec = sup.active_spec().or_else(|| sup.last_spec());
    RuntimeStatusResult {
        state,
        base_url,
        detail,
        port: sup.port(),
        effective_kv_profile: sup
            .kv_resolution()
            .map(|k| k.effective.as_cache_type().to_owned()),
        active_runtime_id: spec.map(|s| s.id.clone()),
        active_model_id: spec.map(|s| s.model_name.clone()),
        active_model_path: spec.map(|s| s.model_path.clone()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn update_download_terminal(
    service: &DaemonService,
    download_id: &str,
    repo: &str,
    file: &str,
    status: &str,
    bytes: u64,
    total: Option<u64>,
    rate: f64,
    error: Option<String>,
) {
    {
        let mut map = service.downloads().lock().await;
        if let Some(entry) = map.get_mut(download_id) {
            entry.status.status = status.to_owned();
            if bytes > 0 {
                entry.status.bytes_done = bytes;
            }
            if total.is_some() {
                entry.status.total_bytes = total;
            }
            entry.status.rate = rate;
            entry.status.error = error.clone();
        }
    }
    if let Ok(payload) = serde_json::to_value(DownloadProgressData {
        download_id: download_id.to_owned(),
        repo: repo.to_owned(),
        file: file.to_owned(),
        status: status.to_owned(),
        bytes,
        total,
        rate,
        error,
    }) {
        let _ = service
            .event_bus()
            .publish(None, EventTopic::DownloadProgress, payload)
            .await;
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
