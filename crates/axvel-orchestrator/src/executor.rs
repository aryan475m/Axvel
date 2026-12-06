//! Role-specialized node execution (`Planner`, `Coder`, `Reviewer`, `Debugger`).

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use axvel_agent::{AgentRunner, SubagentTaskRequest};
use axvel_artifacts::ArtifactComment;
use axvel_code::RepoMapIndex;
use axvel_core::OrchestratorConfig;
use axvel_inference::providers::{ChatEvent, ChatRequest, Message, ProviderRouter, Role};
use futures_util::StreamExt;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use crate::error::OrchestratorError;
use crate::model::{AgentRole, OrchestrationRun, TaskNode};
use crate::semaphore::SlotPool;

/// Planned downstream task produced by [`NodeExecutor::run_planner`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PlannedTask {
    /// Unique node identifier within the run.
    pub id: String,
    /// Short display title.
    pub title: String,
    /// Actionable task instructions.
    pub description: String,
    /// Assigned agent role (`coder` or `reviewer`).
    pub role: AgentRole,
    /// Upstream dependency node IDs.
    #[serde(default)]
    pub deps: Vec<String>,
}

/// Output returned by [`NodeExecutor::run_planner`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanOutput {
    /// Plan artifact title.
    pub title: String,
    /// Markdown content persisted as the versioned `plan` artifact.
    pub markdown: String,
    /// Structured downstream Task DAG nodes.
    pub tasks: Vec<PlannedTask>,
}

/// Output returned by [`NodeExecutor::run_coder`] and [`NodeExecutor::run_debugger`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeExecOutput {
    /// Concise completion summary recorded on the node.
    pub summary: String,
    /// Workspace-relative modified paths.
    pub edited_files: Vec<String>,
}

/// Output returned by [`NodeExecutor::run_reviewer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewOutput {
    /// Review artifact title.
    pub title: String,
    /// Markdown content persisted as a `review_report` artifact.
    pub markdown: String,
    /// Whether the review passed.
    pub passed: bool,
    /// Concise summary recorded on the reviewer node.
    pub summary: String,
}

/// Context provided to [`NodeExecutor::run_planner`].
#[derive(Debug, Clone)]
pub struct PlannerContext {
    /// Active orchestration run metadata.
    pub run: OrchestrationRun,
    /// Prior plan markdown when revising an existing plan.
    pub prior_plan: Option<String>,
    /// Explicit user revision feedback.
    pub feedback: Option<String>,
    /// Unresolved inline review comments from the prior plan version.
    pub unresolved_comments: Vec<ArtifactComment>,
}

/// Context provided to [`NodeExecutor::run_coder`] and [`NodeExecutor::run_reviewer`].
#[derive(Debug, Clone)]
pub struct NodeExecContext {
    /// Owning orchestration run metadata.
    pub run: OrchestrationRun,
    /// Target DAG node.
    pub node: TaskNode,
    /// Effective working directory (either scratch worktree or main workspace).
    pub effective_workspace: PathBuf,
    /// Optional repair summary from an immediately preceding `Debugger` retry pass.
    pub debugger_note: Option<String>,
}

/// Context provided to [`NodeExecutor::run_debugger`].
#[derive(Debug, Clone)]
pub struct DebuggerContext {
    /// Owning orchestration run metadata.
    pub run: OrchestrationRun,
    /// Node that failed execution or verification.
    pub failed_node: TaskNode,
    /// Effective working directory for repairing the failure.
    pub effective_workspace: PathBuf,
    /// Concrete failure message or LSP diagnostics output.
    pub failure_error: String,
}

/// Abstraction over role-specialized execution so both production `AgentRunner` and
/// deterministic test executors share the exact same DAG scheduler & semaphore logic.
#[async_trait]
pub trait NodeExecutor: Send + Sync {
    /// Classify which [`SlotPool`] (`Local` vs `Cloud`) a role uses under current routing.
    fn slot_pool_for_role(&self, role: AgentRole) -> SlotPool;

