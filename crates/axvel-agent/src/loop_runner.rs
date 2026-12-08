//! Multi-turn agent execution loop, SQLite persistence, policy/approval gating,
//! tool-call fallback repair, and chat/checkpoint rewind.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::Instant;

use axvel_browser::BrowserManager;
use axvel_core::config::ContextConfig;
use axvel_core::{
    ApprovalRecord, BlobStore, CheckpointRecord, EventBus, Store, ToolCallRecord, TurnRecord,
};
use axvel_hooks::{HookDecision, HookEvent, HookPayload, HookRunner};
use axvel_inference::providers::{
    ChatEvent, Message, MessagePart, Provider, ProviderRouter, Role, TokenUsage,
};
use axvel_lsp::{LspPool, normalize_display_path};
use axvel_protocol::events::{
    ArtifactUpdatedData, CheckpointCreatedData, CompactionCompletedData, ContextUsageData,
    DiagnosticItem, DiagnosticSeverity, DiagnosticsUpdatedData, EventTopic, MessageDeltaData,
    TaskUpdatedData, ToolFinishedData, ToolStartedData, TurnCompletedData, TurnFailedData,
    TurnStartedData,
};
use axvel_protocol::ids::{CheckpointId, SessionId, ToolCallId};
use axvel_protocol::methods::{
    ApprovalDecision, ApprovalRespondParams, ApprovalScope, ContentPart, RewindScope,
    SessionDiffResult, SessionMode, SessionSummary, TurnUsageDto,
};
use chrono::Utc;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use crate::context::{ContextEngine, MessageRecordLite, parse_and_validate_compaction};
use crate::error::AgentError;
use crate::mcp::{McpHost, compact_tool_schema, extract_mcp_mentions};
use crate::policy::{ApprovalBroker, Effects, PolicyDecision, PolicyEngine};
use crate::skills::{SkillRegistry, extract_slash_skill_slugs};
use crate::snapshot::{
    capture_workspace_snapshot, diff_workspace_against_snapshot, restore_workspace_snapshot,
};
use crate::tools::{ReadTracker, ToolCtx, ToolRegistry, discover_nested_agents_md};

const MAX_TOOL_REPAIR_RETRIES: usize = 2;

struct SessionRuntime {
    summary: SessionSummary,
    context: ContextEngine,
    read_tracker: StdMutex<ReadTracker>,
    loaded_skills: StdMutex<HashSet<String>>,
    disclosed_mcp_servers: HashSet<String>,
    disclosed_agents: HashSet<PathBuf>,
}

/// Request parameters for executing an isolated subagent task (used by `axvel-orchestrator`).
#[derive(Debug, Clone)]
pub struct SubagentTaskRequest {
    /// Working directory or isolated Git worktree root.
    pub workspace: PathBuf,
    /// Optional parent session ID used for policy/approval scoping and diagnostics events.
    pub parent_session_id: Option<SessionId>,
    /// Specialized role label (e.g. `"coder"`, `"reviewer"`, `"debugger"`).
    pub role: String,
    /// Optional explicit model/profile override (`"endpoint::model"` or `"model"`).
    pub profile_override: Option<String>,
    /// System prompt for the subagent role.
    pub system_prompt: String,
    /// Concrete task prompt for this node.
    pub user_prompt: String,
    /// When `true`, tools with mutating effects are denied.
    pub read_only: bool,
    /// Maximum model/tool iterations for this subagent task.
    pub max_steps: usize,
}

/// Result produced by [`AgentRunner::run_subagent_task`].
#[derive(Debug, Clone)]
pub struct SubagentTaskResult {
    /// Final assistant text output.
    pub text: String,
    /// Workspace-relative paths modified by `edit_file` / `write_file`.
    pub edited_files: Vec<String>,
    /// Final post-edit LSP error count observed on modified files.
    pub lsp_error_count: usize,
    /// Formatted LSP error summary if errors remained on modified files.
    pub lsp_error_summary: Option<String>,
    /// Total number of tool calls executed.
    pub tool_calls: usize,
}

/// Prepared turn handle returned by [`AgentRunner::prepare_turn`].
pub struct PreparedTurn {
    /// Persisted turn row.
    pub turn: TurnRecord,
    /// Pre-turn checkpoint row.
    pub checkpoint: CheckpointRecord,
    /// Cancellation token bound to this turn.
    pub cancel: CancellationToken,
}

/// Multi-turn agent runtime coordinating context, provider streaming, tools, policy,
/// approvals, SQLite persistence, and event emission.
#[derive(Clone)]
pub struct AgentRunner {
    store: Store,
    blobs: BlobStore,
    event_bus: EventBus,
    router: Arc<ProviderRouter>,
    policy: Arc<RwLock<PolicyEngine>>,
    approvals: Arc<ApprovalBroker>,
    skills: Arc<RwLock<SkillRegistry>>,
    mcp: Arc<McpHost>,
    tools: Arc<ToolRegistry>,
    lsp: Arc<LspPool>,
    hooks: Arc<HookRunner>,
    browser: Option<Arc<BrowserManager>>,
    context_cfg: ContextConfig,
    default_max_steps: usize,
    sessions: Arc<AsyncMutex<HashMap<SessionId, Arc<AsyncMutex<SessionRuntime>>>>>,
    active_cancels: Arc<StdMutex<HashMap<SessionId, CancellationToken>>>,
}

struct ToolExecOutcome {
    edited: bool,
    lsp_error_count: usize,
    lsp_error_summary: Option<String>,
}

