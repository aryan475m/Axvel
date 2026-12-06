//! SQLite persistence for orchestration runs and Task DAG nodes with crash recovery.

use std::path::PathBuf;

use axvel_core::rusqlite::{self, OptionalExtension, params};
use axvel_core::{CoreError, Store};
use chrono::{DateTime, Utc};

use crate::dag::validate_dag;
use crate::error::OrchestratorError;
use crate::model::{AgentRole, NodeStatus, OrchestrationRun, RunStatus, TaskNode};

const ORCHESTRATOR_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS orchestrator_runs (
    id                TEXT PRIMARY KEY,
    session_id        TEXT NOT NULL,
    workspace         TEXT NOT NULL,
    goal              TEXT NOT NULL,
    status            TEXT NOT NULL,
    auto_approve_plan INTEGER NOT NULL DEFAULT 0,
    max_local_slots   INTEGER NOT NULL DEFAULT 1,
    max_cloud_slots   INTEGER NOT NULL DEFAULT 3,
    plan_artifact_id  TEXT,
    error             TEXT,
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_orchestrator_runs_session
    ON orchestrator_runs(session_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS orchestrator_nodes (
    run_id          TEXT NOT NULL REFERENCES orchestrator_runs(id) ON DELETE CASCADE,
    id              TEXT NOT NULL,
    ordinal         INTEGER NOT NULL DEFAULT 0,
    title           TEXT NOT NULL,
    description     TEXT NOT NULL,
    role            TEXT NOT NULL,
    deps_json       TEXT NOT NULL,
    status          TEXT NOT NULL,
    worktree_branch TEXT,
    artifacts_json  TEXT NOT NULL,
    retry_count     INTEGER NOT NULL DEFAULT 0,
    max_retries     INTEGER NOT NULL DEFAULT 2,
    output_summary  TEXT,
    error           TEXT,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL,
    PRIMARY KEY (run_id, id)
);
CREATE INDEX IF NOT EXISTS idx_orchestrator_nodes_run_ordinal
    ON orchestrator_nodes(run_id, ordinal ASC);
"#;

/// Persistent SQLite store for orchestration runs and Task DAG nodes.
#[derive(Clone)]
pub struct OrchestratorStore {
    store: Store,
}

impl OrchestratorStore {
    /// Initialize orchestrator tables on `store`.
    pub async fn new(store: Store) -> Result<Self, OrchestratorError> {
        store
            .with_connection(|conn| {
                conn.execute_batch(ORCHESTRATOR_SCHEMA_SQL)?;
                Ok(())
            })
            .await?;
        Ok(Self { store })
    }

    /// On daemon startup, transition any orphaned `running` nodes (and active `running`/`planning`
    /// runs) from a prior crash into `interrupted` so they remain inspectable and retryable.
    pub async fn recover_interrupted(&self) -> Result<usize, OrchestratorError> {
        let now_str = Utc::now().to_rfc3339();
        let recovered = self
            .store
            .with_connection(move |conn| {
                let tx = conn.transaction()?;
                let nodes_updated = tx.execute(
                    "UPDATE orchestrator_nodes
                     SET status = 'interrupted',
                         error = COALESCE(error, 'Interrupted by daemon restart'),
                         updated_at = ?1
                     WHERE status = 'running'",
                    params![now_str],
                )?;
                let runs_updated = tx.execute(
                    "UPDATE orchestrator_runs
                     SET status = 'interrupted',
                         error = COALESCE(error, 'Interrupted by daemon restart'),
                         updated_at = ?1
                     WHERE status IN ('running', 'planning')",
                    params![now_str],
                )?;
                tx.commit()?;
                Ok(nodes_updated.max(runs_updated))
            })
            .await?;
        Ok(recovered)
    }

    /// Persist a new [`OrchestrationRun`] along with its initial validated DAG nodes.
    pub async fn create_run(
        &self,
        run: OrchestrationRun,
        nodes: Vec<TaskNode>,
    ) -> Result<(), OrchestratorError> {
        validate_dag(&nodes)?;
        self.store
            .with_connection(move |conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO orchestrator_runs
                        (id, session_id, workspace, goal, status, auto_approve_plan, max_local_slots, max_cloud_slots, plan_artifact_id, error, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        run.id,
                        run.session_id,
                        run.workspace.to_string_lossy().into_owned(),
                        run.goal,
                        run.status.as_str(),
                        i64::from(run.auto_approve_plan),
                        i64::try_from(run.max_local_slots).unwrap_or(1),
                        i64::try_from(run.max_cloud_slots).unwrap_or(3),
                        run.plan_artifact_id,
                        run.error,
                        run.created_at.to_rfc3339(),
                        run.updated_at.to_rfc3339(),
                    ],
                )?;

                for (idx, node) in nodes.iter().enumerate() {
                    insert_node_stmt(&tx, &run.id, idx, node)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Persist updated metadata/status for an existing [`OrchestrationRun`].
    pub async fn update_run(&self, run: &OrchestrationRun) -> Result<(), OrchestratorError> {
        let r = run.clone();
        self.store
            .with_connection(move |conn| {
                let changed = conn.execute(
                    "UPDATE orchestrator_runs
                     SET status = ?2,
                         plan_artifact_id = ?3,
                         error = ?4,
                         updated_at = ?5
                     WHERE id = ?1",
                    params![
                        r.id,
                        r.status.as_str(),
                        r.plan_artifact_id,
                        r.error,
                        r.updated_at.to_rfc3339(),
                    ],
                )?;
                if changed == 0 {
                    return Err(CoreError::NotFound(format!("orchestrator run {}", r.id)));
                }
                Ok(())
            })
            .await
            .map_err(map_not_found)?;
        Ok(())
    }

    /// Fetch an [`OrchestrationRun`] by ID.
    pub async fn get_run(&self, run_id: &str) -> Result<OrchestrationRun, OrchestratorError> {
        let rid = run_id.to_owned();
        let raw = self
            .store
            .with_connection(move |conn| {
                let row = conn
                    .query_row(
                        "SELECT id, session_id, workspace, goal, status, auto_approve_plan, max_local_slots, max_cloud_slots, plan_artifact_id, error, created_at, updated_at
                         FROM orchestrator_runs WHERE id = ?1",
                        params![rid],
                        row_to_run,
                    )
                    .optional()?;
                row.ok_or_else(|| CoreError::NotFound(format!("orchestrator run {rid}")))
            })
            .await
            .map_err(map_not_found)?;
        raw_to_run(raw)
    }

    /// List persisted runs ordered newest-first, optionally filtered by `session_id`.
    pub async fn list_runs(
        &self,
        session_id: Option<&str>,
    ) -> Result<Vec<OrchestrationRun>, OrchestratorError> {
        let sid = session_id.map(str::to_owned);
        let rows = self
            .store
            .with_connection(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT id, session_id, workspace, goal, status, auto_approve_plan, max_local_slots, max_cloud_slots, plan_artifact_id, error, created_at, updated_at
                     FROM orchestrator_runs
                     WHERE (?1 IS NULL OR session_id = ?1)
                     ORDER BY updated_at DESC, id DESC",
                )?;
                let out = stmt
                    .query_map(params![sid], row_to_run)?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(out)
            })
            .await?;

        rows.into_iter().map(raw_to_run).collect()
    }

    /// Replace the full node DAG for `run_id` after validating it contains no cycles or unknown deps.
    pub async fn replace_nodes(
        &self,
        run_id: &str,
        nodes: Vec<TaskNode>,
    ) -> Result<(), OrchestratorError> {
        validate_dag(&nodes)?;
        let rid = run_id.to_owned();
        self.store
            .with_connection(move |conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "DELETE FROM orchestrator_nodes WHERE run_id = ?1",
                    params![rid],
                )?;
                for (idx, node) in nodes.iter().enumerate() {
                    insert_node_stmt(&tx, &rid, idx, node)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Insert a new node (for example a dynamically spawned `Debugger` node) into an existing run.
    pub async fn insert_node(
        &self,
        run_id: &str,
        node: &TaskNode,
    ) -> Result<(), OrchestratorError> {
        let rid = run_id.to_owned();
        let n = node.clone();
        self.store
            .with_connection(move |conn| {
                let next_ord: i64 = conn.query_row(
                    "SELECT COALESCE(MAX(ordinal), -1) + 1 FROM orchestrator_nodes WHERE run_id = ?1",
                    params![rid],
                    |row| row.get(0),
                )?;
                let ord = usize::try_from(next_ord.max(0)).unwrap_or(0);
                insert_node_stmt(conn, &rid, ord, &n)
            })
            .await?;
        Ok(())
    }

    /// Update state fields of an existing [`TaskNode`].
    pub async fn update_node(
        &self,
        run_id: &str,
        node: &TaskNode,
    ) -> Result<(), OrchestratorError> {
        let rid = run_id.to_owned();
        let n = node.clone();
        let deps_json = serde_json::to_string(&n.deps)?;
        let artifacts_json = serde_json::to_string(&n.artifact_ids)?;
        self.store
            .with_connection(move |conn| {
                let changed = conn.execute(
                    "UPDATE orchestrator_nodes
                     SET title = ?3,
                         description = ?4,
                         role = ?5,
                         deps_json = ?6,
                         status = ?7,
                         worktree_branch = ?8,
                         artifacts_json = ?9,
                         retry_count = ?10,
                         max_retries = ?11,
                         output_summary = ?12,
                         error = ?13,
                         updated_at = ?14
                     WHERE run_id = ?1 AND id = ?2",
                    params![
                        rid,
                        n.id,
                        n.title,
                        n.description,
                        n.role.as_str(),
                        deps_json,
                        n.status.as_str(),
                        n.worktree_branch,
                        artifacts_json,
                        n.retry_count,
                        n.max_retries,
                        n.output_summary,
                        n.error,
                        n.updated_at.to_rfc3339(),
                    ],
                )?;
                if changed == 0 {
                    return Err(CoreError::NotFound(format!(
                        "orchestrator node {rid}/{}",
                        n.id
                    )));
                }
                Ok(())
            })
            .await
            .map_err(map_not_found)?;
        Ok(())
    }

    /// List all nodes for `run_id` ordered by insertion ordinal.
    pub async fn list_nodes(&self, run_id: &str) -> Result<Vec<TaskNode>, OrchestratorError> {
        let rid = run_id.to_owned();
        let rows = self
            .store
            .with_connection(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT id, title, description, role, deps_json, status, worktree_branch, artifacts_json, retry_count, max_retries, output_summary, error, created_at, updated_at
                     FROM orchestrator_nodes
                     WHERE run_id = ?1
                     ORDER BY ordinal ASC, created_at ASC",
                )?;
                let out = stmt
                    .query_map(params![rid], row_to_node)?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(out)
            })
            .await?;

        rows.into_iter().map(raw_to_node).collect()
    }
}

fn insert_node_stmt(
    conn: &rusqlite::Connection,
    run_id: &str,
    ordinal: usize,
    node: &TaskNode,
) -> Result<(), CoreError> {
    let deps_json = serde_json::to_string(&node.deps)?;
    let artifacts_json = serde_json::to_string(&node.artifact_ids)?;
    let ord_i64 = i64::try_from(ordinal).unwrap_or(i64::MAX);
    conn.execute(
        "INSERT INTO orchestrator_nodes
            (run_id, id, ordinal, title, description, role, deps_json, status, worktree_branch, artifacts_json, retry_count, max_retries, output_summary, error, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            run_id,
            node.id,
            ord_i64,
            node.title,
            node.description,
            node.role.as_str(),
            deps_json,
            node.status.as_str(),
            node.worktree_branch,
            artifacts_json,
            node.retry_count,
            node.max_retries,
            node.output_summary,
            node.error,
            node.created_at.to_rfc3339(),
            node.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

struct RawRunRow {
    id: String,
    session_id: String,
    workspace: String,
    goal: String,
    status: String,
    auto_approve_plan: i64,
    max_local_slots: i64,
    max_cloud_slots: i64,
    plan_artifact_id: Option<String>,
    error: Option<String>,
    created_at: String,
    updated_at: String,
}

struct RawNodeRow {
    id: String,
    title: String,
    description: String,
    role: String,
    deps_json: String,
    status: String,
    worktree_branch: Option<String>,
    artifacts_json: String,
    retry_count: u32,
    max_retries: u32,
    output_summary: Option<String>,
    error: Option<String>,
    created_at: String,
    updated_at: String,
}

fn row_to_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawRunRow> {
    Ok(RawRunRow {
        id: row.get(0)?,
        session_id: row.get(1)?,
        workspace: row.get(2)?,
        goal: row.get(3)?,
        status: row.get(4)?,
        auto_approve_plan: row.get(5)?,
        max_local_slots: row.get(6)?,
        max_cloud_slots: row.get(7)?,
        plan_artifact_id: row.get(8)?,
        error: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn row_to_node(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawNodeRow> {
    Ok(RawNodeRow {
        id: row.get(0)?,
        title: row.get(1)?,
        description: row.get(2)?,
        role: row.get(3)?,
        deps_json: row.get(4)?,
        status: row.get(5)?,
        worktree_branch: row.get(6)?,
        artifacts_json: row.get(7)?,
        retry_count: row.get(8)?,
        max_retries: row.get(9)?,
        output_summary: row.get(10)?,
        error: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

fn raw_to_run(raw: RawRunRow) -> Result<OrchestrationRun, OrchestratorError> {
    Ok(OrchestrationRun {
        id: raw.id,
        session_id: raw.session_id,
        workspace: PathBuf::from(raw.workspace),
        goal: raw.goal,
        status: RunStatus::parse(&raw.status)?,
        auto_approve_plan: raw.auto_approve_plan != 0,
        max_local_slots: usize::try_from(raw.max_local_slots.max(1)).unwrap_or(1),
        max_cloud_slots: usize::try_from(raw.max_cloud_slots.max(1)).unwrap_or(3),
        plan_artifact_id: raw.plan_artifact_id,
        error: raw.error,
        created_at: parse_ts(&raw.created_at)?,
        updated_at: parse_ts(&raw.updated_at)?,
    })
}

fn raw_to_node(raw: RawNodeRow) -> Result<TaskNode, OrchestratorError> {
    let deps: Vec<String> = serde_json::from_str(&raw.deps_json)?;
    let artifact_ids: Vec<String> = serde_json::from_str(&raw.artifacts_json)?;
    Ok(TaskNode {
        id: raw.id,
        title: raw.title,
        description: raw.description,
        role: AgentRole::parse(&raw.role)?,
        deps,
        status: NodeStatus::parse(&raw.status)?,
        worktree_branch: raw.worktree_branch,
        artifact_ids,
        retry_count: raw.retry_count,
        max_retries: raw.max_retries,
        output_summary: raw.output_summary,
        error: raw.error,
        created_at: parse_ts(&raw.created_at)?,
        updated_at: parse_ts(&raw.updated_at)?,
    })
}

fn parse_ts(raw: &str) -> Result<DateTime<Utc>, OrchestratorError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|err| OrchestratorError::InvalidState(format!("invalid timestamp '{raw}': {err}")))
}

fn map_not_found(err: CoreError) -> OrchestratorError {
    match err {
        CoreError::NotFound(msg) => OrchestratorError::NotFound(msg),
        other => OrchestratorError::Core(other),
    }
}