    /// Decompose a user goal into a structured Task DAG and plan markdown.
    async fn run_planner(
        &self,
        ctx: PlannerContext,
        cancel: CancellationToken,
    ) -> Result<PlanOutput, OrchestratorError>;

    /// Execute an implementation node (`Coder`).
    async fn run_coder(
        &self,
        ctx: NodeExecContext,
        cancel: CancellationToken,
    ) -> Result<NodeExecOutput, OrchestratorError>;

    /// Execute a verification / code review node (`Reviewer`).
    async fn run_reviewer(
        &self,
        ctx: NodeExecContext,
        cancel: CancellationToken,
    ) -> Result<ReviewOutput, OrchestratorError>;

    /// Diagnose and repair a failed node (`Debugger`).
    async fn run_debugger(
        &self,
        ctx: DebuggerContext,
        cancel: CancellationToken,
    ) -> Result<NodeExecOutput, OrchestratorError>;
}

/// Build the role-specific system prompt with the deterministic host OS and shell environment block.
#[must_use]
pub fn role_system_prompt(role: AgentRole) -> String {
    let base = match role {
        AgentRole::Planner => concat!(
            "You are the Axvel Orchestrator Planner.\n",
            "Decompose the user goal into a clean Task DAG of `coder` and `reviewer` nodes.\n",
            "Return JSON matching:\n",
            "```json\n",
            "{\n",
            "  \"title\": \"Short plan title\",\n",
            "  \"markdown\": \"# Plan\\n...\",\n",
            "  \"tasks\": [\n",
            "    { \"id\": \"implement\", \"title\": \"...\", \"description\": \"...\", \"role\": \"coder\", \"deps\": [] },\n",
            "    { \"id\": \"review\", \"title\": \"Review changes\", \"description\": \"...\", \"role\": \"reviewer\", \"deps\": [\"implement\"] }\n",
            "  ]\n",
            "}\n",
            "```\n",
            "Use short lowercase snake_case IDs, avoid cycles, and include a final `reviewer` node."
        ),
        AgentRole::Coder => concat!(
            "You are an Axvel Orchestrator Coder.\n",
            "Implement the assigned task carefully in the workspace, keeping changes clean and minimal.\n",
            "Verify edited files and fix any LSP/compiler errors surfaced after edits."
        ),
        AgentRole::Reviewer => concat!(
            "You are an Axvel Orchestrator Reviewer.\n",
            "Inspect diffs and code quality in read-only mode. Do not modify files.\n",
            "Return a structured Markdown review report starting with `STATUS: PASS` or `STATUS: FAIL`."
        ),
        AgentRole::Debugger => concat!(
            "You are an Axvel Orchestrator Debugger.\n",
            "Analyze the concrete failure output or compiler/LSP diagnostics and apply a minimal, verified fix."
        ),
    };
    format!("{base}\n\n{}", axvel_agent::host_environment_block())
}

/// Production [`NodeExecutor`] wired to `AgentRunner`, `ProviderRouter`, and `OrchestratorConfig`.
#[derive(Clone)]
pub struct AgentNodeExecutor {
    agent: AgentRunner,
    router: Arc<ProviderRouter>,
    config: OrchestratorConfig,
}

impl AgentNodeExecutor {
    /// Construct a new [`AgentNodeExecutor`].
    #[must_use]
    pub fn new(
        agent: AgentRunner,
        router: Arc<ProviderRouter>,
        config: OrchestratorConfig,
    ) -> Self {
        Self {
            agent,
            router,
            config,
        }
    }

    /// Configured maximum step cap for `role`.
    #[must_use]
    pub fn max_steps_for_role(&self, role: AgentRole) -> usize {
        self.config.max_steps_for_role(role.as_str())
    }

    fn role_override(&self, role: AgentRole) -> Option<String> {
        self.config
            .role_models
            .get(role.as_str())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }

