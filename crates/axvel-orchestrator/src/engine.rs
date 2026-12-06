//! Orchestration DAG scheduler, plan approval workflow, debugger retries, and event emission.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axvel_artifacts::{ArtifactKind, ArtifactStatus, ArtifactStore, CreateArtifactRequest};
use axvel_core::{AxvelPaths, EventBus, OrchestratorConfig};
use axvel_protocol::events::{
    ArtifactCreatedData, ArtifactUpdatedData, EventTopic, OrchestratorNodeUpdatedData,
    OrchestratorRunUpdatedData,
};
use axvel_protocol::ids::SessionId;
use axvel_protocol::orchestrator::ArtifactSummaryDto;
use chrono::Utc;
use tokio::sync::Mutex;
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;
use tracing::warn;
use ulid::Ulid;

use crate::dag::{ready_nodes, validate_dag};
use crate::error::OrchestratorError;
use crate::executor::{
    DebuggerContext, NodeExecContext, NodeExecutor, PlannedTask, PlannerContext,
};
use crate::model::{
    AgentRole, NodeStatus, OrchestrationRun, RunSnapshot, RunStatus, SlotUtilization,
    StartRunRequest, TaskNode,
};
use crate::semaphore::{InferenceSemaphore, SlotPermit, SlotPool};
use crate::store::OrchestratorStore;
use crate::worktree::{MergeOutcome, WorktreeCoordinator, WorktreeLease};

struct ActiveRunHandle {
    token: u64,
    cancel: CancellationToken,
    handle: JoinHandle<()>,
}

/// Multi-agent DAG orchestrator engine managing persistence, semaphore pools, worktrees, and events.
#[derive(Clone)]
pub struct OrchestratorEngine {
    store: OrchestratorStore,
    artifacts: Arc<ArtifactStore>,
    event_bus: EventBus,
    paths: AxvelPaths,
    config: OrchestratorConfig,
    semaphore: Arc<InferenceSemaphore>,
    worktrees: Arc<WorktreeCoordinator>,
    executor: Arc<dyn NodeExecutor>,
    active_runs: Arc<Mutex<HashMap<String, ActiveRunHandle>>>,
    next_handle_token: Arc<AtomicU64>,
}

