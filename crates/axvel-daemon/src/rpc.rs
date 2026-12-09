//! JSON-RPC 2.0 request router dispatching every Milestone 1 daemon method.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io::Read;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use axvel_agent::{AgentError, ApprovePolicy, Effects, PolicyDecision};
use axvel_artifacts::{AddCommentRequest, ArtifactError};
use axvel_browser::{BrowserError, UrlClassification, classify_url, discover_browser};
use axvel_code::{CodeError, RepoMapIndex, SearchOptions, search_workspace};
use axvel_core::{
    InstalledModelRecord, StoredEndpointRecord, WorkspaceRecord, WorkspaceUpsertInput,
    normalize_workspace_path,
};
use axvel_exec::{ExecError, PtySpawnSpec};
use axvel_inference::models::{
    DownloadProgress, DownloadRequest, FitVerdict, GgufMetadata, ModelCandidate, ModelRole,
    compute_file_sha256, download_with_resume, gguf_quant_label, parse_gguf_file_header,
    resolve_hf_lfs_sha256, score_model_fit,
};
use axvel_inference::providers::{
    ChatEvent, ChatRequest, EndpointConfig, EndpointKind, EndpointStatus, Message,
    OpenAiCompatConfig, OpenAiCompatProvider, ProviderCaps, Role, RoutingPolicy,
    discover_local_servers,
};
use axvel_inference::runtime::{KvCacheProfile, RuntimeKind, RuntimeLaunchSpec, RuntimeState};
use axvel_ipc::{ConnectionContext, RpcHandler};
use axvel_orchestrator::{OrchestratorError, StartRunRequest};
use axvel_protocol::events::{
    ArtifactUpdatedData, DiagnosticSeverity, DownloadProgressData, EventTopic, RuntimeStateData,
    SessionUpdatedData, TurnFailedData,
};
use axvel_protocol::hw::HardwareSnapshot;
use axvel_protocol::ids::{ModelId, SessionId, WorkspaceId};
use axvel_protocol::jsonrpc::RpcMethod;
use axvel_protocol::jsonrpc::{JsonRpcError, JsonRpcRequest, JsonRpcResponse, error_codes};
use axvel_protocol::methods::{
    AckResult, ApprovalRespond, ApprovalRespondParams, ArtifactsComment, ArtifactsCommentParams,
    ArtifactsCommentResult, ArtifactsGet, ArtifactsGetParams, ArtifactsGetResult, ArtifactsList,
    ArtifactsListParams, ArtifactsListResult, ArtifactsResolveComment,
    ArtifactsResolveCommentParams, ArtifactsResolveCommentResult, ArtifactsSetStatus,
    ArtifactsSetStatusParams, ArtifactsSetStatusResult, AutonomyLevel, BrowserAction,
    BrowserActionKind, BrowserActionParams, BrowserClose, BrowserCloseParams, BrowserCloseResult,
    BrowserConsole, BrowserConsoleParams, BrowserConsoleResult, BrowserNavigate,
    BrowserNavigateParams, BrowserNetwork, BrowserNetworkParams, BrowserNetworkResult, BrowserOpen,
    BrowserOpenParams, BrowserPageResult, BrowserScreenshot, BrowserScreenshotParams,
    BrowserSnapshot, BrowserSnapshotParams, BrowserStatus, BrowserStatusParams, CheckpointCreate,
    CheckpointCreateParams, CheckpointDiff, CheckpointDiffParams, CheckpointList,
    CheckpointListParams, CheckpointListResult, CheckpointSummary, CodeRepoMap, CodeRepoMapParams,
    CodeRepoMapResult, CodeSearch, CodeSearchMatch, CodeSearchParams, CodeSearchResult,
    ContentPart, DaemonDoctor, DaemonDoctorResult, DaemonPing, DaemonPingResult, DaemonShutdown,
    DiscoveredLocalServerDto, DoctorCheck, DownloadStatusDto, EventsSubscribe,
    EventsSubscribeParams, EventsSubscribeResult, EventsUnsubscribe, EventsUnsubscribeParams,
    GitCommit, GitCommitParams, GitCommitResult, GitDiff, GitDiffParams, GitRevert,
    GitRevertParams, GitStage, GitStageParams, GitStageResult, GitStatus, GitStatusParams,
    GitWorktreeAttach, GitWorktreeAttachParams, GitWorktreeCreate, GitWorktreeCreateParams,
    GitWorktreeCreateResult, GitWorktreeList, GitWorktreeListParams, GitWorktreeListResult,
    GitWorktreeRemove, GitWorktreeRemoveParams, HooksList, HooksListParams, HooksListResult,
    HwSnapshot, InstalledModelDto, LspDiagnostics, LspDiagnosticsParams, LspDiagnosticsResult,
    LspStatus, LspStatusParams, McpList, McpListParams, McpReload, McpReloadParams, McpRemove,
    McpRemoveParams, McpRestart, McpRestartParams, McpTest, McpTestParams, McpToggle,
    McpToggleParams, McpUpsert, McpUpsertParams, ModelCancelDownload, ModelCancelDownloadParams,
    ModelDownload, ModelDownloadParams, ModelDownloadResult, ModelDownloads, ModelDownloadsResult,
    ModelListInstalled, ModelListInstalledResult, ModelRecommend, ModelRecommendParams,
    ModelRecommendResult, ModelScanLocal, ModelScanLocalParams, ModelScanLocalResult,
    OrchestratorApprovePlan, OrchestratorApprovePlanParams, OrchestratorCancel,
    OrchestratorCancelParams, OrchestratorCancelResult, OrchestratorGet, OrchestratorGetParams,
    OrchestratorGetResult, OrchestratorList, OrchestratorListParams, OrchestratorListResult,
    OrchestratorRequestPlanChanges, OrchestratorRequestPlanChangesParams, OrchestratorRetryNode,
    OrchestratorRetryNodeParams, OrchestratorRunResult, OrchestratorStart, OrchestratorStartParams,
    PolicyGet, PolicyGetParams, PolicySet, PolicySetParams, PolicyStatusResult,
    ProviderDiscoverLocal, ProviderDiscoverLocalResult, ProviderEndpointDto, ProviderGetRouting,
    ProviderGetRoutingResult, ProviderList, ProviderListResult, ProviderRemove,
    ProviderRemoveParams, ProviderSetRouting, ProviderSetRoutingParams, ProviderSyncModels,
    ProviderSyncModelsParams, ProviderSyncModelsResult, ProviderTest, ProviderTestParams,
    ProviderTestResult, ProviderUpsert, ProviderUpsertParams, RuntimeList, RuntimeListResult,
    RuntimeLogs, RuntimeLogsResult, RuntimeRestart, RuntimeStart, RuntimeStartParams,
    RuntimeStatus, RuntimeStatusResult, RuntimeStop, SessionCreate, SessionCreateParams,
    SessionDelete, SessionDeleteParams, SessionGet, SessionGetParams, SessionList,
    SessionListParams, SessionListResult, SessionMessageDto, SessionMessages,
    SessionMessagesParams, SessionMessagesResult, SessionPruneEmpty, SessionPruneEmptyParams,
    SessionPruneEmptyResult, SessionRename, SessionRenameParams, SessionSummary, SessionUpdate,
    SessionUpdateParams, SideQuestionAsk, SideQuestionAskParams, SideQuestionAskResult, SkillsList,
    SkillsListParams, SkillsReload, SkillsReloadParams, SkillsRemove, SkillsRemoveParams,
    SkillsToggle, SkillsToggleParams, SkillsUpsert, SkillsUpsertParams, TerminalClose,
    TerminalCloseParams, TerminalCreate, TerminalCreateParams, TerminalCreateResult,
    TerminalHistory, TerminalHistoryParams, TerminalHistoryResult, TerminalList,
    TerminalListResult, TerminalResize, TerminalResizeParams, TerminalSessionDto, TerminalWrite,
    TerminalWriteParams, TurnCancel, TurnCancelParams, TurnRewind, TurnRewindParams, TurnSubmit,
    TurnSubmitParams, TurnSubmitResult, UsageSummary, UsageSummaryParams, WorkspaceList,
    WorkspaceListFiles, WorkspaceListFilesParams, WorkspaceListResult, WorkspaceOpen,
    WorkspaceOpenParams, WorkspacePin, WorkspacePinParams, WorkspaceReadFile,
    WorkspaceReadFileParams, WorkspaceRemove, WorkspaceRemoveParams, WorkspaceSwitch,
    WorkspaceSwitchParams, WorkspaceSwitchResult, WorktreeCreate, WorktreeCreateParams,
    WorktreeCreateResult, WorktreeList, WorktreeListParams, WorktreeListResult, WorktreeRemove,
    WorktreeRemoveParams,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use futures_util::{FutureExt, StreamExt};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{error, warn};
use ulid::Ulid;

use crate::catalog::{load_runtime_catalog, recommend_models};
use crate::error::DaemonError;
use crate::git::{
    git_commit, git_revert, git_stage, git_status, git_working_tree_diff, git_worktree_create,
    git_worktree_create_managed, git_worktree_list, git_worktree_list_enriched,
    git_worktree_remove,
};
use crate::service::{
    DaemonService, TrackedDownload, build_provider_from_record, workspace_paths_equal,
};
use crate::workspace::{list_workspace_files, read_workspace_file};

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
            DaemonPing::METHOD => ok_json(DaemonPingResult {
                daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
                host_os: std::env::consts::OS.to_owned(),
                host_arch: std::env::consts::ARCH.to_owned(),
                uptime_secs: self.service.uptime_secs(),
            }),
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
            SessionPruneEmpty::METHOD => {
                match parse_params_default::<SessionPruneEmptyParams>(params) {
                    Ok(p) => self.handle_session_prune_empty(p).await,
                    Err(e) => Err(e),
                }
            }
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
            ModelScanLocal::METHOD => match parse_params_default::<ModelScanLocalParams>(params) {
                Ok(p) => self.handle_model_scan_local(p).await,
                Err(e) => Err(e),
            },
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
            ProviderSyncModels::METHOD => match parse_params::<ProviderSyncModelsParams>(params) {
                Ok(p) => self.handle_provider_sync_models(p).await,
                Err(e) => Err(e),
            },
            ProviderDiscoverLocal::METHOD => self.handle_provider_discover_local().await,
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
            GitDiff::METHOD => match parse_params::<GitDiffParams>(params) {
                Ok(p) => self.handle_git_diff(p).await,
                Err(e) => Err(e),
            },
            GitStage::METHOD => match parse_params::<GitStageParams>(params) {
                Ok(p) => self.handle_git_stage(p).await,
                Err(e) => Err(e),
            },
            GitRevert::METHOD => match parse_params::<GitRevertParams>(params) {
                Ok(p) => self.handle_git_revert(p).await,
                Err(e) => Err(e),
            },
            GitCommit::METHOD => match parse_params::<GitCommitParams>(params) {
                Ok(p) => self.handle_git_commit(p).await,
                Err(e) => Err(e),
            },
            WorkspaceList::METHOD => self.handle_workspace_list().await,
            WorkspaceOpen::METHOD => match parse_params::<WorkspaceOpenParams>(params) {
                Ok(p) => self.handle_workspace_open(p).await,
                Err(e) => Err(e),
            },
            WorkspaceSwitch::METHOD => match parse_params::<WorkspaceSwitchParams>(params) {
                Ok(p) => self.handle_workspace_switch(p).await,
                Err(e) => Err(e),
            },
            WorkspaceRemove::METHOD => match parse_params::<WorkspaceRemoveParams>(params) {
                Ok(p) => self.handle_workspace_remove(p).await,
                Err(e) => Err(e),
            },
            WorkspacePin::METHOD => match parse_params::<WorkspacePinParams>(params) {
                Ok(p) => self.handle_workspace_pin(p).await,
                Err(e) => Err(e),
            },
            WorktreeList::METHOD => match parse_params_default::<WorktreeListParams>(params) {
                Ok(p) => self.handle_worktree_list(p).await,
                Err(e) => Err(e),
            },
            WorktreeCreate::METHOD => match parse_params::<WorktreeCreateParams>(params) {
                Ok(p) => self.handle_worktree_create(p).await,
                Err(e) => Err(e),
            },
            WorktreeRemove::METHOD => match parse_params::<WorktreeRemoveParams>(params) {
                Ok(p) => self.handle_worktree_remove(p).await,
                Err(e) => Err(e),
            },
            WorkspaceListFiles::METHOD => match parse_params::<WorkspaceListFilesParams>(params) {
                Ok(p) => self.handle_workspace_list_files(p).await,
                Err(e) => Err(e),
            },
            WorkspaceReadFile::METHOD => match parse_params::<WorkspaceReadFileParams>(params) {
                Ok(p) => self.handle_workspace_read_file(p).await,
                Err(e) => Err(e),
            },
            SideQuestionAsk::METHOD => match parse_params::<SideQuestionAskParams>(params) {
                Ok(p) => self.handle_side_question_ask(p).await,
                Err(e) => Err(e),
            },
            SkillsList::METHOD => match parse_params_default::<SkillsListParams>(params) {
                Ok(p) => self.handle_skills_list(p),
                Err(e) => Err(e),
            },
            SkillsUpsert::METHOD => match parse_params::<SkillsUpsertParams>(params) {
                Ok(p) => self.handle_skills_upsert(p),
                Err(e) => Err(e),
            },
            SkillsToggle::METHOD => match parse_params::<SkillsToggleParams>(params) {
                Ok(p) => self.handle_skills_toggle(p),
                Err(e) => Err(e),
            },
            SkillsRemove::METHOD => match parse_params::<SkillsRemoveParams>(params) {
                Ok(p) => self.handle_skills_remove(p),
                Err(e) => Err(e),
            },
            SkillsReload::METHOD => match parse_params_default::<SkillsReloadParams>(params) {
                Ok(p) => self.handle_skills_reload(p),
                Err(e) => Err(e),
            },
            McpList::METHOD => match parse_params_default::<McpListParams>(params) {
                Ok(p) => self.handle_mcp_list(p).await,
                Err(e) => Err(e),
            },
            McpUpsert::METHOD => match parse_params::<McpUpsertParams>(params) {
                Ok(p) => self.handle_mcp_upsert(p).await,
                Err(e) => Err(e),
            },
            McpRemove::METHOD => match parse_params::<McpRemoveParams>(params) {
                Ok(p) => self.handle_mcp_remove(p).await,
                Err(e) => Err(e),
            },
            McpToggle::METHOD => match parse_params::<McpToggleParams>(params) {
                Ok(p) => self.handle_mcp_toggle(p).await,
                Err(e) => Err(e),
            },
            McpTest::METHOD => match parse_params::<McpTestParams>(params) {
                Ok(p) => self.handle_mcp_test(p).await,
                Err(e) => Err(e),
            },
            McpReload::METHOD => match parse_params_default::<McpReloadParams>(params) {
                Ok(p) => self.handle_mcp_reload(p).await,
                Err(e) => Err(e),
            },
            McpRestart::METHOD => match parse_params::<McpRestartParams>(params) {
                Ok(p) => self.handle_mcp_restart(p).await,
                Err(e) => Err(e),
            },
            TerminalCreate::METHOD => match parse_params::<TerminalCreateParams>(params) {
                Ok(p) => self.handle_terminal_create(p),
                Err(e) => Err(e),
            },
            TerminalList::METHOD => self.handle_terminal_list(),
            TerminalWrite::METHOD => match parse_params::<TerminalWriteParams>(params) {
                Ok(p) => self.handle_terminal_write(p),
                Err(e) => Err(e),
            },
            TerminalResize::METHOD => match parse_params::<TerminalResizeParams>(params) {
                Ok(p) => self.handle_terminal_resize(p),
                Err(e) => Err(e),
            },
            TerminalHistory::METHOD => match parse_params::<TerminalHistoryParams>(params) {
                Ok(p) => self.handle_terminal_history(p),
                Err(e) => Err(e),
            },
            TerminalClose::METHOD => match parse_params::<TerminalCloseParams>(params) {
                Ok(p) => self.handle_terminal_close(p),
                Err(e) => Err(e),
            },
            LspStatus::METHOD => match parse_params_default::<LspStatusParams>(params) {
                Ok(p) => self.handle_lsp_status(p).await,
                Err(e) => Err(e),
            },
            LspDiagnostics::METHOD => match parse_params::<LspDiagnosticsParams>(params) {
                Ok(p) => self.handle_lsp_diagnostics(p).await,
                Err(e) => Err(e),
            },
            HooksList::METHOD => match parse_params_default::<HooksListParams>(params) {
                Ok(p) => self.handle_hooks_list(p),
                Err(e) => Err(e),
            },
            UsageSummary::METHOD => match parse_params_default::<UsageSummaryParams>(params) {
                Ok(p) => self.handle_usage_summary(p).await,
                Err(e) => Err(e),
            },
            OrchestratorStart::METHOD => match parse_params::<OrchestratorStartParams>(params) {
                Ok(p) => self.handle_orchestrator_start(p).await,
                Err(e) => Err(e),
            },
            OrchestratorList::METHOD => {
                match parse_params_default::<OrchestratorListParams>(params) {
                    Ok(p) => self.handle_orchestrator_list(p).await,
                    Err(e) => Err(e),
                }
            }
            OrchestratorGet::METHOD => match parse_params::<OrchestratorGetParams>(params) {
                Ok(p) => self.handle_orchestrator_get(p).await,
                Err(e) => Err(e),
            },
            OrchestratorApprovePlan::METHOD => {
                match parse_params::<OrchestratorApprovePlanParams>(params) {
                    Ok(p) => self.handle_orchestrator_approve_plan(p).await,
                    Err(e) => Err(e),
                }
            }
            OrchestratorRequestPlanChanges::METHOD => {
                match parse_params::<OrchestratorRequestPlanChangesParams>(params) {
                    Ok(p) => self.handle_orchestrator_request_plan_changes(p).await,
                    Err(e) => Err(e),
                }
            }
            OrchestratorRetryNode::METHOD => {
                match parse_params::<OrchestratorRetryNodeParams>(params) {
                    Ok(p) => self.handle_orchestrator_retry_node(p).await,
                    Err(e) => Err(e),
                }
            }
            OrchestratorCancel::METHOD => match parse_params::<OrchestratorCancelParams>(params) {
                Ok(p) => self.handle_orchestrator_cancel(p).await,
                Err(e) => Err(e),
            },
            ArtifactsList::METHOD => match parse_params_default::<ArtifactsListParams>(params) {
                Ok(p) => self.handle_artifacts_list(p).await,
                Err(e) => Err(e),
            },
            ArtifactsGet::METHOD => match parse_params::<ArtifactsGetParams>(params) {
                Ok(p) => self.handle_artifacts_get(p).await,
                Err(e) => Err(e),
            },
            ArtifactsComment::METHOD => match parse_params::<ArtifactsCommentParams>(params) {
                Ok(p) => self.handle_artifacts_comment(p).await,
                Err(e) => Err(e),
            },
            ArtifactsResolveComment::METHOD => {
                match parse_params::<ArtifactsResolveCommentParams>(params) {
                    Ok(p) => self.handle_artifacts_resolve_comment(p).await,
                    Err(e) => Err(e),
                }
            }
            ArtifactsSetStatus::METHOD => match parse_params::<ArtifactsSetStatusParams>(params) {
                Ok(p) => self.handle_artifacts_set_status(p).await,
                Err(e) => Err(e),
            },
            BrowserOpen::METHOD => match parse_params::<BrowserOpenParams>(params) {
                Ok(p) => self.handle_browser_open(p).await,
                Err(e) => Err(e),
            },
            BrowserNavigate::METHOD => match parse_params::<BrowserNavigateParams>(params) {
                Ok(p) => self.handle_browser_navigate(p).await,
                Err(e) => Err(e),
            },
            BrowserAction::METHOD => match parse_params::<BrowserActionParams>(params) {
                Ok(p) => self.handle_browser_action(p).await,
                Err(e) => Err(e),
            },
            BrowserSnapshot::METHOD => match parse_params::<BrowserSnapshotParams>(params) {
                Ok(p) => self.handle_browser_snapshot(p).await,
                Err(e) => Err(e),
            },
            BrowserScreenshot::METHOD => match parse_params::<BrowserScreenshotParams>(params) {
                Ok(p) => self.handle_browser_screenshot(p).await,
                Err(e) => Err(e),
            },
            BrowserConsole::METHOD => match parse_params::<BrowserConsoleParams>(params) {
                Ok(p) => self.handle_browser_console(p).await,
                Err(e) => Err(e),
            },
            BrowserNetwork::METHOD => match parse_params::<BrowserNetworkParams>(params) {
                Ok(p) => self.handle_browser_network(p).await,
                Err(e) => Err(e),
            },
            BrowserStatus::METHOD => match parse_params::<BrowserStatusParams>(params) {
                Ok(p) => self.handle_browser_status(p).await,
                Err(e) => Err(e),
            },
            BrowserClose::METHOD => match parse_params::<BrowserCloseParams>(params) {
                Ok(p) => self.handle_browser_close(p).await,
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

        let term_count = self
            .service
            .pty_manager()
            .list()
            .iter()
            .filter(|t| t.running)
            .count();
        checks.push(DoctorCheck {
            name: "process_isolation".to_owned(),
            ok: true,
            message: format!(
                "{} · {} active PTY session(s)",
                axvel_exec::default_isolation_level(),
                term_count
            ),
        });

        let lsp = self.service.lsp_pool().status(None).await;
        let installed_lsp = lsp.servers.iter().filter(|s| s.installed).count();
        let running_lsp = lsp.servers.iter().filter(|s| s.state == "running").count();
        checks.push(DoctorCheck {
            name: "lsp".to_owned(),
            ok: true,
            message: format!(
                "{installed_lsp}/{} language server(s) detected · {running_lsp} running · {} error(s), {} warning(s)",
                lsp.servers.len(),
                lsp.total_errors,
                lsp.total_warnings
            ),
        });

        let active_browsers = self.service.browser_manager().active_session_count().await;
        let cfg = self.service.config();
        let browser_msg = match discover_browser(cfg.browser.executable_path.as_deref()) {
            Ok(found) => format!(
                "{} ({}) · {active_browsers} active session(s)",
                found.name,
                found.path.display()
            ),
            Err(err) => format!("not detected ({err}) · {active_browsers} active session(s)"),
        };
        checks.push(DoctorCheck {
            name: "browser".to_owned(),
            ok: true,
            message: browser_msg,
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
        self.publish_session_updated(&session).await;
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
        let _ = self
            .service
            .browser_manager()
            .close(&params.session_id)
            .await;
        let ok = self
            .service
            .store()
            .delete_session(&params.session_id)
            .await
            .map_err(core_to_rpc)?;
        ok_json(AckResult { ok })
    }

    async fn handle_session_prune_empty(
        &self,
        params: SessionPruneEmptyParams,
    ) -> Result<Value, JsonRpcError> {
        let deleted = self
            .service
            .store()
            .prune_empty_sessions(params.workspace.as_deref())
            .await
            .map_err(core_to_rpc)?;
        ok_json(SessionPruneEmptyResult { deleted })
    }

    async fn publish_session_updated(&self, session: &SessionSummary) {
        if let Ok(payload) = serde_json::to_value(SessionUpdatedData {
            session_id: session.id.clone(),
            title: session.title.clone(),
            updated_at: session.updated_at,
        }) {
            let _ = self
                .service
                .event_bus()
                .publish(
                    Some(session.id.clone()),
                    EventTopic::SessionUpdated,
                    payload,
                )
                .await;
        }
    }

    async fn maybe_auto_title_session(&self, session_id: &SessionId, input: &[ContentPart]) {
        let Ok(session) = self.service.store().get_session(session_id).await else {
            return;
        };
        if !is_default_session_title(&session) {
            return;
        }
        let Some(new_title) = summarize_prompt_title(input) else {
            return;
        };
        if new_title == session.title {
            return;
        }
        if let Ok(updated) = self
            .service
            .store()
            .rename_session(session_id, new_title)
            .await
        {
            self.publish_session_updated(&updated).await;
        }
    }

    async fn handle_turn_submit(&self, params: TurnSubmitParams) -> Result<Value, JsonRpcError> {
        let prepared = self
            .service
            .agent()
            .prepare_turn(&params.session_id)
            .await
            .map_err(agent_to_rpc)?;

        if prepared.checkpoint.msg_seq == 0 && prepared.turn.idx == 1 {
            self.maybe_auto_title_session(&params.session_id, &params.input)
                .await;
        }

        let turn_id = prepared.turn.id.clone();
        let turn_id_log = turn_id.clone();
        let session_id = prepared.turn.session_id.clone();
        let service = Arc::clone(&self.service);
        let agent = self.service.agent().clone();
        let input = params.input;
        tokio::spawn(async move {
            match AssertUnwindSafe(agent.execute_prepared_turn(prepared, input))
                .catch_unwind()
                .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => {
                    warn!("agent turn {turn_id_log} ended with error: {err}");
                }
                Err(payload) => {
                    let msg = panic_payload_message(payload.as_ref());
                    error!(
                        session_id = %session_id,
                        turn_id = %turn_id_log,
                        panic = %msg,
                        "agent turn task panicked"
                    );
                    let _ = service
                        .store()
                        .complete_turn(&turn_id_log, "failed", None)
                        .await;
                    if let Ok(payload) = serde_json::to_value(TurnFailedData {
                        turn_id: turn_id_log,
                        error: format!("agent turn panicked: {msg}"),
                        cancelled: false,
                    }) {
                        let _ = service
                            .event_bus()
                            .publish(Some(session_id), EventTopic::TurnFailed, payload)
                            .await;
                    }
                }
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
        let active_id = {
            let mut sup = self.service.runtime_supervisor().lock().await;
            let id = sup.active_spec().map(|s| s.id.clone());
            sup.stop().await;
            id
        };
        if let Some(id) = active_id {
            self.service.router().remove(&id);
        }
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
        let hw = self.service.hw_cache().get_or_probe();
        let ctx = self.service.config().context.context_window;
        let models = rows
            .into_iter()
            .map(|r| installed_record_to_dto(r, &hw, ctx))
            .collect();
        ok_json(ModelListInstalledResult { models })
    }

    async fn handle_model_scan_local(
        &self,
        params: ModelScanLocalParams,
    ) -> Result<Value, JsonRpcError> {
        let mut scan_roots = Vec::new();
        if params.include_default_dir {
            scan_roots.push(self.service.paths().models_dir());
        }
        for p in params.paths {
            if !p.as_os_str().is_empty() {
                scan_roots.push(p);
            }
        }

        let hw = self.service.hw_cache().get_or_probe();
        let ctx = self.service.config().context.context_window;
        let roots_for_scan = scan_roots.clone();

        let inspected = tokio::task::spawn_blocking(move || {
            let files = collect_gguf_files(&roots_for_scan);
            let mut out = Vec::with_capacity(files.len());
            for path in files {
                if let Some((bytes, quant, meta_json)) = inspect_local_gguf(&path, &hw, ctx) {
                    out.push((path, bytes, quant, meta_json));
                }
            }
            out
        })
        .await
        .map_err(internal_err)?;

        let existing = self
            .service
            .store()
            .list_installed_models()
            .await
            .map_err(core_to_rpc)?;
        let mut by_path: HashMap<String, InstalledModelRecord> = HashMap::new();
        for rec in existing {
            by_path.insert(normalize_path_key(&rec.path), rec);
        }

        let mut scanned = Vec::with_capacity(inspected.len());
        let hw = self.service.hw_cache().get_or_probe();
        for (path, bytes, quant, meta_json) in inspected {
            let key = normalize_path_key(&path);
            let prev = by_path.get(&key);
            let file_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("model.gguf")
                .to_owned();
            let id = prev.map(|r| r.id.clone()).unwrap_or_default();
            let repo = prev
                .map(|r| r.repo.clone())
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| "local".to_owned());
            let sha256 = prev
                .filter(|r| r.bytes == bytes)
                .map(|r| r.sha256.clone())
                .unwrap_or_default();

            let record = InstalledModelRecord {
                id,
                repo,
                file: file_name,
                path,
                sha256,
                bytes,
                format: "gguf".to_owned(),
                quant,
                meta_json,
            };
            let saved = self
                .service
                .store()
                .upsert_installed_model(record)
                .await
                .map_err(core_to_rpc)?;
            scanned.push(installed_record_to_dto(saved, &hw, ctx));
        }

        let all_rows = self
            .service
            .store()
            .list_installed_models()
            .await
            .map_err(core_to_rpc)?;
        let models = all_rows
            .into_iter()
            .map(|r| installed_record_to_dto(r, &hw, ctx))
            .collect();

        ok_json(ModelScanLocalResult {
            scanned,
            models,
            scanned_paths: scan_roots,
        })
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

        let panic_svc = Arc::clone(&self.service);
        let panic_dl_id = download_id.clone();
        let panic_repo = repo.clone();
        let panic_file = clean_file_name.clone();

        tokio::spawn(async move {
            let dl_fut = async move {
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
                        let hw = service.hw_cache().get_or_probe();
                        let ctx = service.config().context.context_window;
                        let path_for_inspect = final_path.clone();
                        let inspected = tokio::task::spawn_blocking(move || {
                            inspect_local_gguf(&path_for_inspect, &hw, ctx)
                        })
                        .await
                        .ok()
                        .flatten();
                        let (inspected_quant, meta_json) = match inspected {
                            Some((_, q, meta)) => (q.or(quant_opt), meta),
                            None => (quant_opt, json!({})),
                        };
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
                                quant: inspected_quant,
                                meta_json,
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
                        let status =
                            if matches!(err, axvel_inference::models::ModelError::Cancelled) {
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
            };

            if let Err(payload) = AssertUnwindSafe(dl_fut).catch_unwind().await {
                let msg = panic_payload_message(payload.as_ref());
                error!(
                    download_id = %panic_dl_id,
                    panic = %msg,
                    "model download task panicked"
                );
                update_download_terminal(
                    &panic_svc,
                    &panic_dl_id,
                    &panic_repo,
                    &panic_file,
                    "failed",
                    0,
                    None,
                    0.0,
                    Some(format!("download task panicked: {msg}")),
                )
                .await;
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
            .map(endpoint_status_to_dto)
            .collect();
        ok_json(ProviderListResult { providers })
    }

    async fn persist_router_endpoint(&self, id: &str) {
        let Some(cfg) = self.service.router().get_endpoint_config(id) else {
            return;
        };
        let status = self
            .service
            .router()
            .list_endpoints()
            .into_iter()
            .find(|ep| ep.id == id);
        let kind_str = endpoint_kind_str(cfg.kind).to_owned();
        let rec = StoredEndpointRecord {
            id: cfg.id,
            kind: kind_str,
            base_url: cfg.base_url.unwrap_or_default(),
            key_ref: cfg.key_ref,
            models_json: json!(cfg.models),
            routing_json: json!({
                "is_local": cfg.is_local,
                "default_model": cfg.default_model,
            }),
            health_json: status.map(|s| {
                json!({
                    "healthy": s.healthy,
                    "last_error": s.last_error,
                    "ewma_latency_ms": s.ewma_latency_ms,
                })
            }),
        };
        if let Err(err) = self.service.store().upsert_endpoint(rec).await {
            warn!("failed to persist synced endpoint '{id}': {err}");
        }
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
                existing_cfg.as_ref().and_then(|c| c.key_ref.clone())
            }
        } else {
            existing_cfg.as_ref().and_then(|c| c.key_ref.clone())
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
        if models.is_empty()
            && !params.auto_sync
            && let Some(ref existing) = existing_cfg
        {
            models = existing.models.clone();
        }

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

        if params.auto_sync && cfg.kind != EndpointKind::Mock {
            let _ = self.service.router().sync_models(&id).await;
            self.persist_router_endpoint(&id).await;
        }

        let dto = self
            .service
            .router()
            .list_endpoints()
            .into_iter()
            .find(|ep| ep.id == id)
            .map(endpoint_status_to_dto)
            .unwrap_or_else(|| ProviderEndpointDto {
                id: cfg.id,
                kind: kind_norm.to_owned(),
                base_url: cfg.base_url,
                is_local: cfg.is_local,
                default_model: cfg.default_model,
                models: cfg.models,
                healthy: true,
                ewma_latency_ms: None,
                has_api_key: cfg.key_ref.is_some(),
                last_error: None,
            });
        ok_json(dto)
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

    async fn handle_provider_sync_models(
        &self,
        params: ProviderSyncModelsParams,
    ) -> Result<Value, JsonRpcError> {
        if self
            .service
            .router()
            .get_endpoint_config(&params.id)
            .is_none()
        {
            return Err(JsonRpcError::new(
                error_codes::NOT_FOUND,
                format!("provider '{}' not found", params.id),
                None,
            ));
        }

        match self.service.router().sync_models(&params.id).await {
            Ok((models, lat)) => {
                self.persist_router_endpoint(&params.id).await;
                let provider = self
                    .service
                    .router()
                    .list_endpoints()
                    .into_iter()
                    .find(|ep| ep.id == params.id)
                    .map(endpoint_status_to_dto)
                    .ok_or_else(|| {
                        JsonRpcError::new(
                            error_codes::NOT_FOUND,
                            format!("provider '{}' not found after sync", params.id),
                            None,
                        )
                    })?;
                ok_json(ProviderSyncModelsResult {
                    provider,
                    discovered: models.len(),
                    latency_ms: Some(lat),
                })
            }
            Err(err) => {
                self.persist_router_endpoint(&params.id).await;
                Err(JsonRpcError::new(
                    error_codes::PROVIDER_ERROR,
                    err.to_string(),
                    None,
                ))
            }
        }
    }

    async fn handle_provider_discover_local(&self) -> Result<Value, JsonRpcError> {
        let found = discover_local_servers().await;
        let existing = self.service.router().list_endpoints();
        let servers = found
            .into_iter()
            .map(|srv| {
                let norm_url = srv.base_url.trim_end_matches('/');
                let already_connected = existing.iter().any(|ep| {
                    ep.id == srv.id
                        || ep
                            .base_url
                            .as_deref()
                            .is_some_and(|u| u.trim_end_matches('/') == norm_url)
                });
                DiscoveredLocalServerDto {
                    id: srv.id,
                    label: srv.label,
                    kind: endpoint_kind_str(srv.kind).to_owned(),
                    base_url: srv.base_url,
                    models: srv.models,
                    latency_ms: srv.latency_ms,
                    already_connected,
                }
            })
            .collect();
        ok_json(ProviderDiscoverLocalResult { servers })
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

        if cfg.kind == EndpointKind::Mock {
            return ok_json(ProviderTestResult {
                ok: true,
                latency_ms: Some(0.1),
                models: cfg.models,
                message: "In-process mock provider ready".to_owned(),
            });
        }

        match self.service.router().sync_models(&params.id).await {
            Ok((models, lat)) => {
                self.persist_router_endpoint(&params.id).await;
                let count = models.len();
                ok_json(ProviderTestResult {
                    ok: true,
                    latency_ms: Some(lat),
                    models,
                    message: format!("Connected ({count} models discovered)"),
                })
            }
            Err(err) => {
                self.persist_router_endpoint(&params.id).await;
                ok_json(ProviderTestResult {
                    ok: false,
                    latency_ms: None,
                    models: cfg.models,
                    message: err.to_string(),
                })
            }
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
        git_worktree_remove(
            &params.workspace,
            &params.worktree_path,
            params.force,
            params.delete_branch,
        )
        .await
        .map_err(daemon_to_rpc)?;
        ok_json(AckResult { ok: true })
    }

    async fn handle_git_diff(&self, params: GitDiffParams) -> Result<Value, JsonRpcError> {
        let diff = git_working_tree_diff(&params.workspace)
            .await
            .map_err(daemon_to_rpc)?;
        ok_json(diff)
    }

    async fn handle_git_stage(&self, params: GitStageParams) -> Result<Value, JsonRpcError> {
        let status = git_stage(&params.workspace, &params.paths, params.unstage, params.all)
            .await
            .map_err(daemon_to_rpc)?;
        ok_json(GitStageResult { ok: true, status })
    }

    async fn handle_git_revert(&self, params: GitRevertParams) -> Result<Value, JsonRpcError> {
        let status = git_revert(&params.workspace, &params.paths)
            .await
            .map_err(daemon_to_rpc)?;
        ok_json(GitStageResult { ok: true, status })
    }

    async fn handle_git_commit(&self, params: GitCommitParams) -> Result<Value, JsonRpcError> {
        let (commit_oid, summary, status) =
            git_commit(&params.workspace, &params.message, params.stage_all)
                .await
                .map_err(daemon_to_rpc)?;
        ok_json(GitCommitResult {
            commit_oid,
            summary,
            status,
        })
    }

    async fn resolve_workspace_record(
        &self,
        workspace_id: Option<&WorkspaceId>,
        path: Option<&Path>,
    ) -> Result<WorkspaceRecord, JsonRpcError> {
        if let Some(id) = workspace_id {
            return self
                .service
                .store()
                .get_workspace(id)
                .await
                .map_err(core_to_rpc);
        }
        if let Some(p) = path {
            let norm = normalize_workspace_path(p);
            return self
                .service
                .store()
                .get_workspace_by_root(&norm)
                .await
                .map_err(core_to_rpc)?
                .ok_or_else(|| {
                    JsonRpcError::new(
                        error_codes::NOT_FOUND,
                        format!("workspace not registered: {}", norm.display()),
                        None,
                    )
                });
        }
        Err(JsonRpcError::new(
            error_codes::INVALID_PARAMS,
            "either workspace_id or path must be provided".to_owned(),
            None,
        ))
    }

    async fn handle_workspace_list(&self) -> Result<Value, JsonRpcError> {
        let records = self
            .service
            .store()
            .list_workspaces()
            .await
            .map_err(core_to_rpc)?;

        let mut workspaces = Vec::with_capacity(records.len());
        let mut active_workspace_id = None;
        let mut active_root_path = self.service.active_workspace();
        let active_ws = active_root_path.clone();

        for rec in &records {
            let is_active = active_ws
                .as_deref()
                .is_some_and(|act| workspace_paths_equal(act, &rec.root));
            if !rec.pinned && !is_active && (!rec.root.is_dir() || is_inside_temp_dir(&rec.root)) {
                let _ = self.service.store().remove_workspace(&rec.id).await;
                continue;
            }
            let summary = self.service.build_workspace_summary(rec).await;
            if summary.active {
                active_workspace_id = Some(summary.id.clone());
                active_root_path = Some(summary.root_path.clone());
            }
            workspaces.push(summary);
        }

        ok_json(WorkspaceListResult {
            workspaces,
            active_workspace_id,
            active_root_path,
        })
    }

    async fn handle_workspace_open(
        &self,
        params: WorkspaceOpenParams,
    ) -> Result<Value, JsonRpcError> {
        if !params.path.is_dir() {
            return Err(JsonRpcError::new(
                error_codes::INVALID_PARAMS,
                format!(
                    "workspace directory does not exist: {}",
                    params.path.display()
                ),
                None,
            ));
        }
        let (workspace, switched) = self
            .service
            .switch_active_workspace(&params.path, params.name, params.pinned)
            .await
            .map_err(daemon_to_rpc)?;
        ok_json(WorkspaceSwitchResult {
            workspace,
            switched,
        })
    }

    async fn handle_workspace_switch(
        &self,
        params: WorkspaceSwitchParams,
    ) -> Result<Value, JsonRpcError> {
        let target_path = if let Some(ref id) = params.workspace_id {
            self.service
                .store()
                .get_workspace(id)
                .await
                .map_err(core_to_rpc)?
                .root
        } else if let Some(p) = params.path {
            p
        } else {
            return Err(JsonRpcError::new(
                error_codes::INVALID_PARAMS,
                "workspace.switch requires either workspace_id or path".to_owned(),
                None,
            ));
        };

        if !target_path.is_dir() {
            return Err(JsonRpcError::new(
                error_codes::INVALID_PARAMS,
                format!(
                    "workspace directory does not exist: {}",
                    target_path.display()
                ),
                None,
            ));
        }

        let (workspace, switched) = self
            .service
            .switch_active_workspace(&target_path, None, None)
            .await
            .map_err(daemon_to_rpc)?;
        ok_json(WorkspaceSwitchResult {
            workspace,
            switched,
        })
    }

    async fn handle_workspace_remove(
        &self,
        params: WorkspaceRemoveParams,
    ) -> Result<Value, JsonRpcError> {
        let rec = self
            .resolve_workspace_record(params.workspace_id.as_ref(), params.path.as_deref())
            .await?;

        if self
            .service
            .active_workspace()
            .as_deref()
            .is_some_and(|act| workspace_paths_equal(act, &rec.root))
        {
            return Err(JsonRpcError::new(
                error_codes::INVALID_PARAMS,
                "cannot remove the currently active workspace; switch to another workspace first"
                    .to_owned(),
                None,
            ));
        }

        let removed = self
            .service
            .store()
            .remove_workspace(&rec.id)
            .await
            .map_err(core_to_rpc)?;
        ok_json(AckResult { ok: removed })
    }

    async fn handle_workspace_pin(
        &self,
        params: WorkspacePinParams,
    ) -> Result<Value, JsonRpcError> {
        let rec = self
            .resolve_workspace_record(params.workspace_id.as_ref(), params.path.as_deref())
            .await?;
        let updated = self
            .service
            .store()
            .set_workspace_pinned(&rec.id, params.pinned)
            .await
            .map_err(core_to_rpc)?;
        let summary = self.service.build_workspace_summary(&updated).await;
        ok_json(summary)
    }

    async fn handle_worktree_list(
        &self,
        params: WorktreeListParams,
    ) -> Result<Value, JsonRpcError> {
        let Some(ws) = self.resolve_workspace_opt(params.workspace) else {
            return ok_json(WorktreeListResult {
                is_git_repo: false,
                repo_root: None,
                worktrees: Vec::new(),
            });
        };
        let active_ws = self.service.active_workspace();
        let (is_git_repo, repo_root, worktrees) =
            git_worktree_list_enriched(&ws, active_ws.as_deref())
                .await
                .map_err(daemon_to_rpc)?;
        ok_json(WorktreeListResult {
            is_git_repo,
            repo_root,
            worktrees,
        })
    }

    async fn handle_worktree_create(
        &self,
        params: WorktreeCreateParams,
    ) -> Result<Value, JsonRpcError> {
        let ws = self
            .resolve_workspace_opt(params.workspace)
            .ok_or_else(|| {
                JsonRpcError::new(
                    error_codes::INVALID_PARAMS,
                    "worktree.create requires a workspace path or an active workspace".to_owned(),
                    None,
                )
            })?;

        let (wt, repo_root) = git_worktree_create_managed(
            self.service.paths(),
            &ws,
            &params.branch,
            params.base_ref.as_deref(),
        )
        .await
        .map_err(daemon_to_rpc)?;

        let (workspace, switched) = if params.switch {
            self.service
                .switch_active_workspace(&wt.path, None, None)
                .await
                .map_err(daemon_to_rpc)?
        } else {
            let rec = self
                .service
                .store()
                .register_workspace(WorkspaceUpsertInput {
                    root: wt.path.clone(),
                    is_worktree: Some(true),
                    parent_repo_path: Some(Some(repo_root)),
                    touch_last_opened: false,
                    ..WorkspaceUpsertInput::default()
                })
                .await
                .map_err(core_to_rpc)?;
            (self.service.build_workspace_summary(&rec).await, false)
        };

        let head_short = wt
            .head
            .as_deref()
            .map(|h| h.chars().take(7).collect::<String>())
            .filter(|s| !s.is_empty());

        let worktree = axvel_protocol::methods::WorktreeItemDto {
            path: wt.path,
            branch: wt.branch,
            head_short,
            is_main: wt.is_main,
            is_active: workspace.active,
            dirty: workspace.dirty_count > 0,
            dirty_count: workspace.dirty_count,
            prunable: wt.prunable,
        };

        ok_json(WorktreeCreateResult {
            worktree,
            workspace,
            switched,
        })
    }

    async fn handle_worktree_remove(
        &self,
        params: WorktreeRemoveParams,
    ) -> Result<Value, JsonRpcError> {
        let ws = self
            .resolve_workspace_opt(params.workspace)
            .ok_or_else(|| {
                JsonRpcError::new(
                    error_codes::INVALID_PARAMS,
                    "worktree.remove requires a workspace path or an active workspace".to_owned(),
                    None,
                )
            })?;
        let status = git_status(&ws).await;
        let repo_root = status
            .repo_root
            .as_deref()
            .map(normalize_workspace_path)
            .unwrap_or_else(|| normalize_workspace_path(&ws));

        let removing_active = self
            .service
            .active_workspace()
            .as_deref()
            .is_some_and(|act| workspace_paths_equal(act, &params.path));

        git_worktree_remove(&repo_root, &params.path, params.force, params.delete_branch)
            .await
            .map_err(daemon_to_rpc)?;

        let _ = self
            .service
            .store()
            .remove_workspace_by_root(&params.path)
            .await;

        if removing_active && repo_root.is_dir() {
            let _ = self
                .service
                .switch_active_workspace(&repo_root, None, None)
                .await;
        }

        ok_json(AckResult { ok: true })
    }

    async fn handle_workspace_list_files(
        &self,
        params: WorkspaceListFilesParams,
    ) -> Result<Value, JsonRpcError> {
        let res = tokio::task::spawn_blocking(move || {
            list_workspace_files(&params.workspace, params.query.as_deref(), params.limit)
        })
        .await
        .map_err(internal_err)?
        .map_err(daemon_to_rpc)?;
        ok_json(res)
    }

    async fn handle_workspace_read_file(
        &self,
        params: WorkspaceReadFileParams,
    ) -> Result<Value, JsonRpcError> {
        let res = tokio::task::spawn_blocking(move || {
            read_workspace_file(
                &params.workspace,
                &params.path,
                params.start_line,
                params.end_line,
            )
        })
        .await
        .map_err(internal_err)?
        .map_err(daemon_to_rpc)?;
        ok_json(res)
    }

    async fn handle_side_question_ask(
        &self,
        params: SideQuestionAskParams,
    ) -> Result<Value, JsonRpcError> {
        let prompt = params.prompt.trim();
        if prompt.is_empty() {
            return Err(JsonRpcError::new(
                error_codes::INVALID_PARAMS,
                "side_question.ask prompt must not be empty".to_owned(),
                None,
            ));
        }

        let (provider, model) = self
            .service
            .router()
            .select_with_profile(params.profile.as_deref(), None)
            .map_err(|e| JsonRpcError::new(error_codes::PROVIDER_ERROR, e.to_string(), None))?;

        let provider_id = provider.id().to_owned();
        let ws_hint = params
            .workspace
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(|name| format!(" Active workspace: {name}."))
            .unwrap_or_default();

        let mut messages = Vec::with_capacity(params.history.len().min(20) + 2);
        messages.push(Message::text(
            Role::System,
            format!(
                "You are answering an isolated side question from the user without modifying files or touching the main session.{ws_hint} Be concise, direct, and accurate."
            ),
        ));

        let skip = params.history.len().saturating_sub(20);
        for item in params.history.iter().skip(skip) {
            let trimmed = item.content.trim();
            if trimmed.is_empty() {
                continue;
            }
            let role = if item.role == "assistant" {
                Role::Assistant
            } else {
                Role::User
            };
            messages.push(Message::text(role, trimmed));
        }
        messages.push(Message::text(Role::User, prompt));

        let mut req = ChatRequest::new(model.clone(), messages);
        req.slot = None;
        req.tools = Arc::from([]);

        let cancel = self.service.shutdown_token().child_token();
        let mut stream = provider
            .stream(req, cancel.clone())
            .await
            .map_err(|e| JsonRpcError::new(error_codes::PROVIDER_ERROR, e.to_string(), None))?;

        let mut answer = String::new();
        let mut reasoning = String::new();
        let mut usage_val: Option<Value> = None;

        let drain = async {
            while let Some(item) = stream.next().await {
                match item {
                    Ok(ChatEvent::TextDelta(txt)) => answer.push_str(&txt),
                    Ok(ChatEvent::ReasoningDelta(r)) => reasoning.push_str(&r),
                    Ok(ChatEvent::Usage(u)) => {
                        usage_val = serde_json::to_value(u).ok();
                    }
                    Ok(ChatEvent::Done { .. }) => break,
                    Ok(_) => {}
                    Err(err) => {
                        return Err(JsonRpcError::new(
                            error_codes::PROVIDER_ERROR,
                            err.to_string(),
                            None,
                        ));
                    }
                }
            }
            Ok(())
        };

        match tokio::time::timeout(std::time::Duration::from_secs(120), drain).await {
            Ok(Ok(())) => {}
            Ok(Err(rpc_err)) => return Err(rpc_err),
            Err(_) => {
                cancel.cancel();
                return Err(JsonRpcError::new(
                    error_codes::PROVIDER_ERROR,
                    "side question request timed out after 120s".to_owned(),
                    None,
                ));
            }
        }

        ok_json(SideQuestionAskResult {
            answer,
            reasoning: if reasoning.trim().is_empty() {
                None
            } else {
                Some(reasoning)
            },
            model,
            provider_id,
            usage: usage_val,
        })
    }

    fn resolve_workspace_opt(&self, workspace: Option<PathBuf>) -> Option<PathBuf> {
        workspace.or_else(|| self.service.active_workspace())
    }

    fn handle_skills_list(&self, mut params: SkillsListParams) -> Result<Value, JsonRpcError> {
        params.workspace = self.resolve_workspace_opt(params.workspace);
        let res = crate::extensions::skills_list(
            self.service.paths(),
            self.service.agent().skills(),
            params,
        )?;
        ok_json(res)
    }

    fn handle_skills_upsert(&self, mut params: SkillsUpsertParams) -> Result<Value, JsonRpcError> {
        params.workspace = self.resolve_workspace_opt(params.workspace);
        let res = crate::extensions::skills_upsert(
            self.service.paths(),
            self.service.agent().skills(),
            params,
        )?;
        ok_json(res)
    }

    fn handle_skills_toggle(&self, mut params: SkillsToggleParams) -> Result<Value, JsonRpcError> {
        params.workspace = self.resolve_workspace_opt(params.workspace);
        let res = crate::extensions::skills_toggle(
            self.service.paths(),
            self.service.agent().skills(),
            params,
        )?;
        ok_json(res)
    }

    fn handle_skills_remove(&self, mut params: SkillsRemoveParams) -> Result<Value, JsonRpcError> {
        params.workspace = self.resolve_workspace_opt(params.workspace);
        let res = crate::extensions::skills_remove(
            self.service.paths(),
            self.service.agent().skills(),
            params,
        )?;
        ok_json(res)
    }

    fn handle_skills_reload(&self, mut params: SkillsReloadParams) -> Result<Value, JsonRpcError> {
        params.workspace = self.resolve_workspace_opt(params.workspace);
        let res = crate::extensions::skills_reload(
            self.service.paths(),
            self.service.agent().skills(),
            params,
        )?;
        ok_json(res)
    }

    async fn handle_mcp_list(&self, mut params: McpListParams) -> Result<Value, JsonRpcError> {
        params.workspace = self.resolve_workspace_opt(params.workspace);
        let res = crate::extensions::mcp_list(
            self.service.paths(),
            self.service.secrets().as_ref(),
            self.service.agent().mcp(),
            params,
        )
        .await?;
        ok_json(res)
    }

    async fn handle_mcp_upsert(&self, mut params: McpUpsertParams) -> Result<Value, JsonRpcError> {
        params.workspace = self.resolve_workspace_opt(params.workspace);
        let res = crate::extensions::mcp_upsert(
            self.service.paths(),
            self.service.secrets().as_ref(),
            self.service.agent().mcp(),
            params,
        )
        .await?;
        ok_json(res)
    }

    async fn handle_mcp_remove(&self, mut params: McpRemoveParams) -> Result<Value, JsonRpcError> {
        params.workspace = self.resolve_workspace_opt(params.workspace);
        let res = crate::extensions::mcp_remove(
            self.service.paths(),
            self.service.secrets().as_ref(),
            self.service.agent().mcp(),
            params,
        )
        .await?;
        ok_json(res)
    }

    async fn handle_mcp_toggle(&self, mut params: McpToggleParams) -> Result<Value, JsonRpcError> {
        params.workspace = self.resolve_workspace_opt(params.workspace);
        let res = crate::extensions::mcp_toggle(
            self.service.paths(),
            self.service.secrets().as_ref(),
            self.service.agent().mcp(),
            params,
        )
        .await?;
        ok_json(res)
    }

    async fn handle_mcp_test(&self, mut params: McpTestParams) -> Result<Value, JsonRpcError> {
        params.workspace = self.resolve_workspace_opt(params.workspace);
        let res = crate::extensions::mcp_test(
            self.service.paths(),
            self.service.secrets().as_ref(),
            self.service.agent().mcp(),
            params,
        )
        .await?;
        ok_json(res)
    }

    async fn handle_mcp_reload(&self, mut params: McpReloadParams) -> Result<Value, JsonRpcError> {
        params.workspace = self.resolve_workspace_opt(params.workspace);
        let res = crate::extensions::mcp_reload(
            self.service.paths(),
            self.service.secrets().as_ref(),
            self.service.agent().mcp(),
            params,
        )
        .await?;
        ok_json(res)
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
        Box::pin(async move {
            let req_id = req.id.clone();
            let req_method = req.method.clone();
            match AssertUnwindSafe(self.dispatch(ctx, req))
                .catch_unwind()
                .await
            {
                Ok(resp) => resp,
                Err(payload) => {
                    let msg = panic_payload_message(payload.as_ref());
                    error!(
                        method = %req_method,
                        panic = %msg,
                        "daemon RPC dispatch panicked"
                    );
                    JsonRpcResponse::err(
                        Some(req_id),
                        JsonRpcError::new(
                            error_codes::INTERNAL_ERROR,
                            format!("internal daemon error in '{req_method}': {msg}"),
                            None,
                        ),
                    )
                }
            }
        })
    }
}

fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_owned()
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

impl DaemonRpcHandler {
    fn handle_terminal_create(&self, params: TerminalCreateParams) -> Result<Value, JsonRpcError> {
        let cwd = match params.cwd {
            Some(c) if c.is_absolute() => c,
            Some(c) => params.workspace.join(c),
            None => params.workspace,
        };
        let info = self
            .service
            .pty_manager()
            .spawn(PtySpawnSpec {
                cwd,
                shell: params.shell,
                args: Vec::new(),
                cols: params.cols,
                rows: params.rows,
                env: Vec::new(),
                max_memory_bytes: None,
            })
            .map_err(exec_to_rpc)?;
        ok_json(TerminalCreateResult {
            id: info.id,
            shell: info.shell,
            cwd: info.cwd,
            pid: info.pid,
            isolation: info.isolation,
        })
    }

    fn handle_terminal_list(&self) -> Result<Value, JsonRpcError> {
        let terminals = self
            .service
            .pty_manager()
            .list()
            .into_iter()
            .map(TerminalSessionDto::from)
            .collect();
        ok_json(TerminalListResult {
            terminals,
            default_isolation: axvel_exec::default_isolation_level(),
        })
    }

    fn handle_terminal_write(&self, params: TerminalWriteParams) -> Result<Value, JsonRpcError> {
        let bytes = BASE64_STANDARD
            .decode(params.data_b64.as_bytes())
            .map_err(|err| {
                JsonRpcError::new(
                    error_codes::INVALID_PARAMS,
                    format!("invalid base64 data_b64: {err}"),
                    None,
                )
            })?;
        self.service
            .pty_manager()
            .write(&params.id, &bytes)
            .map_err(exec_to_rpc)?;
        ok_json(AckResult { ok: true })
    }

    fn handle_terminal_resize(&self, params: TerminalResizeParams) -> Result<Value, JsonRpcError> {
        self.service
            .pty_manager()
            .resize(&params.id, params.cols, params.rows)
            .map_err(exec_to_rpc)?;
        ok_json(AckResult { ok: true })
    }

    fn handle_terminal_history(
        &self,
        params: TerminalHistoryParams,
    ) -> Result<Value, JsonRpcError> {
        let bytes = self
            .service
            .pty_manager()
            .history(&params.id)
            .map_err(exec_to_rpc)?;
        ok_json(TerminalHistoryResult {
            id: params.id,
            data_b64: BASE64_STANDARD.encode(&bytes),
        })
    }

    fn handle_terminal_close(&self, params: TerminalCloseParams) -> Result<Value, JsonRpcError> {
        let ok = self
            .service
            .pty_manager()
            .close(&params.id)
            .map_err(exec_to_rpc)?;
        ok_json(AckResult { ok })
    }

    async fn handle_lsp_status(&self, params: LspStatusParams) -> Result<Value, JsonRpcError> {
        let status = self
            .service
            .lsp_pool()
            .status(params.workspace.as_deref())
            .await;
        ok_json(status)
    }

    async fn handle_lsp_diagnostics(
        &self,
        params: LspDiagnosticsParams,
    ) -> Result<Value, JsonRpcError> {
        let diagnostics = self
            .service
            .lsp_pool()
            .diagnostics(&params.workspace, params.path.as_deref())
            .await;
        let mut total_errors = 0_usize;
        let mut total_warnings = 0_usize;
        for d in &diagnostics {
            match d.severity {
                DiagnosticSeverity::Error => total_errors += 1,
                DiagnosticSeverity::Warning => total_warnings += 1,
                DiagnosticSeverity::Info | DiagnosticSeverity::Hint => {}
            }
        }
        ok_json(LspDiagnosticsResult {
            workspace: params.workspace,
            diagnostics,
            total_errors,
            total_warnings,
        })
    }

    fn handle_hooks_list(&self, params: HooksListParams) -> Result<Value, JsonRpcError> {
        let hooks = self
            .service
            .hook_runner()
            .list_hooks(params.workspace.as_deref())
            .map_err(internal_err)?;
        ok_json(HooksListResult { hooks })
    }

    async fn handle_usage_summary(
        &self,
        params: UsageSummaryParams,
    ) -> Result<Value, JsonRpcError> {
        let summary = self
            .service
            .store()
            .usage_summary(params.session_id.as_ref(), params.days)
            .await
            .map_err(core_to_rpc)?;
        ok_json(summary)
    }

    async fn handle_orchestrator_start(
        &self,
        params: OrchestratorStartParams,
    ) -> Result<Value, JsonRpcError> {
        let snap = self
            .service
            .orchestrator()
            .start_run(StartRunRequest {
                session_id: params.session_id.to_string(),
                workspace: params.workspace,
                goal: params.goal,
                auto_approve_plan: params.auto_approve_plan.unwrap_or(false),
                max_local_slots: params.max_local_slots,
                max_cloud_slots: params.max_cloud_slots,
            })
            .await
            .map_err(orchestrator_to_rpc)?;
        ok_json(OrchestratorRunResult {
            run: snap.run.into(),
            nodes: snap.nodes.into_iter().map(Into::into).collect(),
            slots: snap.slots.into(),
        })
    }

    async fn handle_orchestrator_list(
        &self,
        params: OrchestratorListParams,
    ) -> Result<Value, JsonRpcError> {
        let (runs, slots) = self
            .service
            .orchestrator()
            .list_runs(params.session_id.as_ref().map(SessionId::as_str))
            .await
            .map_err(orchestrator_to_rpc)?;
        ok_json(OrchestratorListResult {
            runs: runs.into_iter().map(Into::into).collect(),
            slots: slots.into(),
        })
    }

    async fn handle_orchestrator_get(
        &self,
        params: OrchestratorGetParams,
    ) -> Result<Value, JsonRpcError> {
        let snap = self
            .service
            .orchestrator()
            .get_run(&params.run_id)
            .await
            .map_err(orchestrator_to_rpc)?;
        ok_json(OrchestratorGetResult {
            run: snap.run.into(),
            nodes: snap.nodes.into_iter().map(Into::into).collect(),
            artifacts: snap.artifacts,
            slots: snap.slots.into(),
        })
    }

    async fn handle_orchestrator_approve_plan(
        &self,
        params: OrchestratorApprovePlanParams,
    ) -> Result<Value, JsonRpcError> {
        let snap = self
            .service
            .orchestrator()
            .approve_plan(&params.run_id)
            .await
            .map_err(orchestrator_to_rpc)?;
        ok_json(OrchestratorRunResult {
            run: snap.run.into(),
            nodes: snap.nodes.into_iter().map(Into::into).collect(),
            slots: snap.slots.into(),
        })
    }

    async fn handle_orchestrator_request_plan_changes(
        &self,
        params: OrchestratorRequestPlanChangesParams,
    ) -> Result<Value, JsonRpcError> {
        let snap = self
            .service
            .orchestrator()
            .request_plan_changes(&params.run_id, &params.feedback)
            .await
            .map_err(orchestrator_to_rpc)?;
        ok_json(OrchestratorRunResult {
            run: snap.run.into(),
            nodes: snap.nodes.into_iter().map(Into::into).collect(),
            slots: snap.slots.into(),
        })
    }

    async fn handle_orchestrator_retry_node(
        &self,
        params: OrchestratorRetryNodeParams,
    ) -> Result<Value, JsonRpcError> {
        let snap = self
            .service
            .orchestrator()
            .retry_node(&params.run_id, &params.node_id)
            .await
            .map_err(orchestrator_to_rpc)?;
        ok_json(OrchestratorRunResult {
            run: snap.run.into(),
            nodes: snap.nodes.into_iter().map(Into::into).collect(),
            slots: snap.slots.into(),
        })
    }

    async fn handle_orchestrator_cancel(
        &self,
        params: OrchestratorCancelParams,
    ) -> Result<Value, JsonRpcError> {
        let (ok, run, slots) = self
            .service
            .orchestrator()
            .cancel_run(&params.run_id)
            .await
            .map_err(orchestrator_to_rpc)?;
        ok_json(OrchestratorCancelResult {
            ok,
            run: run.into(),
            slots: slots.into(),
        })
    }

    async fn handle_artifacts_list(
        &self,
        params: ArtifactsListParams,
    ) -> Result<Value, JsonRpcError> {
        let list = self
            .service
            .artifacts()
            .list_artifacts(
                params.session_id.as_ref().map(SessionId::as_str),
                params.run_id.as_deref(),
            )
            .await
            .map_err(artifact_to_rpc)?;
        ok_json(ArtifactsListResult {
            artifacts: list.into_iter().map(Into::into).collect(),
        })
    }

    async fn handle_artifacts_get(
        &self,
        params: ArtifactsGetParams,
    ) -> Result<Value, JsonRpcError> {
        let doc = self
            .service
            .artifacts()
            .get_artifact(&params.artifact_id, params.version)
            .await
            .map_err(artifact_to_rpc)?;
        ok_json(ArtifactsGetResult {
            artifact: doc.into(),
        })
    }

    async fn handle_artifacts_comment(
        &self,
        params: ArtifactsCommentParams,
    ) -> Result<Value, JsonRpcError> {
        let comment = self
            .service
            .artifacts()
            .add_comment(AddCommentRequest {
                artifact_id: params.artifact_id,
                version: params.version,
                line_start: params.line_start,
                line_end: params.line_end,
                section: params.section,
                author: params.author.unwrap_or_else(|| "user".to_owned()),
                body: params.body,
            })
            .await
            .map_err(artifact_to_rpc)?;
        self.publish_artifact_refresh(&comment.artifact_id, Some(comment.version))
            .await;
        ok_json(ArtifactsCommentResult {
            comment: comment.into(),
        })
    }

    async fn handle_artifacts_resolve_comment(
        &self,
        params: ArtifactsResolveCommentParams,
    ) -> Result<Value, JsonRpcError> {
        let comment = self
            .service
            .artifacts()
            .resolve_comment(&params.comment_id, params.resolved)
            .await
            .map_err(artifact_to_rpc)?;
        self.publish_artifact_refresh(&comment.artifact_id, Some(comment.version))
            .await;
        ok_json(ArtifactsResolveCommentResult {
            comment: comment.into(),
        })
    }

    async fn handle_artifacts_set_status(
        &self,
        params: ArtifactsSetStatusParams,
    ) -> Result<Value, JsonRpcError> {
        let summary = self
            .service
            .artifacts()
            .set_status(&params.artifact_id, params.status.into())
            .await
            .map_err(artifact_to_rpc)?;
        self.publish_artifact_refresh(&summary.artifact_id, Some(summary.version))
            .await;
        ok_json(ArtifactsSetStatusResult {
            artifact: summary.into(),
        })
    }

    async fn publish_artifact_refresh(&self, artifact_id: &str, version: Option<u32>) {
        let Ok(doc) = self
            .service
            .artifacts()
            .get_artifact(artifact_id, version)
            .await
        else {
            return;
        };
        let sid: Option<SessionId> = doc.session_id.parse().ok();
        if let Ok(payload) = serde_json::to_value(ArtifactUpdatedData {
            artifact_id: doc.artifact_id,
            kind: doc.kind.as_str().to_owned(),
            title: doc.title,
            body: doc.content,
            run_id: doc.run_id,
            node_id: doc.node_id,
            version: Some(doc.latest_version),
            status: Some(doc.status.into()),
            body_hash: Some(doc.body_hash),
        }) {
            let _ = self
                .service
                .event_bus()
                .publish(sid, EventTopic::ArtifactUpdated, payload)
                .await;
        }
    }

    fn enforce_browser_url_policy(
        &self,
        session_id: &SessionId,
        raw_url: &str,
        user_initiated: bool,
    ) -> Result<(), JsonRpcError> {
        let allow_file = self.service.config().browser.allow_file_urls;
        match classify_url(raw_url, allow_file) {
            UrlClassification::Local { .. } => Ok(()),
            UrlClassification::Blocked { reason } => Err(JsonRpcError::new(
                error_codes::POLICY_DENIED,
                format!("blocked URL '{raw_url}': {reason}"),
                None,
            )),
            UrlClassification::External { host, .. } => {
                if user_initiated && host != "file" {
                    return Ok(());
                }
                let eval = {
                    let policy = self
                        .service
                        .agent()
                        .policy()
                        .read()
                        .map_err(|_| internal_err("policy lock poisoned"))?;
                    policy.evaluate(Some(session_id), "browser_navigate", &Effects::Net(host))
                };
                match eval.decision {
                    PolicyDecision::Allow => Ok(()),
                    PolicyDecision::Ask | PolicyDecision::Deny => Err(JsonRpcError::new(
                        error_codes::POLICY_DENIED,
                        format!(
                            "browser navigation to external URL '{raw_url}' denied by policy: {}",
                            eval.reason
                        ),
                        None,
                    )),
                }
            }
        }
    }

    fn enforce_browser_eval_policy(
        &self,
        session_id: &SessionId,
        script: &str,
    ) -> Result<(), JsonRpcError> {
        let preview: String = script.chars().take(60).collect();
        let eval = {
            let policy = self
                .service
                .agent()
                .policy()
                .read()
                .map_err(|_| internal_err("policy lock poisoned"))?;
            policy.evaluate(
                Some(session_id),
                "browser_eval",
                &Effects::Exec {
                    cmd: format!("browser_eval {preview}"),
                    cwd: None,
                },
            )
        };
        match eval.decision {
            PolicyDecision::Allow => Ok(()),
            PolicyDecision::Ask | PolicyDecision::Deny => Err(JsonRpcError::new(
                error_codes::POLICY_DENIED,
                format!("browser eval denied by policy: {}", eval.reason),
                None,
            )),
        }
    }

    async fn handle_browser_open(&self, params: BrowserOpenParams) -> Result<Value, JsonRpcError> {
        if let Some(ref url) = params.url {
            self.enforce_browser_url_policy(&params.session_id, url, params.user_initiated)?;
        }
        let page = self
            .service
            .browser_manager()
            .open(&params.session_id, params.url.as_deref(), params.viewport)
            .await
            .map_err(browser_to_rpc)?;
        ok_json(BrowserPageResult { page })
    }

    async fn handle_browser_navigate(
        &self,
        params: BrowserNavigateParams,
    ) -> Result<Value, JsonRpcError> {
        self.enforce_browser_url_policy(&params.session_id, &params.url, params.user_initiated)?;
        let page = self
            .service
            .browser_manager()
            .navigate(&params.session_id, &params.url, None)
            .await
            .map_err(browser_to_rpc)?;
        ok_json(BrowserPageResult { page })
    }

    async fn handle_browser_action(
        &self,
        params: BrowserActionParams,
    ) -> Result<Value, JsonRpcError> {
        if params.action == BrowserActionKind::Eval {
            let script = params.script.as_deref().unwrap_or("");
            self.enforce_browser_eval_policy(&params.session_id, script)?;
        }
        let res = self
            .service
            .browser_manager()
            .execute_action(&params)
            .await
            .map_err(browser_to_rpc)?;
        ok_json(res)
    }

    async fn handle_browser_snapshot(
        &self,
        params: BrowserSnapshotParams,
    ) -> Result<Value, JsonRpcError> {
        let snap = self
            .service
            .browser_manager()
            .dom_snapshot(&params.session_id)
            .await
            .map_err(browser_to_rpc)?;
        ok_json(snap)
    }

    async fn handle_browser_screenshot(
        &self,
        params: BrowserScreenshotParams,
    ) -> Result<Value, JsonRpcError> {
        let shot = self
            .service
            .browser_manager()
            .screenshot(&params.session_id, params.full_page.unwrap_or(false))
            .await
            .map_err(browser_to_rpc)?;
        ok_json(shot)
    }

    async fn handle_browser_console(
        &self,
        params: BrowserConsoleParams,
    ) -> Result<Value, JsonRpcError> {
        let entries = self
            .service
            .browser_manager()
            .console(&params.session_id, params.limit)
            .await
            .map_err(browser_to_rpc)?;
        ok_json(BrowserConsoleResult { entries })
    }

    async fn handle_browser_network(
        &self,
        params: BrowserNetworkParams,
    ) -> Result<Value, JsonRpcError> {
        let entries = self
            .service
            .browser_manager()
            .network(
                &params.session_id,
                params.errors_only.unwrap_or(false),
                params.limit,
            )
            .await
            .map_err(browser_to_rpc)?;
        ok_json(BrowserNetworkResult { entries })
    }

    async fn handle_browser_status(
        &self,
        params: BrowserStatusParams,
    ) -> Result<Value, JsonRpcError> {
        let status = self
            .service
            .browser_manager()
            .status(&params.session_id)
            .await
            .map_err(browser_to_rpc)?;
        ok_json(status)
    }

    async fn handle_browser_close(
        &self,
        params: BrowserCloseParams,
    ) -> Result<Value, JsonRpcError> {
        let closed = self
            .service
            .browser_manager()
            .close(&params.session_id)
            .await
            .map_err(browser_to_rpc)?;
        ok_json(BrowserCloseResult { closed })
    }
}

fn exec_to_rpc(err: ExecError) -> JsonRpcError {
    let code = match &err {
        ExecError::NotFound(_) => error_codes::NOT_FOUND,
        ExecError::InvalidDimensions { .. } | ExecError::InvalidCwd(_) => {
            error_codes::INVALID_PARAMS
        }
        _ => error_codes::INTERNAL_ERROR,
    };
    JsonRpcError::new(code, err.to_string(), None)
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

fn endpoint_kind_str(kind: EndpointKind) -> &'static str {
    match kind {
        EndpointKind::OpenAiCompat => "open_ai_compat",
        EndpointKind::Anthropic => "anthropic",
        EndpointKind::Gemini => "gemini",
        EndpointKind::Mock => "mock",
    }
}

fn endpoint_status_to_dto(ep: EndpointStatus) -> ProviderEndpointDto {
    ProviderEndpointDto {
        id: ep.id,
        kind: endpoint_kind_str(ep.kind).to_owned(),
        base_url: ep.base_url,
        is_local: ep.is_local,
        default_model: ep.default_model,
        models: ep.models,
        healthy: ep.healthy,
        ewma_latency_ms: ep.ewma_latency_ms,
        has_api_key: ep.has_api_key,
        last_error: ep.last_error,
    }
}

fn normalize_path_key(path: &Path) -> String {
    let raw = path
        .canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .replace('\\', "/");
    if cfg!(windows) {
        raw.to_ascii_lowercase()
    } else {
        raw
    }
}

fn collect_gguf_files(inputs: &[PathBuf]) -> Vec<PathBuf> {
    fn walk_dir(dir: &Path, depth: usize, seen: &mut HashSet<String>, out: &mut Vec<PathBuf>) {
        if depth > 4 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                walk_dir(&path, depth + 1, seen, out);
            } else if ft.is_file() && is_gguf_path(&path) {
                let key = normalize_path_key(&path);
                if seen.insert(key) {
                    out.push(path);
                }
            }
        }
    }

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for input in inputs {
        if input.is_file() {
            if is_gguf_path(input) && seen.insert(normalize_path_key(input)) {
                out.push(input.clone());
            }
        } else if input.is_dir() {
            walk_dir(input, 0, &mut seen, &mut out);
        }
    }
    out.sort();
    out
}

fn is_gguf_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"))
}

fn inspect_local_gguf(
    path: &Path,
    hw: &HardwareSnapshot,
    ctx: u32,
) -> Option<(u64, Option<String>, Value)> {
    let meta_fs = std::fs::metadata(path).ok()?;
    if !meta_fs.is_file() {
        return None;
    }
    let bytes = meta_fs.len();
    if bytes < 16 {
        return None;
    }

    let mut magic = [0_u8; 4];
    {
        let mut f = std::fs::File::open(path).ok()?;
        f.read_exact(&mut magic).ok()?;
    }
    if &magic != b"GGUF" {
        return None;
    }

    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("model.gguf")
        .to_owned();
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("local-model")
        .to_owned();

    let gguf = parse_gguf_file_header(path).unwrap_or_else(|_| GgufMetadata {
        version: 3,
        tensor_count: 0,
        architecture: "llama".to_owned(),
        name: Some(stem.clone()),
        file_type: None,
        block_count: None,
        head_count: None,
        head_count_kv: None,
        embedding_length: None,
        head_dim: None,
        context_length: None,
    });

    let quant = gguf_quant_label(&gguf, &file_name);
    let (verdict, total_required_bytes, budget_bytes, utilization) =
        compute_local_fit(&stem, bytes, &gguf, hw, ctx);

    let meta_json = json!({
        "name": gguf.name,
        "architecture": gguf.architecture,
        "context_length": gguf.context_length,
        "block_count": gguf.block_count,
        "head_count": gguf.head_count,
        "head_count_kv": gguf.head_count_kv,
        "head_dim": gguf.head_dim,
        "fit_verdict": verdict,
        "total_required_bytes": total_required_bytes,
        "budget_bytes": budget_bytes,
        "utilization": utilization,
    });
    Some((bytes, quant, meta_json))
}

fn compute_local_fit(
    id: &str,
    weights_bytes: u64,
    gguf: &GgufMetadata,
    hw: &HardwareSnapshot,
    ctx: u32,
) -> (String, u64, u64, f32) {
    let candidate = ModelCandidate {
        id: id.to_owned(),
        role: ModelRole::Coder,
        quality_tier: 1,
        weights_bytes,
        gguf: gguf.clone(),
    };
    let score = score_model_fit(hw, &candidate, ctx.max(512), &KvCacheProfile::F16);
    let best_vram = hw
        .gpus
        .iter()
        .map(|g| g.vram_total_bytes)
        .max()
        .unwrap_or(0);
    let ram_avail = hw.memory.available_bytes;
    let combined = best_vram.saturating_add(ram_avail);
    let (verdict, budget_bytes) = match score.verdict {
        FitVerdict::FitsGpu => ("fits_gpu", best_vram),
        FitVerdict::FitsOffload => ("fits_offload", combined),
        FitVerdict::FitsCpu => ("fits_cpu", ram_avail),
        FitVerdict::TooLarge => ("too_large", ram_avail.max(best_vram)),
    };
    let utilization = if budget_bytes == 0 {
        1.0
    } else {
        (score.memory.total_bytes as f64 / budget_bytes as f64) as f32
    };
    (
        verdict.to_owned(),
        score.memory.total_bytes,
        budget_bytes,
        utilization,
    )
}

fn installed_record_to_dto(
    r: InstalledModelRecord,
    hw: &HardwareSnapshot,
    ctx: u32,
) -> InstalledModelDto {
    let name = r
        .meta_json
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let architecture = r
        .meta_json
        .get("architecture")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let context_length = r
        .meta_json
        .get("context_length")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());

    let mut fit_verdict = r
        .meta_json
        .get("fit_verdict")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut total_required_bytes = r
        .meta_json
        .get("total_required_bytes")
        .and_then(Value::as_u64);
    let mut budget_bytes = r.meta_json.get("budget_bytes").and_then(Value::as_u64);
    let mut utilization = r
        .meta_json
        .get("utilization")
        .and_then(Value::as_f64)
        .map(|v| v as f32);

    if fit_verdict.is_none() && r.bytes > 0 {
        let fallback_gguf = GgufMetadata {
            version: 3,
            tensor_count: 0,
            architecture: architecture.clone().unwrap_or_else(|| "llama".to_owned()),
            name: name.clone(),
            file_type: None,
            block_count: r
                .meta_json
                .get("block_count")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok()),
            head_count: r
                .meta_json
                .get("head_count")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok()),
            head_count_kv: r
                .meta_json
                .get("head_count_kv")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok()),
            embedding_length: None,
            head_dim: r
                .meta_json
                .get("head_dim")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok()),
            context_length,
        };
        let (v, req, bud, util) =
            compute_local_fit(r.id.as_str(), r.bytes, &fallback_gguf, hw, ctx);
        fit_verdict = Some(v);
        total_required_bytes = Some(req);
        budget_bytes = Some(bud);
        utilization = Some(util);
    }

    InstalledModelDto {
        id: r.id,
        repo: r.repo,
        file: r.file,
        path: r.path,
        sha256: r.sha256,
        bytes: r.bytes,
        format: r.format,
        quant: r.quant,
        name,
        architecture,
        context_length,
        fit_verdict,
        total_required_bytes,
        budget_bytes,
        utilization,
    }
}