    fn select_provider_for_role(
        &self,
        role: AgentRole,
    ) -> Result<(Arc<dyn axvel_inference::providers::Provider>, String), OrchestratorError> {
        let profile = self.role_override(role);
        self.router
            .select_with_profile(profile.as_deref(), Some(role.as_str()))
            .or_else(|_| self.router.select_with_model(Some(role.as_str())))
            .or_else(|_| self.router.select_with_model(None))
            .map_err(OrchestratorError::from)
    }
}

#[async_trait]
impl NodeExecutor for AgentNodeExecutor {
    fn slot_pool_for_role(&self, role: AgentRole) -> SlotPool {
        let Ok((provider, _)) = self.select_provider_for_role(role) else {
            return SlotPool::Local;
        };
        let is_local = self
            .router
            .get_endpoint_config(provider.id())
            .map(|ep| ep.is_local)
            .unwrap_or(true);
        if is_local {
            SlotPool::Local
        } else {
            SlotPool::Cloud
        }
    }

    async fn run_planner(
        &self,
        ctx: PlannerContext,
        cancel: CancellationToken,
    ) -> Result<PlanOutput, OrchestratorError> {
        let (provider, model) = self.select_provider_for_role(AgentRole::Planner)?;

        let repo_map = RepoMapIndex::build(&ctx.run.workspace)
            .map(|(idx, _)| idx.render(&[], 1024))
            .unwrap_or_default();

        let mut user_prompt = format!(
            "Goal:\n{}\n\nWorkspace: {}\n",
            ctx.run.goal,
            ctx.run.workspace.display()
        );
        if !repo_map.trim().is_empty() {
            user_prompt.push_str("\nRepository Map:\n");
            user_prompt.push_str(&repo_map);
            user_prompt.push('\n');
        }
        if let Some(ref prior) = ctx.prior_plan {
            user_prompt.push_str("\nPrevious Plan:\n");
            user_prompt.push_str(prior);
            user_prompt.push('\n');
        }
        if !ctx.unresolved_comments.is_empty() {
            user_prompt.push_str("\nUnresolved Review Comments:\n");
            for c in &ctx.unresolved_comments {
                let loc = match (c.line_start, c.line_end, c.section.as_deref()) {
                    (Some(s), Some(e), _) => format!("lines {s}-{e}"),
                    (Some(s), None, _) => format!("line {s}"),
                    (_, _, Some(sec)) => format!("section '{sec}'"),
                    _ => "general".to_owned(),
                };
                user_prompt.push_str(&format!("- ({loc}, {}): {}\n", c.author, c.body));
            }
        }
        if let Some(ref fb) = ctx.feedback {
            user_prompt.push_str("\nRequested Changes:\n");
            user_prompt.push_str(fb);
            user_prompt.push('\n');
        }

        let system_prompt = role_system_prompt(AgentRole::Planner);

        let chat_req = ChatRequest::new(
            model,
            vec![
                Message::text(Role::System, system_prompt),
                Message::text(Role::User, user_prompt),
            ],
        );

        let mut stream = provider.stream(chat_req, cancel.clone()).await?;
        let mut raw_text = String::new();
        while let Some(ev) = stream.next().await {
            if cancel.is_cancelled() {
                return Err(OrchestratorError::Cancelled);
            }
            if let ChatEvent::TextDelta(delta) = ev? {
                raw_text.push_str(&delta);
            }
        }

        Ok(parse_plan_output(&ctx.run.goal, &raw_text))
    }