impl OrchestratorEngine {
    /// Construct a new [`OrchestratorEngine`] with a shared global [`InferenceSemaphore`].
    #[must_use]
    pub fn new(
        store: OrchestratorStore,
        artifacts: Arc<ArtifactStore>,
        event_bus: EventBus,
        paths: AxvelPaths,
        config: OrchestratorConfig,
        executor: Arc<dyn NodeExecutor>,
    ) -> Self {
        let semaphore = Arc::new(InferenceSemaphore::new(
            config.max_local_slots,
            config.max_cloud_slots,
        ));
        Self {
            store,
            artifacts,
            event_bus,
            paths,
            config,
            semaphore,
            worktrees: Arc::new(WorktreeCoordinator::new()),
            executor,
            active_runs: Arc::new(Mutex::new(HashMap::new())),
            next_handle_token: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Borrow the underlying persistent [`OrchestratorStore`].
    #[must_use]
    pub fn store(&self) -> &OrchestratorStore {
        &self.store
    }

    /// Borrow the shared [`InferenceSemaphore`].
    #[must_use]
    pub fn semaphore(&self) -> &Arc<InferenceSemaphore> {
        &self.semaphore
    }

    /// Return live global slot utilization (`local_in_use / local_max`, `cloud_in_use / cloud_max`).
    #[must_use]
    pub fn slot_utilization(&self) -> SlotUtilization {
        self.semaphore.utilization()
    }

    /// Mark any orphaned `running` nodes from a prior crash as `interrupted`.
    pub async fn recover_interrupted(&self) -> Result<usize, OrchestratorError> {
        self.store.recover_interrupted().await
    }

    /// Start a new orchestration run: persists the initial `Planner` node and spawns planning.
    pub async fn start_run(&self, req: StartRunRequest) -> Result<RunSnapshot, OrchestratorError> {
        let goal = req.goal.trim().to_owned();
        if goal.is_empty() {
            return Err(OrchestratorError::InvalidState(
                "orchestration goal must not be empty".into(),
            ));
        }

        let now = Utc::now();
        let run = OrchestrationRun {
            id: format!("run_{}", Ulid::generate()),
            session_id: req.session_id,
            workspace: req.workspace,
            goal: goal.clone(),
            status: RunStatus::Planning,
            auto_approve_plan: req.auto_approve_plan,
            max_local_slots: req
                .max_local_slots
                .unwrap_or(self.config.max_local_slots)
                .max(1),
            max_cloud_slots: req
                .max_cloud_slots
                .unwrap_or(self.config.max_cloud_slots)
                .max(1),
            plan_artifact_id: None,
            error: None,
            created_at: now,
            updated_at: now,
        };

        let mut plan_node = TaskNode::new(
            "plan",
            "Create Execution Plan",
            goal,
            AgentRole::Planner,
            Vec::new(),
            self.config.default_max_retries,
        );
        plan_node.status = NodeStatus::Ready;

        self.store
            .create_run(run.clone(), vec![plan_node.clone()])
            .await?;

        self.emit_run_updated(&run).await;
        self.emit_node_updated(&run.id, &run.session_id, &plan_node)
            .await;

        let cancel = CancellationToken::new();
        let engine = self.clone();
        let run_id = run.id.clone();
        let cancel_clone = cancel.clone();
        self.spawn_run_task(&run.id, cancel, async move {
            run_planning_phase(engine, run_id, None, cancel_clone).await;
        })
        .await;

        Ok(RunSnapshot {
            run,
            nodes: vec![plan_node],
            artifacts: Vec::new(),
            slots: self.slot_utilization(),
        })
    }

    /// Start a pre-planned DAG directly (bypassing the Planner step); useful for programmatic
    /// execution and deterministic DAG scheduling tests.
    pub async fn start_preplanned_run(
        &self,
        req: StartRunRequest,
        nodes: Vec<TaskNode>,
    ) -> Result<RunSnapshot, OrchestratorError> {
        validate_dag(&nodes)?;
        let now = Utc::now();
        let run = OrchestrationRun {
            id: format!("run_{}", Ulid::generate()),
            session_id: req.session_id,
            workspace: req.workspace,
            goal: req.goal,
            status: RunStatus::Running,
            auto_approve_plan: true,
            max_local_slots: req
                .max_local_slots
                .unwrap_or(self.config.max_local_slots)
                .max(1),
            max_cloud_slots: req
                .max_cloud_slots
                .unwrap_or(self.config.max_cloud_slots)
                .max(1),
            plan_artifact_id: None,
            error: None,
            created_at: now,
            updated_at: now,
        };

        self.store.create_run(run.clone(), nodes.clone()).await?;
        self.emit_run_updated(&run).await;
        for node in &nodes {
            self.emit_node_updated(&run.id, &run.session_id, node).await;
        }

        let cancel = CancellationToken::new();
        let engine = self.clone();
        let run_id = run.id.clone();
        let cancel_clone = cancel.clone();
        self.spawn_run_task(&run.id, cancel, async move {
            drive_dag(engine, run_id, cancel_clone).await;
        })
        .await;

        Ok(RunSnapshot {
            run,
            nodes,
            artifacts: Vec::new(),
            slots: self.slot_utilization(),
        })
    }

    /// List persisted orchestration runs (newest first), optionally scoped to `session_id`.
    pub async fn list_runs(
        &self,
        session_id: Option<&str>,
    ) -> Result<(Vec<OrchestrationRun>, SlotUtilization), OrchestratorError> {
        let runs = self.store.list_runs(session_id).await?;
        Ok((runs, self.slot_utilization()))
    }

    /// Fetch full run state, DAG nodes, run artifacts, and current slot utilization.
    pub async fn get_run(&self, run_id: &str) -> Result<RunSnapshot, OrchestratorError> {
        let run = self.store.get_run(run_id).await?;
        let nodes = self.store.list_nodes(run_id).await?;
        let artifacts: Vec<ArtifactSummaryDto> = self
            .artifacts
            .list_artifacts(None, Some(run_id))
            .await?
            .into_iter()
            .map(Into::into)
            .collect();
        Ok(RunSnapshot {
            run,
            nodes,
            artifacts,
            slots: self.slot_utilization(),
        })
    }

    /// Approve a waiting plan and unblock execution of the downstream Task DAG.
    pub async fn approve_plan(&self, run_id: &str) -> Result<RunSnapshot, OrchestratorError> {
        let mut run = self.store.get_run(run_id).await?;
        if run.status != RunStatus::WaitingApproval {
            return Err(OrchestratorError::InvalidState(format!(
                "run '{}' is in state {:?}, expected waiting_approval",
                run_id, run.status
            )));
        }

        if let Some(ref aid) = run.plan_artifact_id
            && let Ok(summary) = self
                .artifacts
                .set_status(aid, ArtifactStatus::Approved)
                .await
            && let Ok(doc) = self
                .artifacts
                .get_artifact(aid, Some(summary.version))
                .await
        {
            self.emit_artifact_updated(&doc).await;
        }

        let mut nodes = self.store.list_nodes(run_id).await?;
        if let Some(plan_node) = nodes.iter_mut().find(|n| n.id == "plan") {
            plan_node.status = NodeStatus::Completed;
            plan_node.output_summary = Some("Plan approved".to_owned());
            plan_node.error = None;
            plan_node.updated_at = Utc::now();
            self.store.update_node(run_id, plan_node).await?;
            self.emit_node_updated(run_id, &run.session_id, plan_node)
                .await;
        }

        run.status = RunStatus::Running;
        run.error = None;
        run.updated_at = Utc::now();
        self.store.update_run(&run).await?;
        self.emit_run_updated(&run).await;

        let cancel = CancellationToken::new();
        let engine = self.clone();
        let rid = run.id.clone();
        let cancel_clone = cancel.clone();
        self.spawn_run_task(&run.id, cancel, async move {
            drive_dag(engine, rid, cancel_clone).await;
        })
        .await;

        self.get_run(run_id).await
    }

    /// Request changes to a waiting plan, re-running `Planner` with feedback + unresolved inline
    /// comments to produce `v(n+1)` of the `plan` artifact.
    pub async fn request_plan_changes(
        &self,
        run_id: &str,
        feedback: &str,
    ) -> Result<RunSnapshot, OrchestratorError> {
        let fb = feedback.trim().to_owned();
        if fb.is_empty() {
            return Err(OrchestratorError::InvalidState(
                "plan revision feedback must not be empty".into(),
            ));
        }

        let mut run = self.store.get_run(run_id).await?;
        if run.status != RunStatus::WaitingApproval {
            return Err(OrchestratorError::InvalidState(format!(
                "run '{}' is in state {:?}, expected waiting_approval",
                run_id, run.status
            )));
        }

        if let Some(ref aid) = run.plan_artifact_id
            && let Ok(summary) = self
                .artifacts
                .set_status(aid, ArtifactStatus::ChangesRequested)
                .await
            && let Ok(doc) = self
                .artifacts
                .get_artifact(aid, Some(summary.version))
                .await
        {
            self.emit_artifact_updated(&doc).await;
        }

        let mut nodes = self.store.list_nodes(run_id).await?;
        if let Some(plan_node) = nodes.iter_mut().find(|n| n.id == "plan") {
            plan_node.status = NodeStatus::Ready;
            plan_node.error = None;
            plan_node.updated_at = Utc::now();
            self.store.update_node(run_id, plan_node).await?;
            self.emit_node_updated(run_id, &run.session_id, plan_node)
                .await;
        }

        run.status = RunStatus::Planning;
        run.error = None;
        run.updated_at = Utc::now();
        self.store.update_run(&run).await?;
        self.emit_run_updated(&run).await;

        let cancel = CancellationToken::new();
        let engine = self.clone();
        let rid = run.id.clone();
        let cancel_clone = cancel.clone();
        self.spawn_run_task(&run.id, cancel, async move {
            run_planning_phase(engine, rid, Some(fb), cancel_clone).await;
        })
        .await;

        self.get_run(run_id).await
    }

    /// Retry a `failed`, `interrupted`, or `canceled` node and resume DAG execution.
    pub async fn retry_node(
        &self,
        run_id: &str,
        node_id: &str,
    ) -> Result<RunSnapshot, OrchestratorError> {
        let mut run = self.store.get_run(run_id).await?;
        let mut nodes = self.store.list_nodes(run_id).await?;
        let total_nodes = nodes.len();
        let Some(target) = nodes.iter_mut().find(|n| n.id == node_id) else {
            return Err(OrchestratorError::NotFound(format!(
                "orchestrator node {run_id}/{node_id}"
            )));
        };

        if !matches!(
            target.status,
            NodeStatus::Failed | NodeStatus::Interrupted | NodeStatus::Canceled
        ) {
            return Err(OrchestratorError::InvalidState(format!(
                "node '{}' cannot be retried from state {:?}",
                node_id, target.status
            )));
        }

        let is_plan_retry = target.id == "plan" && total_nodes == 1;
        target.status = NodeStatus::Ready;
        target.error = None;
        target.updated_at = Utc::now();
        self.store.update_node(run_id, target).await?;
        self.emit_node_updated(run_id, &run.session_id, target)
            .await;

        run.status = if is_plan_retry {
            RunStatus::Planning
        } else {
            RunStatus::Running
        };
        run.error = None;
        run.updated_at = Utc::now();
        self.store.update_run(&run).await?;
        self.emit_run_updated(&run).await;

        let is_active = {
            let guard = self.active_runs.lock().await;
            guard.contains_key(run_id)
        };
        if !is_active {
            let cancel = CancellationToken::new();
            let engine = self.clone();
            let rid = run.id.clone();
            let cancel_clone = cancel.clone();
            self.spawn_run_task(&run.id, cancel, async move {
                if is_plan_retry {
                    run_planning_phase(engine, rid, None, cancel_clone).await;
                } else {
                    drive_dag(engine, rid, cancel_clone).await;
                }
            })
            .await;
        }

        self.get_run(run_id).await
    }

    /// Cancel an active orchestration run, releasing semaphore slots and stopping child work.
    pub async fn cancel_run(
        &self,
        run_id: &str,
    ) -> Result<(bool, OrchestrationRun, SlotUtilization), OrchestratorError> {
        let active_handle = {
            let mut guard = self.active_runs.lock().await;
            guard.remove(run_id)
        };
        let had_active = if let Some(active) = active_handle {
            active.cancel.cancel();
            let _ = active.handle.await;
            true
        } else {
            false
        };

        let mut run = self.store.get_run(run_id).await?;
        let mut nodes = self.store.list_nodes(run_id).await?;
        let now = Utc::now();
        let mut changed_any = had_active;

        for node in &mut nodes {
            if !matches!(node.status, NodeStatus::Completed | NodeStatus::Canceled) {
                node.status = NodeStatus::Canceled;
                node.updated_at = now;
                self.store.update_node(run_id, node).await?;
                self.emit_node_updated(run_id, &run.session_id, node).await;
                changed_any = true;
            }
        }

        if !matches!(run.status, RunStatus::Completed | RunStatus::Canceled) {
            run.status = RunStatus::Canceled;
            run.updated_at = now;
            self.store.update_run(&run).await?;
            self.emit_run_updated(&run).await;
            changed_any = true;
        }

        Ok((changed_any, run, self.slot_utilization()))
    }

    /// Cancel and await all active orchestration runs during daemon shutdown.
    pub async fn shutdown_all(&self) {
        let handles: Vec<(String, ActiveRunHandle)> = {
            let mut guard = self.active_runs.lock().await;
            guard.drain().collect()
        };
        for (_, h) in &handles {
            h.cancel.cancel();
        }
        for (run_id, h) in handles {
            let _ = h.handle.await;
            if let Ok(mut run) = self.store.get_run(&run_id).await
                && !matches!(
                    run.status,
                    RunStatus::Completed | RunStatus::Failed | RunStatus::Canceled
                )
            {
                run.status = RunStatus::Canceled;
                run.updated_at = Utc::now();
                let _ = self.store.update_run(&run).await;
            }
        }
    }

    async fn spawn_run_task<F>(&self, run_id: &str, cancel: CancellationToken, fut: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let token = self.next_handle_token.fetch_add(1, Ordering::SeqCst);
        let active_runs = Arc::clone(&self.active_runs);
        let rid_cleanup = run_id.to_owned();
        let cancel_store = cancel.clone();

        let prev = {
            let mut guard = self.active_runs.lock().await;
            guard.remove(run_id)
        };
        if let Some(old) = prev {
            old.cancel.cancel();
            let _ = old.handle.await;
        }

        let handle = tokio::spawn(async move {
            fut.await;
            let mut guard = active_runs.lock().await;
            if guard.get(&rid_cleanup).is_some_and(|h| h.token == token) {
                guard.remove(&rid_cleanup);
            }
        });

        let mut guard = self.active_runs.lock().await;
        guard.insert(
            run_id.to_owned(),
            ActiveRunHandle {
                token,
                cancel: cancel_store,
                handle,
            },
        );
    }

    async fn acquire_slots(
        &self,
        run_cap: &InferenceSemaphore,
        pool: SlotPool,
        cancel: &CancellationToken,
    ) -> Result<(SlotPermit, SlotPermit), OrchestratorError> {
        let run_permit = run_cap.acquire(pool, cancel).await?;
        let global_permit = self.semaphore.acquire(pool, cancel).await?;
        Ok((run_permit, global_permit))
    }

    async fn emit_run_updated(&self, run: &OrchestrationRun) {
        let sid: Option<SessionId> = run.session_id.parse().ok();
        if let Ok(payload) = serde_json::to_value(OrchestratorRunUpdatedData {
            run: run.clone().into(),
            slots: self.slot_utilization().into(),
        }) {
            let _ = self
                .event_bus
                .publish(sid, EventTopic::OrchestratorRunUpdated, payload)
                .await;
        }
    }

    async fn emit_node_updated(&self, run_id: &str, session_id: &str, node: &TaskNode) {
        let sid: Option<SessionId> = session_id.parse().ok();
        if let Ok(payload) = serde_json::to_value(OrchestratorNodeUpdatedData {
            run_id: run_id.to_owned(),
            session_id: session_id.to_owned(),
            node: node.clone().into(),
            slots: self.slot_utilization().into(),
        }) {
            let _ = self
                .event_bus
                .publish(sid, EventTopic::OrchestratorNodeUpdated, payload)
                .await;
        }
    }

    async fn emit_artifact_created(&self, doc: &axvel_artifacts::ArtifactDocument) {
        let sid: Option<SessionId> = doc.session_id.parse().ok();
        let summary = ArtifactSummaryDto {
            artifact_id: doc.artifact_id.clone(),
            session_id: doc.session_id.clone(),
            run_id: doc.run_id.clone(),
            node_id: doc.node_id.clone(),
            kind: doc.kind.into(),
            title: doc.title.clone(),
            version: doc.latest_version,
            status: doc.status.into(),
            body_hash: doc.body_hash.clone(),
            unresolved_comments: doc.comments.iter().filter(|c| !c.resolved).count(),
            created_at: doc.created_at,
            updated_at: doc.updated_at,
        };
        if let Ok(payload) = serde_json::to_value(ArtifactCreatedData { artifact: summary }) {
            let _ = self
                .event_bus
                .publish(sid, EventTopic::ArtifactCreated, payload)
                .await;
        }
    }

    async fn emit_artifact_updated(&self, doc: &axvel_artifacts::ArtifactDocument) {
        let sid: Option<SessionId> = doc.session_id.parse().ok();
        if let Ok(payload) = serde_json::to_value(ArtifactUpdatedData {
            artifact_id: doc.artifact_id.clone(),
            kind: doc.kind.as_str().to_owned(),
            title: doc.title.clone(),
            body: doc.content.clone(),
            run_id: doc.run_id.clone(),
            node_id: doc.node_id.clone(),
            version: Some(doc.latest_version),
            status: Some(doc.status.into()),
            body_hash: Some(doc.body_hash.clone()),
        }) {
            let _ = self
                .event_bus
                .publish(sid, EventTopic::ArtifactUpdated, payload)
                .await;
        }
    }
}

async fn run_planning_phase(
    engine: OrchestratorEngine,
    run_id: String,
    feedback: Option<String>,
    cancel: CancellationToken,
) {
    let Ok(mut run) = engine.store.get_run(&run_id).await else {
        return;
    };
    let Ok(nodes) = engine.store.list_nodes(&run_id).await else {
        return;
    };

    let Some(mut plan_node) = nodes.into_iter().find(|n| n.id == "plan") else {
        return;
    };
    plan_node.status = NodeStatus::Running;
    plan_node.error = None;
    plan_node.updated_at = Utc::now();
    let _ = engine.store.update_node(&run_id, &plan_node).await;
    engine
        .emit_node_updated(&run_id, &run.session_id, &plan_node)
        .await;

    let run_cap = InferenceSemaphore::new(run.max_local_slots, run.max_cloud_slots);
    let pool = engine.executor.slot_pool_for_role(AgentRole::Planner);
    let permit = match engine.acquire_slots(&run_cap, pool, &cancel).await {
        Ok(p) => p,
        Err(OrchestratorError::Cancelled) => {
            mark_run_canceled(&engine, &mut run, &mut [plan_node]).await;
            return;
        }
        Err(err) => {
            fail_planning(&engine, &mut run, &mut plan_node, err.to_string()).await;
            return;
        }
    };
    engine
        .emit_node_updated(&run_id, &run.session_id, &plan_node)
        .await;

    let (prior_plan, unresolved_comments) = if let Some(ref aid) = run.plan_artifact_id {
        let doc = engine.artifacts.get_artifact(aid, None).await.ok();
        let comments = engine
            .artifacts
            .unresolved_comments_for_revision(aid, None)
            .await
            .unwrap_or_default();
        (doc.map(|d| d.content), comments)
    } else {
        (None, Vec::new())
    };

    let plan_res = engine
        .executor
        .run_planner(
            PlannerContext {
                run: run.clone(),
                prior_plan,
                feedback,
                unresolved_comments,
            },
            cancel.clone(),
        )
        .await;
    drop(permit);

    if cancel.is_cancelled() || matches!(plan_res, Err(OrchestratorError::Cancelled)) {
        mark_run_canceled(&engine, &mut run, &mut [plan_node]).await;
        return;
    }

    let plan_out = match plan_res {
        Ok(out) => {
            engine
                .emit_node_updated(&run_id, &run.session_id, &plan_node)
                .await;
            out
        }
        Err(err) => {
            fail_planning(&engine, &mut run, &mut plan_node, err.to_string()).await;
            return;
        }
    };

    let art_status = if run.auto_approve_plan {
        ArtifactStatus::Approved
    } else {
        ArtifactStatus::PendingReview
    };

    let art_doc_res = if let Some(ref aid) = run.plan_artifact_id {
        engine
            .artifacts
            .add_version(
                aid,
                &plan_out.markdown,
                Some(&plan_out.title),
                Some(art_status),
            )
            .await
    } else {
        engine
            .artifacts
            .create_artifact(CreateArtifactRequest {
                session_id: run.session_id.clone(),
                run_id: Some(run.id.clone()),
                node_id: Some("plan".to_owned()),
                kind: ArtifactKind::Plan,
                title: plan_out.title.clone(),
                content: plan_out.markdown.clone(),
                status: art_status,
            })
            .await
    };

    let art_doc = match art_doc_res {
        Ok(doc) => doc,
        Err(err) => {
            fail_planning(&engine, &mut run, &mut plan_node, err.to_string()).await;
            return;
        }
    };

    let is_first_artifact = run.plan_artifact_id.is_none();
    run.plan_artifact_id = Some(art_doc.artifact_id.clone());
    if is_first_artifact {
        engine.emit_artifact_created(&art_doc).await;
    } else {
        engine.emit_artifact_updated(&art_doc).await;
    }

    if !plan_node.artifact_ids.contains(&art_doc.artifact_id) {
        plan_node.artifact_ids.push(art_doc.artifact_id.clone());
    }
    if run.auto_approve_plan {
        plan_node.status = NodeStatus::Completed;
        plan_node.output_summary = Some("Plan created and auto-approved".to_owned());
    } else {
        plan_node.status = NodeStatus::WaitingApproval;
        plan_node.output_summary = Some("Awaiting plan approval".to_owned());
    }
    plan_node.updated_at = Utc::now();

    let downstream = build_downstream_nodes(&plan_out.tasks, engine.config.default_max_retries);
    let mut full_dag = Vec::with_capacity(1 + downstream.len());
    full_dag.push(plan_node.clone());
    full_dag.extend(downstream);

    if let Err(err) = engine.store.replace_nodes(&run_id, full_dag.clone()).await {
        fail_planning(&engine, &mut run, &mut plan_node, err.to_string()).await;
        return;
    }

    run.status = if run.auto_approve_plan {
        RunStatus::Running
    } else {
        RunStatus::WaitingApproval
    };
    run.updated_at = Utc::now();
    let _ = engine.store.update_run(&run).await;

    for n in &full_dag {
        engine.emit_node_updated(&run_id, &run.session_id, n).await;
    }
    engine.emit_run_updated(&run).await;

    if run.auto_approve_plan {
        drive_dag(engine, run_id, cancel).await;
    }
}

fn build_downstream_nodes(tasks: &[PlannedTask], default_max_retries: u32) -> Vec<TaskNode> {
    tasks
        .iter()
        .enumerate()
        .map(|(idx, t)| {
            let clean_id = if t.id.trim().is_empty() || t.id.trim() == "plan" {
                format!("task_{}", idx + 1)
            } else {
                t.id.trim().to_owned()
            };
            let deps = if t.deps.is_empty() {
                vec!["plan".to_owned()]
            } else {
                t.deps.clone()
            };
            TaskNode::new(
                clean_id,
                t.title.clone(),
                t.description.clone(),
                t.role,
                deps,
                default_max_retries,
            )
        })
        .collect()
}

enum NodeOutcome {
    Completed {
        node_id: String,
        summary: String,
        artifact_ids: Vec<String>,
        worktree_branch: Option<String>,
    },
    Failed {
        node_id: String,
        error: String,
        retryable: bool,
        lease: Option<WorktreeLease>,
    },
    Canceled {
        node_id: String,
        lease: Option<WorktreeLease>,
    },
}

async fn drive_dag(engine: OrchestratorEngine, run_id: String, cancel: CancellationToken) {
    let Ok(mut run) = engine.store.get_run(&run_id).await else {
        return;
    };
    let Ok(mut nodes) = engine.store.list_nodes(&run_id).await else {
        return;
    };

    let run_cap = Arc::new(InferenceSemaphore::new(
        run.max_local_slots,
        run.max_cloud_slots,
    ));
    let is_git = WorktreeCoordinator::is_git_repo_with_head(&run.workspace).await;
    let coder_count = nodes
        .iter()
        .filter(|n| n.role == AgentRole::Coder && n.status != NodeStatus::Completed)
        .count();
    let use_worktrees = is_git && coder_count > 1;

    let mut join_set: JoinSet<NodeOutcome> = JoinSet::new();
    let mut in_flight = HashMap::<String, Option<WorktreeLease>>::new();
    let mut held_leases: HashMap<String, WorktreeLease> = HashMap::new();
    let mut debugger_notes: HashMap<String, String> = HashMap::new();

    loop {
        if cancel.is_cancelled() {
            join_set.abort_all();
            while let Some(res) = join_set.join_next().await {
                if let Ok(
                    NodeOutcome::Failed { lease: Some(l), .. }
                    | NodeOutcome::Canceled { lease: Some(l), .. },
                ) = res
                {
                    engine.worktrees.cleanup_worktree(&l, true).await;
                }
            }
            for (_, lease) in held_leases.drain() {
                engine.worktrees.cleanup_worktree(&lease, true).await;
            }
            mark_run_canceled(&engine, &mut run, &mut nodes).await;
            return;
        }

        let ready_ids = ready_nodes(&nodes);
        for node_id in ready_ids {
            if in_flight.contains_key(&node_id) {
                continue;
            }
            let Some(node_idx) = nodes.iter().position(|n| n.id == node_id) else {
                continue;
            };
            let existing_lease = held_leases.remove(&node_id);
            let node_snapshot = nodes[node_idx].clone();
            let debugger_note = debugger_notes.remove(&node_id);

            let lease = if node_snapshot.role == AgentRole::Coder && use_worktrees {
                if let Some(l) = existing_lease {
                    Some(l)
                } else {
                    match engine
                        .worktrees
                        .create_scratch_worktree(&engine.paths, &run.workspace, &run.id, &node_id)
                        .await
                    {
                        Ok(l) => Some(l),
                        Err(err) => {
                            let msg = err.to_string();
                            nodes[node_idx].status = NodeStatus::Failed;
                            nodes[node_idx].error = Some(msg.clone());
                            nodes[node_idx].updated_at = Utc::now();
                            let _ = engine.store.update_node(&run_id, &nodes[node_idx]).await;
                            engine
                                .emit_node_updated(&run_id, &run.session_id, &nodes[node_idx])
                                .await;
                            fail_run(
                                &engine,
                                &mut run,
                                &mut nodes,
                                msg,
                                &mut join_set,
                                &mut held_leases,
                            )
                            .await;
                            return;
                        }
                    }
                }
            } else {
                if let Some(l) = existing_lease {
                    engine.worktrees.cleanup_worktree(&l, true).await;
                }
                None
            };

            nodes[node_idx].status = NodeStatus::Running;
            nodes[node_idx].error = None;
            nodes[node_idx].worktree_branch = lease.as_ref().map(|l| l.branch.clone());
            nodes[node_idx].updated_at = Utc::now();
            let _ = engine.store.update_node(&run_id, &nodes[node_idx]).await;
            engine
                .emit_node_updated(&run_id, &run.session_id, &nodes[node_idx])
                .await;

            in_flight.insert(node_id.clone(), lease.clone());
            let eng = engine.clone();
            let r_snap = run.clone();
            let n_snap = nodes[node_idx].clone();
            let rc = Arc::clone(&run_cap);
            let tok = cancel.clone();

            join_set.spawn(async move {
                execute_single_node(eng, rc, r_snap, n_snap, lease, debugger_note, tok).await
            });
        }

        if join_set.is_empty() {
            break;
        }

        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                continue;
            }
            Some(res) = join_set.join_next() => {
                let outcome = match res {
                    Ok(out) => out,
                    Err(join_err) => {
                        fail_run(
                            &engine,
                            &mut run,
                            &mut nodes,
                            format!("orchestrator worker panicked: {join_err}"),
                            &mut join_set,
                            &mut held_leases,
                        )
                        .await;
                        return;
                    }
                };

                match outcome {
                    NodeOutcome::Completed {
                        node_id,
                        summary,
                        artifact_ids,
                        worktree_branch,
                    } => {
                        in_flight.remove(&node_id);
                        if let Some(node) = nodes.iter_mut().find(|n| n.id == node_id) {
                            node.status = NodeStatus::Completed;
                            node.output_summary = Some(summary);
                            node.error = None;
                            node.worktree_branch = worktree_branch;
                            for aid in artifact_ids {
                                if !node.artifact_ids.contains(&aid) {
                                    node.artifact_ids.push(aid);
                                }
                            }
                            node.updated_at = Utc::now();
                            let _ = engine.store.update_node(&run_id, node).await;
                            engine.emit_node_updated(&run_id, &run.session_id, node).await;
                        }
                    }
                    NodeOutcome::Canceled { node_id, lease } => {
                        in_flight.remove(&node_id);
                        if let Some(l) = lease {
                            engine.worktrees.cleanup_worktree(&l, true).await;
                        }
                        cancel.cancel();
                    }
                    NodeOutcome::Failed {
                        node_id,
                        error,
                        retryable,
                        lease,
                    } => {
                        in_flight.remove(&node_id);
                        let Some(idx) = nodes.iter().position(|n| n.id == node_id) else {
                            if let Some(l) = lease {
                                engine.worktrees.cleanup_worktree(&l, true).await;
                            }
                            continue;
                        };

                        let can_debug = retryable
                            && nodes[idx].role == AgentRole::Coder
                            && nodes[idx].retry_count < nodes[idx].max_retries;

                        if can_debug {
                            nodes[idx].retry_count += 1;
                            let attempt = nodes[idx].retry_count;
                            nodes[idx].status = NodeStatus::Pending;
                            nodes[idx].error = Some(error.clone());
                            nodes[idx].updated_at = Utc::now();
                            let _ = engine.store.update_node(&run_id, &nodes[idx]).await;
                            engine
                                .emit_node_updated(&run_id, &run.session_id, &nodes[idx])
                                .await;

                            let debug_id = format!("debug_{}_{}", node_id, attempt);
                            let mut debug_node = TaskNode::new(
                                debug_id.clone(),
                                format!("Debug '{}'", nodes[idx].title),
                                format!("Diagnose and repair failure: {error}"),
                                AgentRole::Debugger,
                                nodes[idx].deps.clone(),
                                0,
                            );
                            debug_node.status = NodeStatus::Running;
                            debug_node.worktree_branch = lease.as_ref().map(|l| l.branch.clone());
                            let _ = engine.store.insert_node(&run_id, &debug_node).await;
                            engine
                                .emit_node_updated(&run_id, &run.session_id, &debug_node)
                                .await;

                            let effective_ws = lease
                                .as_ref()
                                .map_or_else(|| run.workspace.clone(), |l| l.worktree_path.clone());
                            let dbg_pool = engine.executor.slot_pool_for_role(AgentRole::Debugger);
                            let dbg_res = match engine.acquire_slots(&run_cap, dbg_pool, &cancel).await {
                                Ok(permit) => {
                                    engine
                                        .emit_node_updated(&run_id, &run.session_id, &debug_node)
                                        .await;
                                    let res = engine
                                        .executor
                                        .run_debugger(
                                            DebuggerContext {
                                                run: run.clone(),
                                                failed_node: nodes[idx].clone(),
                                                effective_workspace: effective_ws,
                                                failure_error: error.clone(),
                                            },
                                            cancel.clone(),
                                        )
                                        .await;
                                    drop(permit);
                                    res
                                }
                                Err(err) => Err(err),
                            };

                            match dbg_res {
                                Ok(dbg_out) => {
                                    debug_node.status = NodeStatus::Completed;
                                    debug_node.output_summary = Some(dbg_out.summary.clone());
                                    debug_node.updated_at = Utc::now();
                                    let _ = engine.store.update_node(&run_id, &debug_node).await;
                                    engine
                                        .emit_node_updated(&run_id, &run.session_id, &debug_node)
                                        .await;
                                    nodes.push(debug_node);

                                    if let Some(l) = lease {
                                        held_leases.insert(node_id.clone(), l);
                                    }
                                    debugger_notes.insert(node_id.clone(), dbg_out.summary);

                                    nodes[idx].status = NodeStatus::Ready;
                                    nodes[idx].updated_at = Utc::now();
                                    let _ = engine.store.update_node(&run_id, &nodes[idx]).await;
                                    engine
                                        .emit_node_updated(&run_id, &run.session_id, &nodes[idx])
                                        .await;
                                }
                                Err(OrchestratorError::Cancelled) => {
                                    if let Some(l) = lease {
                                        engine.worktrees.cleanup_worktree(&l, true).await;
                                    }
                                    debug_node.status = NodeStatus::Canceled;
                                    debug_node.updated_at = Utc::now();
                                    let _ = engine.store.update_node(&run_id, &debug_node).await;
                                    engine
                                        .emit_node_updated(&run_id, &run.session_id, &debug_node)
                                        .await;
                                    nodes.push(debug_node);
                                    cancel.cancel();
                                }
                                Err(dbg_err) => {
                                    if let Some(l) = lease {
                                        engine.worktrees.cleanup_worktree(&l, true).await;
                                    }
                                    let combined = format!("{error}; debugger failed: {dbg_err}");
                                    debug_node.status = NodeStatus::Failed;
                                    debug_node.error = Some(dbg_err.to_string());
                                    debug_node.updated_at = Utc::now();
                                    let _ = engine.store.update_node(&run_id, &debug_node).await;
                                    engine
                                        .emit_node_updated(&run_id, &run.session_id, &debug_node)
                                        .await;
                                    nodes.push(debug_node);

                                    nodes[idx].status = NodeStatus::Failed;
                                    nodes[idx].error = Some(combined.clone());
                                    nodes[idx].updated_at = Utc::now();
                                    let _ = engine.store.update_node(&run_id, &nodes[idx]).await;
                                    engine
                                        .emit_node_updated(&run_id, &run.session_id, &nodes[idx])
                                        .await;
                                    fail_run(&engine, &mut run, &mut nodes, combined, &mut join_set, &mut held_leases).await;
                                    return;
                                }
                            }
                        } else {
                            if let Some(l) = lease {
                                engine.worktrees.cleanup_worktree(&l, true).await;
                            }
                            nodes[idx].status = NodeStatus::Failed;
                            nodes[idx].error = Some(error.clone());
                            nodes[idx].updated_at = Utc::now();
                            let _ = engine.store.update_node(&run_id, &nodes[idx]).await;
                            engine
                                .emit_node_updated(&run_id, &run.session_id, &nodes[idx])
                                .await;
                            fail_run(&engine, &mut run, &mut nodes, error, &mut join_set, &mut held_leases).await;
                            return;
                        }
                    }
                }
            }
        }
    }