fn artifact_to_rpc(err: ArtifactError) -> JsonRpcError {
    let code = match &err {
        ArtifactError::NotFound(_) | ArtifactError::InvalidVersion { .. } => error_codes::NOT_FOUND,
        ArtifactError::InvalidInput(_) => error_codes::INVALID_PARAMS,
        _ => error_codes::INTERNAL_ERROR,
    };
    JsonRpcError::new(code, err.to_string(), None)
}

fn browser_to_rpc(err: BrowserError) -> JsonRpcError {
    let code = match &err {
        BrowserError::UrlBlocked { .. } | BrowserError::ApprovalRequired { .. } => {
            error_codes::POLICY_DENIED
        }
        BrowserError::SessionNotFound(_) => error_codes::NOT_FOUND,
        BrowserError::InvalidInput(_) => error_codes::INVALID_PARAMS,
        _ => error_codes::INTERNAL_ERROR,
    };
    JsonRpcError::new(code, err.to_string(), None)
}

fn orchestrator_to_rpc(err: OrchestratorError) -> JsonRpcError {
    let code = match &err {
        OrchestratorError::NotFound(_) => error_codes::NOT_FOUND,
        OrchestratorError::InvalidGraph(_) | OrchestratorError::InvalidState(_) => {
            error_codes::INVALID_PARAMS
        }
        OrchestratorError::Cancelled => error_codes::CANCELLED,
        OrchestratorError::Provider(_) => error_codes::PROVIDER_ERROR,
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

fn daemon_to_rpc(err: DaemonError) -> JsonRpcError {
    let code = match &err {
        DaemonError::Code(CodeError::PathTraversal { .. }) => error_codes::POLICY_DENIED,
        DaemonError::Code(CodeError::Io(io_err)) | DaemonError::Io(io_err)
            if io_err.kind() == std::io::ErrorKind::NotFound =>
        {
            error_codes::NOT_FOUND
        }
        DaemonError::Provider(_) => error_codes::PROVIDER_ERROR,
        DaemonError::Git(_) => error_codes::INVALID_PARAMS,
        _ => error_codes::INTERNAL_ERROR,
    };
    JsonRpcError::new(code, err.to_string(), None)
}

const MAX_AUTO_TITLE_CHARS: usize = 56;
const MIN_WORD_BOUNDARY_CHARS: usize = 24;

fn is_default_session_title(session: &SessionSummary) -> bool {
    let trimmed = session.title.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("new session") {
        return true;
    }
    match session.workspace_root.file_name().and_then(|s| s.to_str()) {
        Some(folder) => trimmed.eq_ignore_ascii_case(folder.trim()),
        None => trimmed.eq_ignore_ascii_case("workspace"),
    }
}

fn summarize_prompt_title(input: &[ContentPart]) -> Option<String> {
    let mut text_parts = Vec::new();
    let mut first_file: Option<String> = None;

    for part in input {
        match part {
            ContentPart::Text { text } => {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    text_parts.push(trimmed);
                }
            }
            ContentPart::FileRef { path } => {
                if first_file.is_none() {
                    first_file = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .map(str::to_owned)
                        .or_else(|| {
                            let s = path.to_string_lossy();
                            let trimmed = s.trim();
                            (!trimmed.is_empty()).then(|| trimmed.to_owned())
                        });
                }
            }
            ContentPart::ImageBlob { .. } => {}
        }
    }

    let collapsed = text_parts
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    let cleaned = strip_leading_markdown_and_punct(&collapsed);
    let source = if cleaned.is_empty() {
        first_file.as_deref()?
    } else {
        cleaned
    };
    let source = source.trim();
    if source.is_empty() {
        return None;
    }

    Some(truncate_title_cleanly(source, MAX_AUTO_TITLE_CHARS))
}

fn strip_leading_markdown_and_punct(input: &str) -> &str {
    let mut s = input.trim_start();
    loop {
        let before = s;
        s = s.trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '#' | '>' | '-' | '*' | '+' | '•' | '~' | '`' | '_')
        });
        if s == "[ ]" || s == "[x]" || s == "[X]" {
            s = "";
        } else if let Some(rest) = s
            .strip_prefix("[ ] ")
            .or_else(|| s.strip_prefix("[x] "))
            .or_else(|| s.strip_prefix("[X] "))
        {
            s = rest;
        }
        s = s.trim_start_matches(|c: char| {
            c.is_whitespace()
                || c.is_ascii_punctuation()
                || matches!(c, '•' | '–' | '—' | '“' | '”' | '‘' | '’')
        });
        if s == before {
            break;
        }
    }
    s
}