    async fn run_coder(
        &self,
        ctx: NodeExecContext,
        cancel: CancellationToken,
    ) -> Result<NodeExecOutput, OrchestratorError> {
        let mut prompt = format!(
            "Overall Goal: {}\n\nAssigned Task [{}]: {}\n{}\n",
            ctx.run.goal, ctx.node.id, ctx.node.title, ctx.node.description
        );
        if let Some(ref note) = ctx.debugger_note {
            prompt.push_str("\nDebugger Repair Context:\n");
            prompt.push_str(note);
            prompt.push('\n');
        }

        let sid = ctx.run.session_id.parse().ok();
        let res = self
            .agent
            .run_subagent_task(
                SubagentTaskRequest {
                    workspace: ctx.effective_workspace,
                    parent_session_id: sid,
                    role: AgentRole::Coder.as_str().to_owned(),
                    profile_override: self.role_override(AgentRole::Coder),
                    system_prompt: role_system_prompt(AgentRole::Coder),
                    user_prompt: prompt,
                    read_only: false,
                    max_steps: self.max_steps_for_role(AgentRole::Coder),
                },
                cancel,
            )
            .await?;

        if res.lsp_error_count > 0 {
            let detail = res
                .lsp_error_summary
                .unwrap_or_else(|| format!("{} LSP error(s) remain", res.lsp_error_count));
            return Err(OrchestratorError::InvalidState(detail));
        }

        let summary = if res.text.trim().is_empty() {
            format!(
                "Completed '{}' ({} tool call(s))",
                ctx.node.title, res.tool_calls
            )
        } else {
            truncate_summary(&res.text, 240)
        };

        Ok(NodeExecOutput {
            summary,
            edited_files: res.edited_files,
        })
    }

    async fn run_reviewer(
        &self,
        ctx: NodeExecContext,
        cancel: CancellationToken,
    ) -> Result<ReviewOutput, OrchestratorError> {
        let sid = ctx.run.session_id.parse().ok();
        let lsp_snap = self
            .agent
            .lsp()
            .status(Some(&ctx.effective_workspace))
            .await;

        let prompt = format!(
            "Overall Goal: {}\n\nReview Task [{}]: {}\n{}\n\nLSP Summary: {} error(s), {} warning(s).\nInspect the workspace changes and diagnostics in read-only mode and produce a concise Markdown review report. Start with `STATUS: PASS` or `STATUS: FAIL`.",
            ctx.run.goal,
            ctx.node.id,
            ctx.node.title,
            ctx.node.description,
            lsp_snap.total_errors,
            lsp_snap.total_warnings,
        );

        let res = self
            .agent
            .run_subagent_task(
                SubagentTaskRequest {
                    workspace: ctx.effective_workspace,
                    parent_session_id: sid,
                    role: AgentRole::Reviewer.as_str().to_owned(),
                    profile_override: self.role_override(AgentRole::Reviewer),
                    system_prompt: role_system_prompt(AgentRole::Reviewer),
                    user_prompt: prompt,
                    read_only: true,
                    max_steps: self.max_steps_for_role(AgentRole::Reviewer),
                },
                cancel,
            )
            .await?;

        let lower = res.text.to_ascii_lowercase();
        let explicit_fail = lower.contains("status: fail") || lsp_snap.total_errors > 0;
        let passed = !explicit_fail;
        let markdown = if res.text.trim().is_empty() {
            format!(
                "# Review Report\n\n- Status: **{}**\n- LSP Errors: {}\n- LSP Warnings: {}\n",
                if passed { "PASS" } else { "FAIL" },
                lsp_snap.total_errors,
                lsp_snap.total_warnings
            )
        } else {
            res.text.clone()
        };

        Ok(ReviewOutput {
            title: format!("Review: {}", ctx.node.title),
            markdown,
            passed,
            summary: if passed {
                "Review passed".to_owned()
            } else {
                "Review flagged issues".to_owned()
            },
        })
    }

    async fn run_debugger(
        &self,
        ctx: DebuggerContext,
        cancel: CancellationToken,
    ) -> Result<NodeExecOutput, OrchestratorError> {
        let sid = ctx.run.session_id.parse().ok();
        let prompt = format!(
            "Overall Goal: {}\n\nFailed Node [{} - {}]: {}\n\nFailure Output / Diagnostics:\n{}\n\nDiagnose and fix the root cause in the workspace.",
            ctx.run.goal,
            ctx.failed_node.id,
            ctx.failed_node.title,
            ctx.failed_node.description,
            ctx.failure_error
        );

        let res = self
            .agent
            .run_subagent_task(
                SubagentTaskRequest {
                    workspace: ctx.effective_workspace,
                    parent_session_id: sid,
                    role: AgentRole::Debugger.as_str().to_owned(),
                    profile_override: self.role_override(AgentRole::Debugger),
                    system_prompt: role_system_prompt(AgentRole::Debugger),
                    user_prompt: prompt,
                    read_only: false,
                    max_steps: self.max_steps_for_role(AgentRole::Debugger),
                },
                cancel,
            )
            .await?;

        let summary = if res.text.trim().is_empty() {
            format!("Debugger completed repair for '{}'", ctx.failed_node.id)
        } else {
            truncate_summary(&res.text, 240)
        };

        Ok(NodeExecOutput {
            summary,
            edited_files: res.edited_files,
        })
    }
}