    for (_, lease) in held_leases.drain() {
        engine.worktrees.cleanup_worktree(&lease, true).await;
    }

    let all_done = nodes.iter().all(|n| n.status == NodeStatus::Completed);
    if all_done {
        run.status = RunStatus::Completed;
        run.error = None;
    } else if nodes.iter().any(|n| n.status == NodeStatus::Failed) {
        run.status = RunStatus::Failed;
        if run.error.is_none() {
            run.error = nodes.iter().find_map(|n| n.error.clone());
        }
    } else {
        run.status = RunStatus::Failed;
        run.error = Some("DAG stalled with unsatisfied dependencies".to_owned());
    }
    run.updated_at = Utc::now();
    let _ = engine.store.update_run(&run).await;
    engine.emit_run_updated(&run).await;
}

async fn execute_single_node(
    engine: OrchestratorEngine,
    run_cap: Arc<InferenceSemaphore>,
    run: OrchestrationRun,
    node: TaskNode,
    lease: Option<WorktreeLease>,
    debugger_note: Option<String>,
    cancel: CancellationToken,
) -> NodeOutcome {
    let pool = engine.executor.slot_pool_for_role(node.role);
    let permit = match engine.acquire_slots(&run_cap, pool, &cancel).await {
        Ok(p) => p,
        Err(OrchestratorError::Cancelled) => {
            return NodeOutcome::Canceled {
                node_id: node.id,
                lease,
            };
        }
        Err(err) => {
            return NodeOutcome::Failed {
                node_id: node.id,
                error: err.to_string(),
                retryable: false,
                lease,
            };
        }
    };
    engine
        .emit_node_updated(&run.id, &run.session_id, &node)
        .await;

    let effective_workspace = lease
        .as_ref()
        .map_or_else(|| run.workspace.clone(), |l| l.worktree_path.clone());
    let ctx = NodeExecContext {
        run: run.clone(),
        node: node.clone(),
        effective_workspace,
        debugger_note,
    };

    match node.role {
        AgentRole::Coder | AgentRole::Debugger | AgentRole::Planner => {
            match engine.executor.run_coder(ctx, cancel.clone()).await {
                Ok(out) => {
                    drop(permit);
                    engine
                        .emit_node_updated(&run.id, &run.session_id, &node)
                        .await;
                    let mut summary = out.summary;
                    let mut final_branch = lease.as_ref().map(|l| l.branch.clone());
                    if let Some(ref l) = lease {
                        let msg = format!("axvel(orch): {} ({})", node.title, node.id);
                        match engine
                            .worktrees
                            .commit_and_merge(&run.workspace, l, &msg)
                            .await
                        {
                            Ok(MergeOutcome::Merged { branch }) => {
                                summary = format!("{summary} [merged {branch}]");
                                final_branch = Some(branch);
                            }
                            Ok(MergeOutcome::NoChanges) => {
                                final_branch = None;
                            }
                            Err(err) => {
                                return NodeOutcome::Failed {
                                    node_id: node.id,
                                    error: err.to_string(),
                                    retryable: false,
                                    lease: None,
                                };
                            }
                        }
                    }
                    NodeOutcome::Completed {
                        node_id: node.id,
                        summary,
                        artifact_ids: Vec::new(),
                        worktree_branch: final_branch,
                    }
                }
                Err(OrchestratorError::Cancelled) => {
                    drop(permit);
                    engine
                        .emit_node_updated(&run.id, &run.session_id, &node)
                        .await;
                    NodeOutcome::Canceled {
                        node_id: node.id,
                        lease,
                    }
                }
                Err(err) => {
                    drop(permit);
                    engine
                        .emit_node_updated(&run.id, &run.session_id, &node)
                        .await;
                    NodeOutcome::Failed {
                        node_id: node.id,
                        error: err.to_string(),
                        retryable: true,
                        lease,
                    }
                }
            }
        }
        AgentRole::Reviewer => match engine.executor.run_reviewer(ctx, cancel.clone()).await {
            Ok(review) => {
                drop(permit);
                engine
                    .emit_node_updated(&run.id, &run.session_id, &node)
                    .await;
                let art_status = if review.passed {
                    ArtifactStatus::Approved
                } else {
                    ArtifactStatus::ChangesRequested
                };
                let mut artifact_ids = Vec::new();
                match engine
                    .artifacts
                    .create_artifact(CreateArtifactRequest {
                        session_id: run.session_id.clone(),
                        run_id: Some(run.id.clone()),
                        node_id: Some(node.id.clone()),
                        kind: ArtifactKind::ReviewReport,
                        title: review.title,
                        content: review.markdown,
                        status: art_status,
                    })
                    .await
                {
                    Ok(doc) => {
                        engine.emit_artifact_created(&doc).await;
                        artifact_ids.push(doc.artifact_id);
                    }
                    Err(err) => {
                        warn!(run_id = %run.id, node_id = %node.id, error = %err, "failed to persist review_report artifact");
                    }
                }
                NodeOutcome::Completed {
                    node_id: node.id,
                    summary: review.summary,
                    artifact_ids,
                    worktree_branch: None,
                }
            }
            Err(OrchestratorError::Cancelled) => {
                drop(permit);
                engine
                    .emit_node_updated(&run.id, &run.session_id, &node)
                    .await;
                NodeOutcome::Canceled {
                    node_id: node.id,
                    lease,
                }
            }
            Err(err) => {
                drop(permit);
                engine
                    .emit_node_updated(&run.id, &run.session_id, &node)
                    .await;
                NodeOutcome::Failed {
                    node_id: node.id,
                    error: err.to_string(),
                    retryable: false,
                    lease,
                }
            }
        },
    }
}