impl AgentRunner {
    /// Construct a new [`AgentRunner`].
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        store: Store,
        blobs: BlobStore,
        event_bus: EventBus,
        router: Arc<ProviderRouter>,
        policy: Arc<RwLock<PolicyEngine>>,
        approvals: Arc<ApprovalBroker>,
        skills: Arc<RwLock<SkillRegistry>>,
        mcp: Arc<McpHost>,
        tools: Arc<ToolRegistry>,
        context_cfg: ContextConfig,
    ) -> Self {
        let default_max_steps = context_cfg.max_steps_per_turn.max(1);
        Self {
            store,
            blobs,
            event_bus,
            router,
            policy,
            approvals,
            skills,
            mcp,
            tools,
            lsp: Arc::new(LspPool::default()),
            hooks: Arc::new(HookRunner::empty()),
            browser: None,
            context_cfg,
            default_max_steps,
            sessions: Arc::new(AsyncMutex::new(HashMap::new())),
            active_cancels: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    /// Override the default per-turn step limit (`[agent] max_steps`).
    #[must_use]
    pub fn with_max_steps(mut self, max_steps: usize) -> Self {
        self.default_max_steps = max_steps.max(1);
        self
    }

    /// Attach a shared [`LspPool`] for post-edit diagnostics and bounded self-heal.
    #[must_use]
    pub fn with_lsp(mut self, lsp: Arc<LspPool>) -> Self {
        self.lsp = lsp;
        self
    }

    /// Attach a shared [`HookRunner`] for external lifecycle hooks.
    #[must_use]
    pub fn with_hooks(mut self, hooks: Arc<HookRunner>) -> Self {
        self.hooks = hooks;
        self
    }

    /// Attach a shared [`BrowserManager`] for session-scoped browser tools.
    #[must_use]
    pub fn with_browser(mut self, browser: Arc<BrowserManager>) -> Self {
        self.browser = Some(browser);
        self
    }

    /// Borrow the optional headless browser manager.
    #[must_use]
    pub fn browser(&self) -> Option<&Arc<BrowserManager>> {
        self.browser.as_ref()
    }

    /// Borrow the shared LSP client pool.
    #[must_use]
    pub fn lsp(&self) -> &Arc<LspPool> {
        &self.lsp
    }

    /// Borrow the shared lifecycle hook runner.
    #[must_use]
    pub fn hooks(&self) -> &Arc<HookRunner> {
        &self.hooks
    }

    /// Borrow the shared policy engine.
    #[must_use]
    pub fn policy(&self) -> &Arc<RwLock<PolicyEngine>> {
        &self.policy
    }

    /// Borrow the shared approval broker.
    #[must_use]
    pub fn approvals(&self) -> &Arc<ApprovalBroker> {
        &self.approvals
    }

    /// Borrow the shared skill registry.
    #[must_use]
    pub fn skills(&self) -> &Arc<RwLock<SkillRegistry>> {
        &self.skills
    }

    /// Borrow the shared MCP host.
    #[must_use]
    pub fn mcp(&self) -> &Arc<McpHost> {
        &self.mcp
    }

    /// Borrow the fixed tool registry.
    #[must_use]
    pub fn tools(&self) -> &Arc<ToolRegistry> {
        &self.tools
    }

    /// Borrow the inference provider router.
    #[must_use]
    pub fn router(&self) -> &Arc<ProviderRouter> {
        &self.router
    }

    /// Prepare a new turn on `session_id`: validates no turn is already running, takes a
    /// pre-turn checkpoint, creates the SQLite `turns` row, and emits `checkpoint.created` + `turn.started`.
    pub async fn prepare_turn(&self, session_id: &SessionId) -> Result<PreparedTurn, AgentError> {
        let session = self.store.get_session(session_id).await?;
        let cancel = CancellationToken::new();

        {
            let mut active = self
                .active_cancels
                .lock()
                .map_err(|_| AgentError::Cancelled)?;
            if active.contains_key(session_id) {
                return Err(AgentError::SessionBusy(session_id.clone()));
            }
            active.insert(session_id.clone(), cancel.clone());
        }

        let res = self.prepare_turn_inner(&session, cancel.clone()).await;
        if res.is_err()
            && let Ok(mut active) = self.active_cancels.lock()
        {
            active.remove(session_id);
        }
        res
    }

    async fn prepare_turn_inner(
        &self,
        session: &SessionSummary,
        cancel: CancellationToken,
    ) -> Result<PreparedTurn, AgentError> {
        let msg_seq = self.store.latest_message_seq(&session.id).await?;
        let snap_id = capture_workspace_snapshot(&session.workspace_root, &self.blobs).ok();
        let checkpoint = self
            .store
            .create_checkpoint(&session.id, None, snap_id.as_deref(), msg_seq, "turn")
            .await?;

        let cp_event = serde_json::to_value(CheckpointCreatedData {
            checkpoint_id: checkpoint.id.clone(),
            turn_id: None,
            msg_seq: checkpoint.msg_seq,
            kind: checkpoint.kind.clone(),
        })?;
        self.event_bus
            .publish(
                Some(session.id.clone()),
                EventTopic::CheckpointCreated,
                cp_event,
            )
            .await?;

        let turn = self
            .store
            .create_turn(&session.id, Some(&checkpoint.id))
            .await?;

        let started_event = serde_json::to_value(TurnStartedData {
            turn_id: turn.id.clone(),
            idx: turn.idx,
        })?;
        self.event_bus
            .publish(
                Some(session.id.clone()),
                EventTopic::TurnStarted,
                started_event,
            )
            .await?;

        Ok(PreparedTurn {
            turn,
            checkpoint,
            cancel,
        })
    }

    /// Execute a prepared turn to completion (or failure/cancellation) and release the session turn slot.
    pub async fn execute_prepared_turn(
        &self,
        prepared: PreparedTurn,
        input: Vec<ContentPart>,
    ) -> Result<TurnRecord, AgentError> {
        self.execute_prepared_turn_with_max_steps(prepared, input, None)
            .await
    }

    /// Execute a prepared turn with an optional per-turn maximum step override.
    pub async fn execute_prepared_turn_with_max_steps(
        &self,
        prepared: PreparedTurn,
        input: Vec<ContentPart>,
        max_steps_override: Option<usize>,
    ) -> Result<TurnRecord, AgentError> {
        struct ActiveTurnGuard {
            active_cancels: Arc<StdMutex<HashMap<SessionId, CancellationToken>>>,
            session_id: SessionId,
        }

        impl Drop for ActiveTurnGuard {
            fn drop(&mut self) {
                if let Ok(mut active) = self.active_cancels.lock() {
                    active.remove(&self.session_id);
                }
            }
        }

        let session_id = prepared.turn.session_id.clone();
        let _active_guard = ActiveTurnGuard {
            active_cancels: Arc::clone(&self.active_cancels),
            session_id: session_id.clone(),
        };
        let outcome = self
            .execute_turn_inner(&prepared, input, max_steps_override)
            .await;
        if let Ok(session) = self.store.get_session(&session_id).await {
            let (ok_flag, summary_text) = match &outcome {
                Ok(turn) => (true, format!("turn {} {}", turn.idx, turn.status)),
                Err(err) => (false, err.to_string()),
            };
            let _ = self
                .hooks
                .run_event(
                    &session.workspace_root,
                    HookPayload {
                        event: HookEvent::Stop,
                        session_id: Some(session_id.to_string()),
                        workspace: session.workspace_root.to_string_lossy().into_owned(),
                        tool: None,
                        args: None,
                        paths: Vec::new(),
                        diagnostics: Vec::new(),
                        ok: Some(ok_flag),
                        summary: Some(summary_text),
                    },
                )
                .await;
        }

        match outcome {
            Ok(turn) => Ok(turn),
            Err(err) => {
                let cancelled =
                    matches!(err, AgentError::Cancelled | AgentError::ApprovalCancelled);
                let status = if cancelled { "cancelled" } else { "failed" };
                let _ = self
                    .store
                    .complete_turn(&prepared.turn.id, status, None)
                    .await;
                if let Ok(payload) = serde_json::to_value(TurnFailedData {
                    turn_id: prepared.turn.id.clone(),
                    error: err.to_string(),
                    cancelled,
                }) {
                    let _ = self
                        .event_bus
                        .publish(Some(session_id), EventTopic::TurnFailed, payload)
                        .await;
                }
                Err(err)
            }
        }
    }

    /// Convenience helper for callers/tests: prepares and runs a turn sequentially.
    pub async fn run_turn(
        &self,
        session_id: &SessionId,
        input: Vec<ContentPart>,
    ) -> Result<TurnRecord, AgentError> {
        let prepared = self.prepare_turn(session_id).await?;
        self.execute_prepared_turn(prepared, input).await
    }

    /// Cancel an active turn on `session_id` if running.
    #[must_use]
    pub fn cancel_turn(&self, session_id: &SessionId) -> bool {
        if let Ok(active) = self.active_cancels.lock()
            && let Some(token) = active.get(session_id)
        {
            token.cancel();
            return true;
        }
        false
    }

    /// Execute an isolated in-memory subagent task against `req.workspace` without modifying
    /// the parent session's chat history or blocking concurrent subagents on `SessionBusy`.
    pub async fn run_subagent_task(
        &self,
        req: SubagentTaskRequest,
        cancel: CancellationToken,
    ) -> Result<SubagentTaskResult, AgentError> {
        if let Ok(mut policy) = self.policy.write() {
            let _ = policy.load_project_rules(&req.workspace);
        }

        let effective_session_id = req.parent_session_id.clone().unwrap_or_default();
        let read_tracker = StdMutex::new(ReadTracker::new());
        let loaded_skills = StdMutex::new(HashSet::new());
        let tool_specs = self.tools.specs();
        let mut messages = vec![
            Message::text(Role::System, &req.system_prompt),
            Message::text(Role::User, &req.user_prompt),
        ];

        let max_steps = req.max_steps.max(1);
        let max_self_heal_retries = self.context_cfg.max_self_heal_retries;
        let mut repair_attempts = 0_usize;
        let mut consecutive_error_edits = 0_usize;
        let mut edited_files = Vec::new();
        let mut last_lsp_errors = 0_usize;
        let mut last_lsp_summary: Option<String> = None;
        let mut total_tool_calls = 0_usize;

        for _step in 0..max_steps {
            if cancel.is_cancelled() {
                return Err(AgentError::Cancelled);
            }

            let (provider, model) = self
                .router
                .select_with_profile(req.profile_override.as_deref(), Some(&req.role))
                .or_else(|_| self.router.select_with_model(Some(&req.role)))
                .or_else(|_| self.router.select_with_model(None))?;

            let chat_req = axvel_inference::providers::ChatRequest {
                model,
                messages: messages.clone(),
                tools: tool_specs.clone(),
                constraint: None,
                slot: None,
                cache_hints: Vec::new(),
                max_tokens: 4096,
                temperature: 0.2,
            };

            let stream_out = self
                .stream_model_step_inner(provider.as_ref(), &chat_req, None, &cancel)
                .await?;

            let mut tool_calls = stream_out.tool_calls;
            if tool_calls.is_empty() && !provider.caps().tools {
                match parse_fallback_tool_calls(&stream_out.text) {
                    Ok(parsed_calls) if !parsed_calls.is_empty() => {
                        tool_calls = parsed_calls;
                    }
                    Err(parse_err) if repair_attempts < MAX_TOOL_REPAIR_RETRIES => {
                        repair_attempts += 1;
                        messages.push(Message::text(Role::Assistant, &stream_out.text));
                        messages.push(Message::text(
                            Role::User,
                            format!(
                                "Tool call syntax error: {parse_err}. Emit valid JSON inside <tool_call>{{...}}</tool_call>."
                            ),
                        ));
                        continue;
                    }
                    _ => {}
                }
            }

            let mut assistant_parts = Vec::new();
            if !stream_out.text.is_empty() {
                assistant_parts.push(MessagePart::Text {
                    text: stream_out.text.clone(),
                });
            }
            for tc in &tool_calls {
                assistant_parts.push(MessagePart::ToolCall {
                    id: tc.id.clone(),
                    name: tc.name.clone(),
                    arguments: tc.arguments.clone(),
                });
            }
            if assistant_parts.is_empty() {
                assistant_parts.push(MessagePart::Text {
                    text: String::new(),
                });
            }
            messages.push(Message {
                role: Role::Assistant,
                parts: assistant_parts,
            });

            if tool_calls.is_empty() {
                let _ = self
                    .hooks
                    .run_event(
                        &req.workspace,
                        HookPayload {
                            event: HookEvent::Stop,
                            session_id: req.parent_session_id.as_ref().map(ToString::to_string),
                            workspace: req.workspace.to_string_lossy().into_owned(),
                            tool: None,
                            args: None,
                            paths: Vec::new(),
                            diagnostics: Vec::new(),
                            ok: Some(true),
                            summary: Some(format!("subagent '{}' completed", req.role)),
                        },
                    )
                    .await;

                return Ok(SubagentTaskResult {
                    text: stream_out.text,
                    edited_files,
                    lsp_error_count: last_lsp_errors,
                    lsp_error_summary: last_lsp_summary,
                    tool_calls: total_tool_calls,
                });
            }

            for mut call in tool_calls {
                total_tool_calls += 1;
                let Some(tool) = self.tools.get(&call.name) else {
                    messages.push(subagent_tool_result(
                        call.id,
                        call.name.clone(),
                        format!("unknown tool '{}'", call.name),
                        true,
                    ));
                    continue;
                };

                let mut effective_args = call.arguments.clone();
                let mut effects = tool.effects(&req.workspace, &effective_args);
                let initial_paths = extract_paths_from_effects(&effects, &req.workspace);

                let pre_hook = self
                    .hooks
                    .run_event(
                        &req.workspace,
                        HookPayload {
                            event: HookEvent::PreToolUse,
                            session_id: req.parent_session_id.as_ref().map(ToString::to_string),
                            workspace: req.workspace.to_string_lossy().into_owned(),
                            tool: Some(call.name.clone()),
                            args: Some(effective_args.clone()),
                            paths: initial_paths,
                            diagnostics: Vec::new(),
                            ok: None,
                            summary: None,
                        },
                    )
                    .await;

                if pre_hook.decision == HookDecision::Deny {
                    let err_text = format!(
                        "hook denied '{}': {}",
                        call.name,
                        pre_hook
                            .reason
                            .unwrap_or_else(|| "blocked by PreToolUse hook".to_owned())
                    );
                    messages.push(subagent_tool_result(call.id, call.name, err_text, true));
                    continue;
                }

                if pre_hook.decision == HookDecision::Modify
                    && let Some(modified) = pre_hook.modified_args
                {
                    effective_args = modified;
                    call.arguments = effective_args.clone();
                    effects = tool.effects(&req.workspace, &effective_args);
                }

                if req.read_only && is_mutating_effect(&effects) {
                    messages.push(subagent_tool_result(
                        call.id,
                        call.name.clone(),
                        format!(
                            "role '{}' is read-only: tool '{}' with mutating effects cannot execute",
                            req.role, call.name
                        ),
                        true,
                    ));
                    continue;
                }

                let eval = {
                    let policy = self
                        .policy
                        .read()
                        .map_err(|_| AgentError::PolicyDenied("policy lock poisoned".into()))?;
                    policy.evaluate(req.parent_session_id.as_ref(), &call.name, &effects)
                };

                match eval.decision {
                    PolicyDecision::Deny => {
                        messages.push(subagent_tool_result(
                            call.id,
                            call.name.clone(),
                            format!("policy denied '{}': {}", call.name, eval.reason),
                            true,
                        ));
                        continue;
                    }
                    PolicyDecision::Allow => {}
                    PolicyDecision::Ask => {
                        if let Some(ref sid) = req.parent_session_id {
                            let response = self
                                .approvals
                                .request_approval(
                                    sid,
                                    &call.name,
                                    &effective_args,
                                    &eval.reason,
                                    eval.risk,
                                    &self.event_bus,
                                    &cancel,
                                )
                                .await?;
                            self.persist_approval_decision(
                                sid,
                                &req.workspace,
                                &call.name,
                                &eval.matched_pattern,
                                &response,
                            )
                            .await?;
                            if response.decision == ApprovalDecision::Deny {
                                messages.push(subagent_tool_result(
                                    call.id,
                                    call.name.clone(),
                                    format!("user denied tool '{}'", call.name),
                                    true,
                                ));
                                continue;
                            }
                            if let Some(edited) = response.edited_args {
                                effective_args = edited;
                                call.arguments = effective_args.clone();
                                let edited_effects = tool.effects(&req.workspace, &effective_args);
                                let re_eval = {
                                    let policy = self.policy.read().map_err(|_| {
                                        AgentError::PolicyDenied("policy lock poisoned".into())
                                    })?;
                                    policy.evaluate(Some(sid), &call.name, &edited_effects)
                                };
                                if re_eval.decision == PolicyDecision::Deny {
                                    messages.push(subagent_tool_result(
                                        call.id,
                                        call.name.clone(),
                                        format!(
                                            "edited arguments violate policy: {}",
                                            re_eval.reason
                                        ),
                                        true,
                                    ));
                                    continue;
                                }
                            }
                        } else {
                            messages.push(subagent_tool_result(
                                call.id,
                                call.name.clone(),
                                format!(
                                    "policy requires approval for '{}' ({})",
                                    call.name, eval.reason
                                ),
                                true,
                            ));
                            continue;
                        }
                    }
                }

                let ctx = ToolCtx {
                    session_id: &effective_session_id,
                    turn_idx: 1,
                    workspace_root: &req.workspace,
                    store: &self.store,
                    blobs: &self.blobs,
                    spill_threshold_bytes: self.context_cfg.spill_threshold_bytes,
                    read_tracker: &read_tracker,
                    loaded_skills: &loaded_skills,
                    skills: &self.skills,
                    mcp: &self.mcp,
                    browser: self.browser.as_deref(),
                    cancel: &cancel,
                };

                match tool.call(&ctx, effective_args.clone()).await {
                    Ok(mut out) => {
                        for msg in pre_hook.messages {
                            out.content.push('\n');
                            out.content.push_str(&msg);
                        }

                        let is_edit_tool =
                            (call.name == "edit_file" || call.name == "write_file") && out.ok;
                        let mutated_rel_paths: Vec<String> = out
                            .mutated_paths
                            .iter()
                            .map(|p| normalize_display_path(&req.workspace, p))
                            .collect();
                        for rel in &mutated_rel_paths {
                            if !edited_files.contains(rel) {
                                edited_files.push(rel.clone());
                            }
                        }

                        if is_edit_tool && !out.mutated_paths.is_empty() {
                            let mut collected_diags = Vec::new();
                            let mut file_err_cnt = 0_usize;

                            for mutated_path in &out.mutated_paths {
                                let report = self
                                    .lsp
                                    .notify_file_changed_and_wait(
                                        &req.workspace,
                                        mutated_path,
                                        None,
                                    )
                                    .await;
                                for d in &report.diagnostics {
                                    if d.severity == DiagnosticSeverity::Error {
                                        file_err_cnt += 1;
                                    }
                                }
                                if req.parent_session_id.is_some()
                                    && (report.server_available || !report.diagnostics.is_empty())
                                {
                                    let diag_payload =
                                        serde_json::to_value(DiagnosticsUpdatedData {
                                            workspace: req.workspace.to_string_lossy().into_owned(),
                                            path: Some(report.path.clone()),
                                            call_id: None,
                                            diagnostics: report.diagnostics.clone(),
                                            total_errors: report.total_errors,
                                            total_warnings: report.total_warnings,
                                        })?;
                                    self.event_bus
                                        .publish(
                                            req.parent_session_id.clone(),
                                            EventTopic::DiagnosticsUpdated,
                                            diag_payload,
                                        )
                                        .await?;
                                }
                                collected_diags.extend(report.diagnostics);
                            }

                            let error_items: Vec<&DiagnosticItem> = collected_diags
                                .iter()
                                .filter(|d| d.severity == DiagnosticSeverity::Error)
                                .collect();
                            if !error_items.is_empty() {
                                let diag_block = format_lsp_error_block(&error_items);
                                out.content.push_str("\n\n");
                                out.content.push_str(&diag_block);
                                last_lsp_errors = file_err_cnt;
                                last_lsp_summary = Some(diag_block);
                            } else {
                                last_lsp_errors = 0;
                                last_lsp_summary = None;
                            }

                            let post_edit = self
                                .hooks
                                .run_event(
                                    &req.workspace,
                                    HookPayload {
                                        event: HookEvent::PostEdit,
                                        session_id: req
                                            .parent_session_id
                                            .as_ref()
                                            .map(ToString::to_string),
                                        workspace: req.workspace.to_string_lossy().into_owned(),
                                        tool: Some(call.name.clone()),
                                        args: Some(effective_args.clone()),
                                        paths: mutated_rel_paths.clone(),
                                        diagnostics: collected_diags,
                                        ok: Some(out.ok),
                                        summary: Some(out.summary.clone()),
                                    },
                                )
                                .await;
                            for msg in post_edit.messages {
                                out.content.push('\n');
                                out.content.push_str(&msg);
                            }

                            if last_lsp_errors > 0 {
                                consecutive_error_edits += 1;
                                if max_self_heal_retries > 0
                                    && consecutive_error_edits >= max_self_heal_retries
                                {
                                    messages.push(subagent_tool_result(
                                        call.id,
                                        call.name,
                                        out.content,
                                        !out.ok,
                                    ));
                                    let summary_block =
                                        last_lsp_summary.clone().unwrap_or_default();
                                    return Ok(SubagentTaskResult {
                                        text: format!(
                                            "Self-heal retry limit ({max_self_heal_retries}) reached with {last_lsp_errors} remaining LSP error(s).\n{summary_block}"
                                        ),
                                        edited_files,
                                        lsp_error_count: last_lsp_errors,
                                        lsp_error_summary: last_lsp_summary,
                                        tool_calls: total_tool_calls,
                                    });
                                }
                            } else {
                                consecutive_error_edits = 0;
                            }
                        }

                        let post_paths = if mutated_rel_paths.is_empty() {
                            extract_paths_from_effects(&effects, &req.workspace)
                        } else {
                            mutated_rel_paths
                        };
                        let post_tool = self
                            .hooks
                            .run_event(
                                &req.workspace,
                                HookPayload {
                                    event: HookEvent::PostToolUse,
                                    session_id: req
                                        .parent_session_id
                                        .as_ref()
                                        .map(ToString::to_string),
                                    workspace: req.workspace.to_string_lossy().into_owned(),
                                    tool: Some(call.name.clone()),
                                    args: Some(effective_args.clone()),
                                    paths: post_paths,
                                    diagnostics: Vec::new(),
                                    ok: Some(out.ok),
                                    summary: Some(out.summary.clone()),
                                },
                            )
                            .await;
                        for msg in post_tool.messages {
                            out.content.push('\n');
                            out.content.push_str(&msg);
                        }

                        messages.push(subagent_tool_result(
                            call.id,
                            call.name,
                            out.content,
                            !out.ok,
                        ));
                    }
                    Err(err) => {
                        messages.push(subagent_tool_result(
                            call.id,
                            call.name,
                            err.to_string(),
                            true,
                        ));
                    }
                }
            }
        }

        Err(AgentError::StepLimitExceeded(max_steps))
    }

    /// Rewind chat history, workspace files, or both to `checkpoint_id`,
    /// taking a `pre_rewind` safety checkpoint first so the rewind itself can be undone.
    pub async fn rewind(
        &self,
        session_id: &SessionId,
        checkpoint_id: &CheckpointId,
        scope: RewindScope,
    ) -> Result<(), AgentError> {
        let session = self.store.get_session(session_id).await?;
        let target_cp = self.store.get_checkpoint(checkpoint_id).await?;
        if target_cp.session_id != *session_id {
            return Err(AgentError::Context(format!(
                "checkpoint {} does not belong to session {}",
                checkpoint_id, session_id
            )));
        }

        let current_seq = self.store.latest_message_seq(session_id).await?;
        let safety_snap = capture_workspace_snapshot(&session.workspace_root, &self.blobs).ok();
        let safety_cp = self
            .store
            .create_checkpoint(
                session_id,
                None,
                safety_snap.as_deref(),
                current_seq,
                "pre_rewind",
            )
            .await?;
        let cp_payload = serde_json::to_value(CheckpointCreatedData {
            checkpoint_id: safety_cp.id,
            turn_id: None,
            msg_seq: safety_cp.msg_seq,
            kind: safety_cp.kind,
        })?;
        self.event_bus
            .publish(
                Some(session_id.clone()),
                EventTopic::CheckpointCreated,
                cp_payload,
            )
            .await?;

        if matches!(scope, RewindScope::Code | RewindScope::Both)
            && let Some(ref snap_id) = target_cp.git_oid
        {
            restore_workspace_snapshot(&session.workspace_root, &self.blobs, snap_id)?;
        }

        if matches!(scope, RewindScope::Chat | RewindScope::Both) {
            self.store
                .truncate_messages_after(session_id, target_cp.msg_seq)
                .await?;

            let retained_rows = self.store.list_messages(session_id, 0, 10_000).await?;
            let retained_lite: Vec<MessageRecordLite> = retained_rows
                .into_iter()
                .filter_map(|r| {
                    let msg = serde_json::from_value::<Message>(r.content_json).ok()?;
                    Some(MessageRecordLite {
                        seq: r.seq,
                        message: msg,
                    })
                })
                .collect();

            let latest_cmp = self
                .store
                .latest_compaction(session_id)
                .await?
                .filter(|c| c.upto_seq <= target_cp.msg_seq)
                .and_then(|c| serde_json::from_value(c.summary_json).ok());

            let skills = self.skill_pointers()?;
            let mcp_dir = self.mcp.list_directory().await;
            let runtime_arc = self.get_or_init_session(&session).await?;
            let mut rt = runtime_arc.lock().await;
            rt.context
                .restore_after_rewind(retained_lite, latest_cmp, &skills, &mcp_dir);
            if let Ok(mut loaded) = rt.loaded_skills.lock() {
                loaded.clear();
            }
            rt.disclosed_mcp_servers.clear();
        }

        Ok(())
    }

    /// Rewind chat history to `checkpoint_id`, taking a `pre_rewind` safety checkpoint first.
    pub async fn rewind_chat(
        &self,
        session_id: &SessionId,
        checkpoint_id: &CheckpointId,
    ) -> Result<(), AgentError> {
        self.rewind(session_id, checkpoint_id, RewindScope::Chat)
            .await
    }

    /// Create an explicit manual checkpoint capturing workspace snapshot + message sequence.
    pub async fn create_manual_checkpoint(
        &self,
        session_id: &SessionId,
    ) -> Result<CheckpointRecord, AgentError> {
        let session = self.store.get_session(session_id).await?;
        let msg_seq = self.store.latest_message_seq(session_id).await?;
        let snap_id = capture_workspace_snapshot(&session.workspace_root, &self.blobs).ok();
        let cp = self
            .store
            .create_checkpoint(session_id, None, snap_id.as_deref(), msg_seq, "manual")
            .await?;
        let cp_payload = serde_json::to_value(CheckpointCreatedData {
            checkpoint_id: cp.id.clone(),
            turn_id: None,
            msg_seq: cp.msg_seq,
            kind: cp.kind.clone(),
        })?;
        self.event_bus
            .publish(
                Some(session_id.clone()),
                EventTopic::CheckpointCreated,
                cp_payload,
            )
            .await?;
        Ok(cp)
    }

    /// Compute workspace diffs for `session_id` relative to `checkpoint_id` (or earliest session
    /// snapshot) against `against` (or live workspace on disk).
    pub async fn diff_session(
        &self,
        session_id: &SessionId,
        checkpoint_id: Option<&CheckpointId>,
        against: Option<&CheckpointId>,
    ) -> Result<SessionDiffResult, AgentError> {
        let session = self.store.get_session(session_id).await?;
        let checkpoints = self.store.list_checkpoints(session_id).await?;

        let base_cp = match checkpoint_id {
            Some(id) => checkpoints.iter().find(|c| &c.id == id),
            None => checkpoints.iter().find(|c| c.git_oid.is_some()),
        };
        let Some(base_snap) = base_cp.and_then(|c| c.git_oid.as_deref()) else {
            return Ok(SessionDiffResult::default());
        };

        let target_snap = against
            .and_then(|id| checkpoints.iter().find(|c| &c.id == id))
            .and_then(|c| c.git_oid.as_deref());

        diff_workspace_against_snapshot(
            &session.workspace_root,
            &self.blobs,
            base_snap,
            target_snap,
        )
    }

    /// Evict cached runtime context for `session_id` (e.g. after attaching a Git worktree).
    pub async fn invalidate_session_runtime(&self, session_id: &SessionId) {
        let mut guard = self.sessions.lock().await;
        guard.remove(session_id);
    }

    /// Return the current Tier 1+2 stable prefix hash for `session_id` if initialized.
    pub async fn session_prefix_hash(&self, session_id: &SessionId) -> Option<[u8; 32]> {
        let guard = self.sessions.lock().await;
        let rt_arc = guard.get(session_id)?.clone();
        drop(guard);
        let rt = rt_arc.lock().await;
        Some(rt.context.stable_prefix_hash())
    }

    async fn execute_turn_inner(
        &self,
        prepared: &PreparedTurn,
        input: Vec<ContentPart>,
        max_steps_override: Option<usize>,
    ) -> Result<TurnRecord, AgentError> {
        let session = self.store.get_session(&prepared.turn.session_id).await?;
        if let Ok(mut policy) = self.policy.write() {
            let _ = policy.load_project_rules(&session.workspace_root);
        }

        let runtime_arc = self.get_or_init_session(&session).await?;
        let mut rt = runtime_arc.lock().await;
        if rt.context.mode() != session.mode {
            let skills = self.skill_pointers()?;
            let mcp_dir = self.mcp.list_directory().await;
            rt.context.set_mode(session.mode, &skills, &mcp_dir);
        }
        rt.summary = session.clone();

        let user_text = extract_user_text(&input);
        let user_msg = content_parts_to_message(&input);
        let user_json = serde_json::to_value(&user_msg)?;
        let user_rec = self
            .store
            .append_message(
                &session.id,
                Some(&prepared.turn.id),
                "user",
                user_json,
                0,
                "tail",
            )
            .await?;

        rt.context.begin_turn(prepared.turn.idx);
        rt.context.push_turn_message(user_rec.seq, user_msg);
        self.preload_turn_skills_and_mcp(&mut rt, &user_text).await;

        // Enforce tail file-slice budget and compact if usage crosses `compact_at_pct`.
        let _ = rt.context.enforce_tail_budget();
        if rt.context.usage().needs_compaction && rt.context.tail_turn_count() > 1 {
            let pre_compact = self
                .hooks
                .run_event(
                    &session.workspace_root,
                    HookPayload {
                        event: HookEvent::PreCompact,
                        session_id: Some(session.id.to_string()),
                        workspace: session.workspace_root.to_string_lossy().into_owned(),
                        tool: None,
                        args: None,
                        paths: Vec::new(),
                        diagnostics: Vec::new(),
                        ok: None,
                        summary: Some(format!(
                            "compacting tail turns (tail_tokens={})",
                            rt.context.usage().tail_tokens
                        )),
                    },
                )
                .await;
            if pre_compact.decision != HookDecision::Deny {
                let (cmp_provider, cmp_model) = self
                    .router
                    .select_with_model(Some("router"))
                    .or_else(|_| self.router.select_with_model(None))?;
                let skills = self.skill_pointers()?;
                let mcp_dir = self.mcp.list_directory().await;
                let cmp_rec = rt
                    .context
                    .compact(
                        cmp_provider.as_ref(),
                        &cmp_model,
                        &self.store,
                        &session.id,
                        &skills,
                        &mcp_dir,
                        &prepared.cancel,
                    )
                    .await?;
                if let Ok(mut loaded) = rt.loaded_skills.lock() {
                    loaded.clear();
                }
                rt.disclosed_mcp_servers.clear();
                let cmp_payload = serde_json::to_value(CompactionCompletedData {
                    upto_seq: cmp_rec.upto_seq,
                    tokens_before: cmp_rec.tokens_before,
                    tokens_after: cmp_rec.tokens_after,
                })?;
                self.event_bus
                    .publish(
                        Some(session.id.clone()),
                        EventTopic::CompactionCompleted,
                        cmp_payload,
                    )
                    .await?;
            }
        }

        let use_orchestrator_roles = matches!(
            session.profile.as_deref().map(str::trim),
            None | Some("") | Some("orchestrator")
        );
        let distinct_planner_executor =
            use_orchestrator_roles && self.router.has_distinct_roles("planner", "executor");
        let complex_prompt = is_complex_task_prompt(&input);

        let mut auto_phase = match session.mode {
            SessionMode::Plan => AutoPhase::Plan,
            SessionMode::Auto if distinct_planner_executor || complex_prompt => AutoPhase::Plan,
            SessionMode::Auto | SessionMode::Direct | SessionMode::Orchestrate => {
                AutoPhase::Execute
            }
        };
        let mut plan_handoff_done = false;

        if session.mode == SessionMode::Auto {
            let initial_role = match auto_phase {
                AutoPhase::Plan => "planner",
                AutoPhase::Execute => "executor",
            };
            let initial_phase = match auto_phase {
                AutoPhase::Plan => "plan",
                AutoPhase::Execute => "execute",
            };
            let _ = self
                .publish_task_update(
                    &session.id,
                    prepared.turn.id.as_str(),
                    initial_role,
                    initial_phase,
                    "running",
                    if auto_phase == AutoPhase::Plan {
                        "Analyzing & planning task"
                    } else {
                        "Executing task"
                    },
                )
                .await;
        }

        let max_steps = max_steps_override.unwrap_or(self.default_max_steps).max(1);
        let max_self_heal_retries = self.context_cfg.max_self_heal_retries;
        let mut acc_prompt = 0_u64;
        let mut acc_completion = 0_u64;
        let mut acc_cached = 0_u64;
        let mut last_model: Option<String>;
        let mut last_provider_id: Option<String>;
        let mut repair_attempts = 0_usize;
        let mut consecutive_error_edits = 0_usize;

        for _step in 0..max_steps {
            if prepared.cancel.is_cancelled() {
                return Err(AgentError::Cancelled);
            }

            let role_hint = match session.mode {
                SessionMode::Plan => Some("planner"),
                SessionMode::Auto => match auto_phase {
                    AutoPhase::Plan => Some("planner"),
                    AutoPhase::Execute => Some("executor"),
                },
                SessionMode::Direct => Some("executor"),
                SessionMode::Orchestrate => Some("orchestrator"),
            };
            let (provider, model) = self
                .router
                .select_with_profile(session.profile.as_deref(), role_hint)
                .or_else(|_| self.router.select_with_model(role_hint))
                .or_else(|_| self.router.select_with_model(None))?;

            last_model = Some(model.clone());
            last_provider_id = Some(provider.id().to_owned());

            let req = rt.context.build_request(&model, None, 4096, 0.2);
            let stream_out = self
                .stream_model_step(provider.as_ref(), &req, &session.id, &prepared.cancel)
                .await?;

            if let Some(ref usage) = stream_out.usage {
                rt.context.observe_prompt_usage(&req, usage.prompt_tokens);
                acc_prompt = acc_prompt.saturating_add(u64::from(usage.prompt_tokens));
                acc_completion = acc_completion.saturating_add(u64::from(usage.completion_tokens));
                acc_cached = acc_cached.saturating_add(u64::from(usage.cached_prompt_tokens));
            }

            let budget = rt.context.usage();
            let cache_hit_ratio = stream_out
                .usage
                .as_ref()
                .map(|u| {
                    if u.prompt_tokens == 0 {
                        0.0
                    } else {
                        (u.cached_prompt_tokens as f32 / u.prompt_tokens as f32).clamp(0.0, 1.0)
                    }
                })
                .unwrap_or(0.0);

            let ctx_payload = serde_json::to_value(ContextUsageData {
                prefix: budget.prefix_tokens,
                compaction: budget.compaction_tokens,
                tail: budget.tail_tokens,
                limit: budget.limit,
                cache_hit_ratio,
            })?;
            self.event_bus
                .publish(
                    Some(session.id.clone()),
                    EventTopic::ContextUsage,
                    ctx_payload,
                )
                .await?;

            let mut tool_calls = stream_out.tool_calls;
            if tool_calls.is_empty() && !provider.caps().tools {
                match parse_fallback_tool_calls(&stream_out.text) {
                    Ok(parsed_calls) if !parsed_calls.is_empty() => {
                        tool_calls = parsed_calls;
                    }
                    Err(parse_err) if repair_attempts < MAX_TOOL_REPAIR_RETRIES => {
                        repair_attempts += 1;
                        let assistant_msg = Message::text(Role::Assistant, &stream_out.text);
                        let a_rec = self
                            .store
                            .append_message(
                                &session.id,
                                Some(&prepared.turn.id),
                                "assistant",
                                serde_json::to_value(&assistant_msg)?,
                                stream_out
                                    .usage
                                    .as_ref()
                                    .map(|u| u.completion_tokens)
                                    .unwrap_or(0),
                                "tail",
                            )
                            .await?;
                        rt.context.push_turn_message(a_rec.seq, assistant_msg);

                        let repair_msg = Message::text(
                            Role::User,
                            format!(
                                "Tool call syntax error: {parse_err}. Emit valid JSON inside <tool_call>{{...}}</tool_call>."
                            ),
                        );
                        let r_rec = self
                            .store
                            .append_message(
                                &session.id,
                                Some(&prepared.turn.id),
                                "user",
                                serde_json::to_value(&repair_msg)?,
                                0,
                                "tail",
                            )
                            .await?;
                        rt.context.push_turn_message(r_rec.seq, repair_msg);
                        continue;
                    }
                    _ => {}
                }
            }

            let mut assistant_parts = Vec::new();
            if !stream_out.text.is_empty() {
                assistant_parts.push(MessagePart::Text {
                    text: stream_out.text.clone(),
                });
            }
            for tc in &tool_calls {
                assistant_parts.push(MessagePart::ToolCall {
                    id: tc.id.clone(),
                    name: tc.name.clone(),
                    arguments: tc.arguments.clone(),
                });
            }
            if assistant_parts.is_empty() {
                assistant_parts.push(MessagePart::Text {
                    text: String::new(),
                });
            }
            let assistant_msg = Message {
                role: Role::Assistant,
                parts: assistant_parts,
            };
            let assistant_rec = self
                .store
                .append_message(
                    &session.id,
                    Some(&prepared.turn.id),
                    "assistant",
                    serde_json::to_value(&assistant_msg)?,
                    stream_out
                        .usage
                        .as_ref()
                        .map(|u| u.completion_tokens)
                        .unwrap_or(0),
                    "tail",
                )
                .await?;
            rt.context
                .push_turn_message(assistant_rec.seq, assistant_msg);

            if tool_calls.is_empty() {
                if session.mode == SessionMode::Auto
                    && auto_phase == AutoPhase::Plan
                    && !plan_handoff_done
                    && looks_like_structured_plan(&stream_out.text)
                {
                    plan_handoff_done = true;
                    if let Ok(art_payload) = serde_json::to_value(ArtifactUpdatedData {
                        artifact_id: format!("plan_{}", prepared.turn.id),
                        kind: "plan".to_owned(),
                        title: "Execution Plan".to_owned(),
                        body: stream_out.text.clone(),
                        run_id: None,
                        node_id: None,
                        version: None,
                        status: None,
                        body_hash: None,
                    }) {
                        let _ = self
                            .event_bus
                            .publish(
                                Some(session.id.clone()),
                                EventTopic::ArtifactUpdated,
                                art_payload,
                            )
                            .await;
                    }

                    if distinct_planner_executor {
                        auto_phase = AutoPhase::Execute;
                        let _ = self
                            .publish_task_update(
                                &session.id,
                                prepared.turn.id.as_str(),
                                "executor",
                                "execute",
                                "running",
                                "Executing approved plan",
                            )
                            .await;

                        let handoff_msg = Message::text(
                            Role::User,
                            "Proceed to execute the plan above step by step and verify your changes.",
                        );
                        let h_rec = self
                            .store
                            .append_message(
                                &session.id,
                                Some(&prepared.turn.id),
                                "user",
                                serde_json::to_value(&handoff_msg)?,
                                0,
                                "tail",
                            )
                            .await?;
                        rt.context.push_turn_message(h_rec.seq, handoff_msg);
                        continue;
                    }
                }

                if session.mode == SessionMode::Auto {
                    let final_role = match auto_phase {
                        AutoPhase::Plan => "planner",
                        AutoPhase::Execute => "executor",
                    };
                    let final_phase = match auto_phase {
                        AutoPhase::Plan => "plan",
                        AutoPhase::Execute => "execute",
                    };
                    let _ = self
                        .publish_task_update(
                            &session.id,
                            prepared.turn.id.as_str(),
                            final_role,
                            final_phase,
                            "completed",
                            "Turn completed",
                        )
                        .await;
                }

                let usage_dto = TurnUsageDto {
                    prompt_tokens: acc_prompt,
                    input_tokens: acc_prompt,
                    completion_tokens: acc_completion,
                    output_tokens: acc_completion,
                    cached_tokens: acc_cached,
                    total_tokens: acc_prompt.saturating_add(acc_completion),
                    model: last_model.clone(),
                    provider_id: last_provider_id.clone(),
                };
                let usage_val = Some(serde_json::to_value(&usage_dto)?);
                let completed = self
                    .store
                    .complete_turn(&prepared.turn.id, "completed", usage_val.clone())
                    .await?;
                let done_payload = serde_json::to_value(TurnCompletedData {
                    turn_id: completed.id.clone(),
                    status: completed.status.clone(),
                    usage: usage_val,
                })?;
                self.event_bus
                    .publish(
                        Some(session.id.clone()),
                        EventTopic::TurnCompleted,
                        done_payload,
                    )
                    .await?;
                return Ok(completed);
            }

            if session.mode == SessionMode::Auto && auto_phase == AutoPhase::Plan {
                let calls_mutating = tool_calls.iter().any(|tc| {
                    self.tools.get(&tc.name).is_some_and(|t| {
                        is_mutating_effect(&t.effects(&session.workspace_root, &tc.arguments))
                    })
                });
                if calls_mutating {
                    auto_phase = AutoPhase::Execute;
                    let _ = self
                        .publish_task_update(
                            &session.id,
                            prepared.turn.id.as_str(),
                            "executor",
                            "execute",
                            "running",
                            "Executing workspace changes",
                        )
                        .await;
                }
            }

            for call in tool_calls {
                let outcome = self.execute_tool_call(&mut rt, prepared, call).await?;
                if outcome.edited {
                    if outcome.lsp_error_count > 0 {
                        consecutive_error_edits += 1;
                        if max_self_heal_retries > 0
                            && consecutive_error_edits >= max_self_heal_retries
                        {
                            let summary_block = outcome.lsp_error_summary.unwrap_or_default();
                            let cap_text = format!(
                                "Self-heal retry limit ({max_self_heal_retries}) reached with {} remaining LSP error(s).\n{summary_block}",
                                outcome.lsp_error_count
                            );
                            let assistant_msg = Message::text(Role::Assistant, &cap_text);
                            let cap_rec = self
                                .store
                                .append_message(
                                    &session.id,
                                    Some(&prepared.turn.id),
                                    "assistant",
                                    serde_json::to_value(&assistant_msg)?,
                                    0,
                                    "tail",
                                )
                                .await?;
                            rt.context.push_turn_message(cap_rec.seq, assistant_msg);

                            let delta_payload =
                                serde_json::to_value(MessageDeltaData { text: cap_text })?;
                            self.event_bus
                                .publish(
                                    Some(session.id.clone()),
                                    EventTopic::MessageDelta,
                                    delta_payload,
                                )
                                .await?;

                            if session.mode == SessionMode::Auto {
                                let final_role = match auto_phase {
                                    AutoPhase::Plan => "planner",
                                    AutoPhase::Execute => "executor",
                                };
                                let final_phase = match auto_phase {
                                    AutoPhase::Plan => "plan",
                                    AutoPhase::Execute => "execute",
                                };
                                let _ = self
                                    .publish_task_update(
                                        &session.id,
                                        prepared.turn.id.as_str(),
                                        final_role,
                                        final_phase,
                                        "completed",
                                        "Self-heal retry limit reached",
                                    )
                                    .await;
                            }

                            let usage_dto = TurnUsageDto {
                                prompt_tokens: acc_prompt,
                                input_tokens: acc_prompt,
                                completion_tokens: acc_completion,
                                output_tokens: acc_completion,
                                cached_tokens: acc_cached,
                                total_tokens: acc_prompt.saturating_add(acc_completion),
                                model: last_model.clone(),
                                provider_id: last_provider_id.clone(),
                            };
                            let usage_val = Some(serde_json::to_value(&usage_dto)?);
                            let completed = self
                                .store
                                .complete_turn(&prepared.turn.id, "completed", usage_val.clone())
                                .await?;
                            let done_payload = serde_json::to_value(TurnCompletedData {
                                turn_id: completed.id.clone(),
                                status: completed.status.clone(),
                                usage: usage_val,
                            })?;
                            self.event_bus
                                .publish(
                                    Some(session.id.clone()),
                                    EventTopic::TurnCompleted,
                                    done_payload,
                                )
                                .await?;
                            return Ok(completed);
                        }
                    } else {
                        consecutive_error_edits = 0;
                    }
                }
            }
        }

        Err(AgentError::StepLimitExceeded(max_steps))
    }

    async fn execute_tool_call(
        &self,
        rt: &mut SessionRuntime,
        prepared: &PreparedTurn,
        mut call: PendingToolCall,
    ) -> Result<ToolExecOutcome, AgentError> {
        let session_id = rt.summary.id.clone();
        let workspace_root = rt.summary.workspace_root.clone();
        let tool_call_id = ToolCallId::new();
        let started = Instant::now();

        let Some(tool) = self.tools.get(&call.name) else {
            let err_text = format!("unknown tool '{}'", call.name);
            self.record_tool_failure(
                rt,
                prepared,
                tool_call_id,
                call,
                "deny",
                err_text,
                started.elapsed().as_millis() as u64,
                Vec::new(),
            )
            .await?;
            return Ok(ToolExecOutcome {
                edited: false,
                lsp_error_count: 0,
                lsp_error_summary: None,
            });
        };

        let mut effective_args = call.arguments.clone();
        let mut effects = tool.effects(&workspace_root, &effective_args);
        let initial_paths = extract_paths_from_effects(&effects, &workspace_root);

        let pre_hook = self
            .hooks
            .run_event(
                &workspace_root,
                HookPayload {
                    event: HookEvent::PreToolUse,
                    session_id: Some(session_id.to_string()),
                    workspace: workspace_root.to_string_lossy().into_owned(),
                    tool: Some(call.name.clone()),
                    args: Some(effective_args.clone()),
                    paths: initial_paths,
                    diagnostics: Vec::new(),
                    ok: None,
                    summary: None,
                },
            )
            .await;

        let mut hooks_ran = pre_hook.executed_hooks;
        let pre_messages = pre_hook.messages;

        if pre_hook.decision == HookDecision::Deny {
            let err_text = format!(
                "hook denied '{}': {}",
                call.name,
                pre_hook
                    .reason
                    .unwrap_or_else(|| "blocked by PreToolUse hook".to_owned())
            );
            self.record_tool_failure(
                rt,
                prepared,
                tool_call_id,
                call,
                "hook_deny",
                err_text,
                started.elapsed().as_millis() as u64,
                hooks_ran,
            )
            .await?;
            return Ok(ToolExecOutcome {
                edited: false,
                lsp_error_count: 0,
                lsp_error_summary: None,
            });
        }

        if pre_hook.decision == HookDecision::Modify
            && let Some(modified) = pre_hook.modified_args
        {
            effective_args = modified;
            call.arguments = effective_args.clone();
            effects = tool.effects(&workspace_root, &effective_args);
        }

        // Plan mode read-only guard: forbid Write / Exec mutations (never bypassable by hooks).
        if rt.summary.mode == SessionMode::Plan && is_mutating_effect(&effects) {
            let err_text = format!(
                "plan mode is read-only: tool '{}' with mutating effects cannot execute",
                call.name
            );
            self.record_tool_failure(
                rt,
                prepared,
                tool_call_id,
                call,
                "deny",
                err_text,
                started.elapsed().as_millis() as u64,
                hooks_ran,
            )
            .await?;
            return Ok(ToolExecOutcome {
                edited: false,
                lsp_error_count: 0,
                lsp_error_summary: None,
            });
        }

        // Built-in PolicyEngine hard deny rules remain absolute even if a hook allowed or modified args.
        let eval = {
            let policy = self
                .policy
                .read()
                .map_err(|_| AgentError::PolicyDenied("policy lock poisoned".into()))?;
            policy.evaluate(Some(&session_id), &call.name, &effects)
        };

        let decision_label = match eval.decision {
            PolicyDecision::Deny => {
                let err_text = format!("policy denied '{}': {}", call.name, eval.reason);
                self.record_tool_failure(
                    rt,
                    prepared,
                    tool_call_id,
                    call,
                    "deny",
                    err_text,
                    started.elapsed().as_millis() as u64,
                    hooks_ran,
                )
                .await?;
                return Ok(ToolExecOutcome {
                    edited: false,
                    lsp_error_count: 0,
                    lsp_error_summary: None,
                });
            }
            PolicyDecision::Allow => "allow",
            PolicyDecision::Ask => {
                let response = self
                    .approvals
                    .request_approval(
                        &session_id,
                        &call.name,
                        &effective_args,
                        &eval.reason,
                        eval.risk,
                        &self.event_bus,
                        &prepared.cancel,
                    )
                    .await?;

                self.persist_approval_decision(
                    &session_id,
                    &workspace_root,
                    &call.name,
                    &eval.matched_pattern,
                    &response,
                )
                .await?;

                if response.decision == ApprovalDecision::Deny {
                    let err_text = format!("user denied tool '{}'", call.name);
                    self.record_tool_failure(
                        rt,
                        prepared,
                        tool_call_id,
                        call,
                        "ask_deny",
                        err_text,
                        started.elapsed().as_millis() as u64,
                        hooks_ran,
                    )
                    .await?;
                    return Ok(ToolExecOutcome {
                        edited: false,
                        lsp_error_count: 0,
                        lsp_error_summary: None,
                    });
                }

                if let Some(edited) = response.edited_args {
                    effective_args = edited;
                    call.arguments = effective_args.clone();
                    let edited_effects = tool.effects(&workspace_root, &effective_args);
                    let re_eval = {
                        let policy = self
                            .policy
                            .read()
                            .map_err(|_| AgentError::PolicyDenied("policy lock poisoned".into()))?;
                        policy.evaluate(Some(&session_id), &call.name, &edited_effects)
                    };
                    if re_eval.decision == PolicyDecision::Deny {
                        let err_text =
                            format!("edited arguments violate policy: {}", re_eval.reason);
                        self.record_tool_failure(
                            rt,
                            prepared,
                            tool_call_id,
                            call,
                            "deny",
                            err_text,
                            started.elapsed().as_millis() as u64,
                            hooks_ran,
                        )
                        .await?;
                        return Ok(ToolExecOutcome {
                            edited: false,
                            lsp_error_count: 0,
                            lsp_error_summary: None,
                        });
                    }
                }
                "ask_allow"
            }
        };

        let start_payload = serde_json::to_value(ToolStartedData {
            call_id: tool_call_id.clone(),
            name: call.name.clone(),
            args: effective_args.clone(),
        })?;
        self.event_bus
            .publish(
                Some(session_id.clone()),
                EventTopic::ToolStarted,
                start_payload,
            )
            .await?;

        let ctx = ToolCtx {
            session_id: &session_id,
            turn_idx: prepared.turn.idx,
            workspace_root: &workspace_root,
            store: &self.store,
            blobs: &self.blobs,
            spill_threshold_bytes: self.context_cfg.spill_threshold_bytes,
            read_tracker: &rt.read_tracker,
            loaded_skills: &rt.loaded_skills,
            skills: &self.skills,
            mcp: &self.mcp,
            browser: self.browser.as_deref(),
            cancel: &prepared.cancel,
        };

        let exec_res = tool.call(&ctx, effective_args.clone()).await;
        let duration_ms = started.elapsed().as_millis() as u64;

        match exec_res {
            Ok(mut out) => {
                for p in &out.mutated_paths {
                    rt.context.record_repo_delta(p);
                }
                for p in out.accessed_paths.iter().chain(out.mutated_paths.iter()) {
                    let nested =
                        discover_nested_agents_md(&workspace_root, p, &mut rt.disclosed_agents);
                    for (rel, body) in nested {
                        rt.context.push_tail_disclosure(format!(
                            "[Nested {}]\n{}",
                            rel.display(),
                            body.trim()
                        ));
                    }
                }
                for (skill_name, body) in &out.disclosed_skills {
                    rt.context
                        .push_tail_disclosure(format!("[Disclosed skill `{skill_name}`]\n{body}"));
                }
                for (tool_name, schema) in &out.described_tools {
                    rt.context.push_tail_disclosure(format!(
                        "[Described MCP tool `{tool_name}`]\n{schema}"
                    ));
                }
                if call.name == "read_file"
                    && out.ok
                    && let Some(p) = out.accessed_paths.first()
                {
                    let rel = p.strip_prefix(&workspace_root).unwrap_or(p).to_path_buf();
                    rt.context
                        .upsert_file_slice(rel, out.content.clone(), prepared.turn.idx);
                }

                for msg in pre_messages {
                    out.content.push('\n');
                    out.content.push_str(&msg);
                }

                let is_edit_tool =
                    (call.name == "edit_file" || call.name == "write_file") && out.ok;
                let mut lsp_errors: Option<usize> = None;
                let mut lsp_warnings: Option<usize> = None;
                let mut lsp_error_summary: Option<String> = None;

                let mutated_rel_paths: Vec<String> = out
                    .mutated_paths
                    .iter()
                    .map(|p| normalize_display_path(&workspace_root, p))
                    .collect();

                if is_edit_tool && !out.mutated_paths.is_empty() {
                    let mut collected_diags = Vec::new();
                    let mut any_server = false;
                    let mut file_err_cnt = 0_usize;
                    let mut file_warn_cnt = 0_usize;

                    for mutated_path in &out.mutated_paths {
                        let report = self
                            .lsp
                            .notify_file_changed_and_wait(&workspace_root, mutated_path, None)
                            .await;
                        if report.server_available {
                            any_server = true;
                        }
                        for d in &report.diagnostics {
                            match d.severity {
                                DiagnosticSeverity::Error => file_err_cnt += 1,
                                DiagnosticSeverity::Warning => file_warn_cnt += 1,
                                DiagnosticSeverity::Info | DiagnosticSeverity::Hint => {}
                            }
                        }
                        if report.server_available || !report.diagnostics.is_empty() {
                            let diag_payload = serde_json::to_value(DiagnosticsUpdatedData {
                                workspace: workspace_root.to_string_lossy().into_owned(),
                                path: Some(report.path.clone()),
                                call_id: Some(tool_call_id.clone()),
                                diagnostics: report.diagnostics.clone(),
                                total_errors: report.total_errors,
                                total_warnings: report.total_warnings,
                            })?;
                            self.event_bus
                                .publish(
                                    Some(session_id.clone()),
                                    EventTopic::DiagnosticsUpdated,
                                    diag_payload,
                                )
                                .await?;
                        }
                        collected_diags.extend(report.diagnostics);
                    }

                    if any_server || !collected_diags.is_empty() {
                        lsp_errors = Some(file_err_cnt);
                        lsp_warnings = Some(file_warn_cnt);
                    }

                    let error_items: Vec<&DiagnosticItem> = collected_diags
                        .iter()
                        .filter(|d| d.severity == DiagnosticSeverity::Error)
                        .collect();
                    if !error_items.is_empty() {
                        let diag_block = format_lsp_error_block(&error_items);
                        out.content.push_str("\n\n");
                        out.content.push_str(&diag_block);
                        lsp_error_summary = Some(diag_block);
                    }

                    let post_edit = self
                        .hooks
                        .run_event(
                            &workspace_root,
                            HookPayload {
                                event: HookEvent::PostEdit,
                                session_id: Some(session_id.to_string()),
                                workspace: workspace_root.to_string_lossy().into_owned(),
                                tool: Some(call.name.clone()),
                                args: Some(effective_args.clone()),
                                paths: mutated_rel_paths.clone(),
                                diagnostics: collected_diags,
                                ok: Some(out.ok),
                                summary: Some(out.summary.clone()),
                            },
                        )
                        .await;
                    hooks_ran.extend(post_edit.executed_hooks);
                    for msg in post_edit.messages {
                        out.content.push('\n');
                        out.content.push_str(&msg);
                    }
                }

                let post_paths = if mutated_rel_paths.is_empty() {
                    extract_paths_from_effects(&effects, &workspace_root)
                } else {
                    mutated_rel_paths
                };
                let post_tool = self
                    .hooks
                    .run_event(
                        &workspace_root,
                        HookPayload {
                            event: HookEvent::PostToolUse,
                            session_id: Some(session_id.to_string()),
                            workspace: workspace_root.to_string_lossy().into_owned(),
                            tool: Some(call.name.clone()),
                            args: Some(effective_args.clone()),
                            paths: post_paths,
                            diagnostics: Vec::new(),
                            ok: Some(out.ok),
                            summary: Some(out.summary.clone()),
                        },
                    )
                    .await;
                hooks_ran.extend(post_tool.executed_hooks);
                for msg in post_tool.messages {
                    out.content.push('\n');
                    out.content.push_str(&msg);
                }

                self.store
                    .record_tool_call(ToolCallRecord {
                        id: tool_call_id.clone(),
                        turn_id: prepared.turn.id.clone(),
                        name: call.name.clone(),
                        args_json: effective_args,
                        decision: decision_label.to_owned(),
                        ok: out.ok,
                        output_blob: out.output_blob.clone(),
                        duration_ms,
                    })
                    .await?;

                let finish_payload = serde_json::to_value(ToolFinishedData {
                    call_id: tool_call_id,
                    ok: out.ok,
                    summary: out.summary.clone(),
                    blob: out.output_blob,
                    lsp_errors,
                    lsp_warnings,
                    hooks_ran,
                })?;
                self.event_bus
                    .publish(
                        Some(session_id.clone()),
                        EventTopic::ToolFinished,
                        finish_payload,
                    )
                    .await?;

                let tool_msg = Message {
                    role: Role::Tool,
                    parts: vec![MessagePart::ToolResult {
                        tool_call_id: call.id,
                        name: Some(call.name),
                        content: out.content,
                        is_error: !out.ok,
                    }],
                };
                let msg_rec = self
                    .store
                    .append_message(
                        &session_id,
                        Some(&prepared.turn.id),
                        "tool",
                        serde_json::to_value(&tool_msg)?,
                        0,
                        "tail",
                    )
                    .await?;
                rt.context.push_turn_message(msg_rec.seq, tool_msg);
                Ok(ToolExecOutcome {
                    edited: is_edit_tool,
                    lsp_error_count: lsp_errors.unwrap_or(0),
                    lsp_error_summary,
                })
            }
            Err(err) => {
                self.record_tool_failure(
                    rt,
                    prepared,
                    tool_call_id,
                    call,
                    decision_label,
                    err.to_string(),
                    duration_ms,
                    hooks_ran,
                )
                .await?;
                Ok(ToolExecOutcome {
                    edited: false,
                    lsp_error_count: 0,
                    lsp_error_summary: None,
                })
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_tool_failure(
        &self,
        rt: &mut SessionRuntime,
        prepared: &PreparedTurn,
        tool_call_id: ToolCallId,
        call: PendingToolCall,
        decision: &str,
        err_text: String,
        duration_ms: u64,
        hooks_ran: Vec<String>,
    ) -> Result<(), AgentError> {
        let session_id = rt.summary.id.clone();
        self.store
            .record_tool_call(ToolCallRecord {
                id: tool_call_id.clone(),
                turn_id: prepared.turn.id.clone(),
                name: call.name.clone(),
                args_json: call.arguments,
                decision: decision.to_owned(),
                ok: false,
                output_blob: None,
                duration_ms,
            })
            .await?;

        let finish_payload = serde_json::to_value(ToolFinishedData {
            call_id: tool_call_id,
            ok: false,
            summary: err_text.clone(),
            blob: None,
            lsp_errors: None,
            lsp_warnings: None,
            hooks_ran,
        })?;
        self.event_bus
            .publish(
                Some(session_id.clone()),
                EventTopic::ToolFinished,
                finish_payload,
            )
            .await?;

        let tool_msg = Message {
            role: Role::Tool,
            parts: vec![MessagePart::ToolResult {
                tool_call_id: call.id,
                name: Some(call.name),
                content: err_text,
                is_error: true,
            }],
        };
        let msg_rec = self
            .store
            .append_message(
                &session_id,
                Some(&prepared.turn.id),
                "tool",
                serde_json::to_value(&tool_msg)?,
                0,
                "tail",
            )
            .await?;
        rt.context.push_turn_message(msg_rec.seq, tool_msg);
        Ok(())
    }

    async fn persist_approval_decision(
        &self,
        session_id: &SessionId,
        workspace_root: &std::path::Path,
        tool: &str,
        pattern: &str,
        resp: &ApprovalRespondParams,
    ) -> Result<(), AgentError> {
        let decision_str = match resp.decision {
            ApprovalDecision::Allow => "allow",
            ApprovalDecision::Deny => "deny",
        };
        let scope_str = match resp.scope {
            ApprovalScope::Once => "once",
            ApprovalScope::Session => "session",
            ApprovalScope::Project => "project",
        };

        self.store
            .record_approval(ApprovalRecord {
                id: resp.request_id.clone(),
                session_id: Some(session_id.clone()),
                tool: tool.to_owned(),
                pattern: pattern.to_owned(),
                decision: decision_str.to_owned(),
                scope: scope_str.to_owned(),
                created_at: Utc::now(),
            })
            .await?;

        let policy_decision = match resp.decision {
            ApprovalDecision::Allow => PolicyDecision::Allow,
            ApprovalDecision::Deny => PolicyDecision::Deny,
        };

        match resp.scope {
            ApprovalScope::Once => {}
            ApprovalScope::Session => {
                if let Ok(mut policy) = self.policy.write() {
                    policy.record_session_approval(session_id, tool, pattern, policy_decision);
                }
            }
            ApprovalScope::Project => {
                if let Ok(mut policy) = self.policy.write() {
                    policy.record_project_approval(
                        workspace_root,
                        tool,
                        pattern,
                        policy_decision,
                    )?;
                }
            }
        }
        Ok(())
    }

    async fn get_or_init_session(
        &self,
        session: &SessionSummary,
    ) -> Result<Arc<AsyncMutex<SessionRuntime>>, AgentError> {
        let mut guard = self.sessions.lock().await;
        if let Some(existing) = guard.get(&session.id) {
            return Ok(Arc::clone(existing));
        }

        let skills = self.skill_pointers()?;
        let mcp_dir = self.mcp.list_directory().await;
        let mut context = ContextEngine::initialize(
            &session.workspace_root,
            session.mode,
            self.context_cfg.clone(),
            self.tools.specs(),
            &skills,
            &mcp_dir,
        );

        let existing_msgs = self.store.list_messages(&session.id, 0, 10_000).await?;
        let existing_cmp = self
            .store
            .latest_compaction(&session.id)
            .await?
            .and_then(|c| serde_json::from_value(c.summary_json).ok());
        if !existing_msgs.is_empty() || existing_cmp.is_some() {
            let lite = existing_msgs
                .into_iter()
                .filter_map(|m| {
                    let msg = serde_json::from_value::<Message>(m.content_json).ok()?;
                    Some(MessageRecordLite {
                        seq: m.seq,
                        message: msg,
                    })
                })
                .collect();
            context.restore_after_rewind(lite, existing_cmp, &skills, &mcp_dir);
        }

        let rt = Arc::new(AsyncMutex::new(SessionRuntime {
            summary: session.clone(),
            context,
            read_tracker: StdMutex::new(ReadTracker::new()),
            loaded_skills: StdMutex::new(HashSet::new()),
            disclosed_mcp_servers: HashSet::new(),
            disclosed_agents: HashSet::new(),
        }));
        guard.insert(session.id.clone(), Arc::clone(&rt));
        drop(guard);

        let _ = self
            .hooks
            .run_event(
                &session.workspace_root,
                HookPayload {
                    event: HookEvent::SessionStart,
                    session_id: Some(session.id.to_string()),
                    workspace: session.workspace_root.to_string_lossy().into_owned(),
                    tool: None,
                    args: None,
                    paths: Vec::new(),
                    diagnostics: Vec::new(),
                    ok: Some(true),
                    summary: Some(session.title.clone()),
                },
            )
            .await;

        Ok(rt)
    }

    fn skill_pointers(&self) -> Result<Vec<crate::skills::SkillPointer>, AgentError> {
        let guard = self
            .skills
            .read()
            .map_err(|_| AgentError::Skill("skill registry lock poisoned".into()))?;
        Ok(guard.pointers())
    }

    async fn preload_turn_skills_and_mcp(&self, rt: &mut SessionRuntime, user_text: &str) {
        let slash_slugs = extract_slash_skill_slugs(user_text);
        if !slash_slugs.is_empty() {
            let mut to_disclose = Vec::new();
            if let Ok(guard) = self.skills.read() {
                for slug in slash_slugs {
                    if let Ok(doc) = guard.load_body(&slug) {
                        let newly_inserted = rt
                            .loaded_skills
                            .lock()
                            .map(|mut loaded| loaded.insert(doc.id.clone()))
                            .unwrap_or(false);
                        if newly_inserted {
                            to_disclose.push((doc.id.clone(), doc.body.clone()));
                        }
                    }
                }
            }
            for (slug, body) in to_disclose {
                rt.context
                    .push_tail_disclosure(format!("[Pre-loaded skill '/{slug}']\n{body}"));
            }
        }

        let enabled_servers = self.mcp.enabled_server_names().await;
        let mentioned = extract_mcp_mentions(user_text, &enabled_servers);
        for server in mentioned {
            if rt.disclosed_mcp_servers.contains(&server) {
                continue;
            }
            if let Ok(schemas) = self.mcp.server_tool_schemas(&server).await {
                let compact: Vec<Value> = schemas.iter().map(compact_tool_schema).collect();
                let rendered =
                    serde_json::to_string_pretty(&compact).unwrap_or_else(|_| "[]".to_owned());
                rt.context.push_tail_disclosure(format!(
                    "[Pinned MCP server '@mcp:{server}' tools]\n{rendered}"
                ));
                rt.disclosed_mcp_servers.insert(server);
            }
        }

        // Small MCP servers (<= 3 tools) can have their compact schemas exposed directly
        // without requiring a separate mcp_search_tools round trip.
        for (server, schemas) in self.mcp.small_server_schemas(3).await {
            if rt.disclosed_mcp_servers.contains(&server) {
                continue;
            }
            let compact: Vec<Value> = schemas.iter().map(compact_tool_schema).collect();
            let rendered =
                serde_json::to_string_pretty(&compact).unwrap_or_else(|_| "[]".to_owned());
            rt.context
                .push_tail_disclosure(format!("[MCP server '{server}' compact tools]\n{rendered}"));
            rt.disclosed_mcp_servers.insert(server);
        }
    }

    async fn stream_model_step(
        &self,
        provider: &dyn Provider,
        req: &axvel_inference::providers::ChatRequest,
        session_id: &SessionId,
        cancel: &CancellationToken,
    ) -> Result<StreamStepOutput, AgentError> {
        self.stream_model_step_inner(provider, req, Some(session_id), cancel)
            .await
    }

    async fn stream_model_step_inner(
        &self,
        provider: &dyn Provider,
        req: &axvel_inference::providers::ChatRequest,
        session_id: Option<&SessionId>,
        cancel: &CancellationToken,
    ) -> Result<StreamStepOutput, AgentError> {
        let mut stream = provider.stream(req.clone(), cancel.clone()).await?;
        let mut text = String::new();
        let mut partials: HashMap<String, (String, String)> = HashMap::new();
        let mut tool_calls = Vec::new();
        let mut usage: Option<TokenUsage> = None;

        while let Some(ev_res) = stream.next().await {
            let ev = ev_res?;
            match ev {
                ChatEvent::TextDelta(delta) => {
                    text.push_str(&delta);
                    if let Some(sid) = session_id {
                        let payload = serde_json::to_value(MessageDeltaData { text: delta })?;
                        self.event_bus
                            .publish(Some(sid.clone()), EventTopic::MessageDelta, payload)
                            .await?;
                    }
                }
                ChatEvent::ReasoningDelta(delta) => {
                    if let Some(sid) = session_id {
                        let payload = serde_json::to_value(MessageDeltaData { text: delta })?;
                        self.event_bus
                            .publish(Some(sid.clone()), EventTopic::ReasoningDelta, payload)
                            .await?;
                    }
                }
                ChatEvent::ToolCallStart { id, name } => {
                    partials.entry(id).or_insert_with(|| (name, String::new()));
                }
                ChatEvent::ToolCallArgsDelta { id, delta } => {
                    if let Some((_, buf)) = partials.get_mut(&id) {
                        buf.push_str(&delta);
                    }
                }
                ChatEvent::ToolCallDone {
                    id,
                    name,
                    arguments,
                } => {
                    partials.remove(&id);
                    tool_calls.push(PendingToolCall {
                        id,
                        name,
                        arguments,
                    });
                }
                ChatEvent::Usage(u) => {
                    usage = Some(u);
                }
                ChatEvent::Done { .. } => break,
            }
        }

        // Flush any tool calls streamed via Start+ArgsDelta without an explicit Done event.
        for (id, (name, raw_args)) in partials {
            let arguments: Value = serde_json::from_str(&raw_args).unwrap_or_else(|_| json!({}));
            tool_calls.push(PendingToolCall {
                id,
                name,
                arguments,
            });
        }

        Ok(StreamStepOutput {
            text,
            tool_calls,
            usage,
        })
    }

    async fn publish_task_update(
        &self,
        session_id: &SessionId,
        task_id: &str,
        role: &str,
        phase: &str,
        status: &str,
        title: &str,
    ) -> Result<(), AgentError> {
        let payload = serde_json::to_value(TaskUpdatedData {
            task_id: task_id.to_owned(),
            role: role.to_owned(),
            phase: phase.to_owned(),
            status: status.to_owned(),
            title: title.to_owned(),
        })?;
        self.event_bus
            .publish(Some(session_id.clone()), EventTopic::TaskUpdated, payload)
            .await?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutoPhase {
    Plan,
    Execute,
}

fn is_complex_task_prompt(parts: &[ContentPart]) -> bool {
    let text: String = parts
        .iter()
        .filter_map(|p| match p {
            ContentPart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ");
    let lower = text.to_ascii_lowercase();
    let word_count = text.split_whitespace().count();
    word_count >= 25
        || lower.contains("refactor")
        || lower.contains("architect")
        || lower.contains("multi-file")
        || lower.contains("migrate")
        || lower.contains("implement")
}

fn looks_like_structured_plan(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("## execution plan")
        || lower.contains("## plan")
        || (lower.contains("1.") && lower.contains("2."))
}

struct StreamStepOutput {
    text: String,
    tool_calls: Vec<PendingToolCall>,
    usage: Option<TokenUsage>,
}

#[derive(Debug, Clone)]
struct PendingToolCall {
    id: String,
    name: String,
    arguments: Value,
}

fn subagent_tool_result(
    tool_call_id: String,
    name: String,
    content: String,
    is_error: bool,
) -> Message {
    Message {
        role: Role::Tool,
        parts: vec![MessagePart::ToolResult {
            tool_call_id,
            name: Some(name),
            content,
            is_error,
        }],
    }
}

fn extract_user_text(parts: &[ContentPart]) -> String {
    parts
        .iter()
        .filter_map(|p| match p {
            ContentPart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn content_parts_to_message(parts: &[ContentPart]) -> Message {
    let mut msg_parts = Vec::with_capacity(parts.len());
    for part in parts {
        match part {
            ContentPart::Text { text } => msg_parts.push(MessagePart::Text { text: text.clone() }),
            ContentPart::FileRef { path } => msg_parts.push(MessagePart::Text {
                text: format!("[Referenced file: {}]", path.display()),
            }),
            ContentPart::ImageBlob { blob, mime } => msg_parts.push(MessagePart::Text {
                text: format!("[Image blob {blob} ({mime})]"),
            }),
        }
    }
    if msg_parts.is_empty() {
        msg_parts.push(MessagePart::Text {
            text: String::new(),
        });
    }
    Message {
        role: Role::User,
        parts: msg_parts,
    }
}

fn is_mutating_effect(effects: &Effects) -> bool {
    match effects {
        Effects::None | Effects::Read(_) => false,
        Effects::Write(_) | Effects::Exec { .. } | Effects::Net(_) => true,
        Effects::Composite(items) => items.iter().any(is_mutating_effect),
    }
}

fn extract_paths_from_effects(effects: &Effects, workspace_root: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    match effects {
        Effects::Read(paths) | Effects::Write(paths) => {
            for p in paths {
                out.push(normalize_display_path(workspace_root, p));
            }
        }
        Effects::Exec { cwd: Some(p), .. } => {
            out.push(normalize_display_path(workspace_root, p));
        }
        Effects::Composite(items) => {
            for item in items {
                out.extend(extract_paths_from_effects(item, workspace_root));
            }
        }
        Effects::None | Effects::Exec { cwd: None, .. } | Effects::Net(_) => {}
    }
    out
}

fn format_lsp_error_block(errors: &[&DiagnosticItem]) -> String {
    let mut lines = vec![format!(
        "[LSP Post-Edit Diagnostics: {} error(s)]",
        errors.len()
    )];
    for d in errors.iter().take(20) {
        let code_part = d
            .code
            .as_deref()
            .map(|c| format!(" [{c}]"))
            .unwrap_or_default();
        let src_part = d
            .source
            .as_deref()
            .map(|s| format!(" ({s})"))
            .unwrap_or_default();
        lines.push(format!(
            "- {}:{}:{}{code_part}{src_part}: {}",
            d.file, d.line, d.col, d.message
        ));
    }
    if errors.len() > 20 {
        lines.push(format!("... and {} more error(s)", errors.len() - 20));
    }
    lines.join("\n")
}

/// Tolerant fallback tool-call parser for providers without native tool calling (ADR 010).
fn parse_fallback_tool_calls(text: &str) -> Result<Vec<PendingToolCall>, String> {
    let mut calls = Vec::new();
    let mut search_from = 0;

    while let Some(start) = text[search_from..].find("<tool_call>") {
        let abs_start = search_from + start + "<tool_call>".len();
        let Some(end) = text[abs_start..].find("</tool_call>") else {
            return Err("unclosed <tool_call> tag".to_owned());
        };
        let raw_json = text[abs_start..abs_start + end].trim();
        let val: Value =
            serde_json::from_str(raw_json).map_err(|e| format!("invalid tool_call JSON: {e}"))?;
        let name = val
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "tool_call JSON missing 'name'".to_owned())?
            .to_owned();
        let arguments = val.get("arguments").cloned().unwrap_or_else(|| json!({}));
        calls.push(PendingToolCall {
            id: format!("fallback_{}", calls.len() + 1),
            name,
            arguments,
        });
        search_from = abs_start + end + "</tool_call>".len();
    }

    let _ = parse_and_validate_compaction;
    Ok(calls)
}