#[derive(Debug, Deserialize)]
struct RawPlanPayload {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    markdown: Option<String>,
    #[serde(default)]
    tasks: Vec<PlannedTask>,
}

fn parse_plan_output(goal: &str, raw: &str) -> PlanOutput {
    let trimmed = raw.trim();
    if let Some(json_str) = extract_json_block(trimmed) {
        if let Ok(payload) = serde_json::from_str::<RawPlanPayload>(json_str)
            && !payload.tasks.is_empty()
        {
            let title = payload
                .title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "Execution Plan".to_owned());
            let markdown = payload
                .markdown
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| format_tasks_markdown(&title, goal, &payload.tasks));
            return PlanOutput {
                title,
                markdown,
                tasks: payload.tasks,
            };
        }
        if let Ok(tasks) = serde_json::from_str::<Vec<PlannedTask>>(json_str)
            && !tasks.is_empty()
        {
            let title = "Execution Plan".to_owned();
            let markdown = format_tasks_markdown(&title, goal, &tasks);
            return PlanOutput {
                title,
                markdown,
                tasks,
            };
        }
    }

    let fallback_tasks = vec![
        PlannedTask {
            id: "implement".to_owned(),
            title: "Implement goal".to_owned(),
            description: goal.to_owned(),
            role: AgentRole::Coder,
            deps: Vec::new(),
        },
        PlannedTask {
            id: "review".to_owned(),
            title: "Review changes".to_owned(),
            description: "Inspect modified files and diagnostics.".to_owned(),
            role: AgentRole::Reviewer,
            deps: vec!["implement".to_owned()],
        },
    ];
    let markdown = if trimmed.is_empty() {
        format_tasks_markdown("Execution Plan", goal, &fallback_tasks)
    } else {
        trimmed.to_owned()
    };

    PlanOutput {
        title: "Execution Plan".to_owned(),
        markdown,
        tasks: fallback_tasks,
    }
}

fn extract_json_block(text: &str) -> Option<&str> {
    if text.starts_with('{') || text.starts_with('[') {
        return Some(text);
    }
    if let Some(start) = text.find("```json") {
        let rest = &text[start + "```json".len()..];
        if let Some(end) = rest.find("```") {
            return Some(rest[..end].trim());
        }
    }
    if let Some(start) = text.find("```") {
        let rest = &text[start + "```".len()..];
        if let Some(end) = rest.find("```") {
            let candidate = rest[..end].trim();
            if candidate.starts_with('{') || candidate.starts_with('[') {
                return Some(candidate);
            }
        }
    }
    None
}

fn format_tasks_markdown(title: &str, goal: &str, tasks: &[PlannedTask]) -> String {
    let mut out = format!("# {title}\n\n**Goal:** {goal}\n\n## Task DAG\n\n");
    for task in tasks {
        let deps = if task.deps.is_empty() {
            "none".to_owned()
        } else {
            task.deps.join(", ")
        };
        out.push_str(&format!(
            "- **{}** (`{}` · role `{}` · deps: {})\n  {}\n",
            task.title,
            task.id,
            task.role.as_str(),
            deps,
            task.description
        ));
    }
    out
}

fn truncate_summary(raw: &str, max_chars: usize) -> String {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let prefix: String = collapsed
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        format!("{prefix}…")
    }
}