fn truncate_title_cleanly(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_owned();
    }
    let budget = max_chars.saturating_sub(1);
    let prefix: String = input.chars().take(budget).collect();
    let sliced = match prefix.rfind(' ') {
        Some(idx) if prefix[..idx].chars().count() >= MIN_WORD_BOUNDARY_CHARS => &prefix[..idx],
        _ => prefix.as_str(),
    };
    let trimmed = sliced.trim_end_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '.' | ','
                    | ':'
                    | ';'
                    | '!'
                    | '?'
                    | '-'
                    | '_'
                    | '/'
                    | '\\'
                    | '('
                    | '['
                    | '{'
                    | '"'
                    | '\''
            )
    });
    let base = if trimmed.is_empty() {
        prefix.trim_end()
    } else {
        trimmed
    };
    format!("{base}…")
}

fn is_inside_temp_dir(path: &Path) -> bool {
    let norm_temp = normalize_workspace_path(&std::env::temp_dir());
    let norm_path = normalize_workspace_path(path);
    #[cfg(not(windows))]
    {
        norm_path.starts_with(&norm_temp)
    }
    #[cfg(windows)]
    {
        if norm_path.starts_with(&norm_temp) {
            return true;
        }
        let temp_s = norm_temp
            .to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase();
        let path_s = norm_path
            .to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase();
        path_s == temp_s
            || path_s
                .strip_prefix(&temp_s)
                .is_some_and(|rest| rest.starts_with('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axvel_protocol::ids::{SessionId, WorkspaceId};
    use axvel_protocol::methods::SessionMode;

    fn sample_session(title: &str, workspace_root: &str) -> SessionSummary {
        serde_json::from_value(json!({
            "id": SessionId::new(),
            "workspace_id": WorkspaceId::new(),
            "workspace_root": workspace_root,
            "title": title,
            "mode": SessionMode::Auto,
            "status": "active",
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z"
        }))
        .expect("sample session")
    }

    #[test]
    fn detects_default_and_workspace_titles() {
        assert!(is_default_session_title(&sample_session(
            "",
            "c:/work/Axvel"
        )));
        assert!(is_default_session_title(&sample_session(
            "   ",
            "c:/work/Axvel"
        )));
        assert!(is_default_session_title(&sample_session(
            "New Session",
            "c:/work/Axvel"
        )));
        assert!(is_default_session_title(&sample_session(
            "new session",
            "c:/work/Axvel"
        )));
        assert!(is_default_session_title(&sample_session(
            "Axvel",
            "c:/work/Axvel"
        )));
        assert!(is_default_session_title(&sample_session(
            "axvel",
            "c:/work/Axvel"
        )));
        assert!(!is_default_session_title(&sample_session(
            "Fix sidebar duplicate sessions",
            "c:/work/Axvel"
        )));
    }

    #[test]
    fn summarize_prompt_title_collapses_strips_and_truncates_cleanly() {
        let md_prompt = vec![ContentPart::Text {
            text: "\n  ##  [x]  Fix   duplicate\n\nsessions   when clicking + New Session  "
                .to_owned(),
        }];
        let title = summarize_prompt_title(&md_prompt).expect("title");
        assert_eq!(title, "Fix duplicate sessions when clicking + New Session");

        let long_prompt = vec![ContentPart::Text {
            text: "Implement lazy draft session state and automatic title derivation across daemon and desktop UI components".to_owned(),
        }];
        let truncated = summarize_prompt_title(&long_prompt).expect("truncated");
        assert!(truncated.ends_with('…'));
        assert!(truncated.chars().count() <= MAX_AUTO_TITLE_CHARS);
        assert!(truncated.chars().count() >= 40);

        let file_only = vec![ContentPart::FileRef {
            path: PathBuf::from("src/components/Sidebar.svelte"),
        }];
        assert_eq!(
            summarize_prompt_title(&file_only).as_deref(),
            Some("Sidebar.svelte")
        );

        let punct_only = vec![ContentPart::Text {
            text: "### --- *** ```".to_owned(),
        }];
        assert_eq!(summarize_prompt_title(&punct_only), None);
    }
}