async fn fail_planning(
    engine: &OrchestratorEngine,
    run: &mut OrchestrationRun,
    plan_node: &mut TaskNode,
    error: String,
) {
    let now = Utc::now();
    plan_node.status = NodeStatus::Failed;
    plan_node.error = Some(error.clone());
    plan_node.updated_at = now;
    let _ = engine.store.update_node(&run.id, plan_node).await;
    engine
        .emit_node_updated(&run.id, &run.session_id, plan_node)
        .await;

    run.status = RunStatus::Failed;
    run.error = Some(error);
    run.updated_at = now;
    let _ = engine.store.update_run(run).await;
    engine.emit_run_updated(run).await;
}

async fn fail_run(
    engine: &OrchestratorEngine,
    run: &mut OrchestrationRun,
    nodes: &mut [TaskNode],
    error: String,
    join_set: &mut JoinSet<NodeOutcome>,
    held_leases: &mut HashMap<String, WorktreeLease>,
) {
    join_set.abort_all();
    while let Some(res) = join_set.join_next().await {
        if let Ok(
            NodeOutcome::Failed { lease: Some(l), .. }
            | NodeOutcome::Canceled { lease: Some(l), .. },
        ) = res
        {
            engine.worktrees.cleanup_worktree(&l, true).await;
        }
    }
    for (_, lease) in held_leases.drain() {
        engine.worktrees.cleanup_worktree(&lease, true).await;
    }

    let now = Utc::now();
    for node in nodes.iter_mut() {
        if node.status == NodeStatus::Running {
            node.status = NodeStatus::Canceled;
            node.updated_at = now;
            let _ = engine.store.update_node(&run.id, node).await;
            engine
                .emit_node_updated(&run.id, &run.session_id, node)
                .await;
        }
    }
    run.status = RunStatus::Failed;
    run.error = Some(error);
    run.updated_at = now;
    let _ = engine.store.update_run(run).await;
    engine.emit_run_updated(run).await;
}

async fn mark_run_canceled(
    engine: &OrchestratorEngine,
    run: &mut OrchestrationRun,
    nodes: &mut [TaskNode],
) {
    let now = Utc::now();
    for node in nodes.iter_mut() {
        if !matches!(node.status, NodeStatus::Completed | NodeStatus::Canceled) {
            node.status = NodeStatus::Canceled;
            node.updated_at = now;
            let _ = engine.store.update_node(&run.id, node).await;
            engine
                .emit_node_updated(&run.id, &run.session_id, node)
                .await;
        }
    }
    run.status = RunStatus::Canceled;
    run.updated_at = now;
    let _ = engine.store.update_run(run).await;
    engine.emit_run_updated(run).await;
}
