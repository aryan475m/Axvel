use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use axvel_artifacts::ArtifactStore;
use axvel_core::{AxvelPaths, BlobStore, EventBus, OrchestratorConfig, Store};
use axvel_orchestrator::{
    AgentRole, DebuggerContext, InferenceSemaphore, NodeExecContext, NodeExecOutput, NodeExecutor,
    NodeStatus, OrchestrationRun, OrchestratorEngine, OrchestratorError, OrchestratorStore,
    PlanOutput, PlannedTask, PlannerContext, ReviewOutput, RunStatus, SlotPool, StartRunRequest,
    TaskNode, WorktreeCoordinator, compute_stages, role_system_prompt, validate_dag,
};
use axvel_protocol::events::{EventTopic, OrchestratorNodeUpdatedData, OrchestratorRunUpdatedData};
use axvel_protocol::orchestrator::OrchestrationRunStatusDto;
use chrono::Utc;
use tempfile::TempDir;
use tokio::sync::{Barrier, Mutex, Notify};
use tokio_util::sync::CancellationToken;

struct ScriptedTestExecutor {
    pool: SlotPool,
    plan: Option<PlanOutput>,
    diamond_barrier: Option<Arc<Barrier>>,
    fail_once_nodes: Arc<Mutex<HashMap<String, usize>>>,
    always_fail_nodes: Vec<String>,
    hang_notify: Option<Arc<Notify>>,
    active_counter: Arc<AtomicUsize>,
    peak_counter: Arc<AtomicUsize>,
    debugger_calls: Arc<AtomicUsize>,
    coder_calls: Arc<Mutex<Vec<String>>>,
    file_writes: HashMap<String, (String, String)>,
}

impl ScriptedTestExecutor {
    fn new(pool: SlotPool) -> Self {
        Self {
            pool,
            plan: None,
            diamond_barrier: None,
            fail_once_nodes: Arc::new(Mutex::new(HashMap::new())),
            always_fail_nodes: Vec::new(),
            hang_notify: None,
            active_counter: Arc::new(AtomicUsize::new(0)),
            peak_counter: Arc::new(AtomicUsize::new(0)),
            debugger_calls: Arc::new(AtomicUsize::new(0)),
            coder_calls: Arc::new(Mutex::new(Vec::new())),
            file_writes: HashMap::new(),
        }
    }

    fn record_enter(&self) {
        let cur = self.active_counter.fetch_add(1, Ordering::SeqCst) + 1;
        let mut prev = self.peak_counter.load(Ordering::SeqCst);
        while cur > prev {
            match self.peak_counter.compare_exchange_weak(
                prev,
                cur,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break,
                Err(p) => prev = p,
            }
        }
    }

    fn record_exit(&self) {
        self.active_counter.fetch_sub(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl NodeExecutor for ScriptedTestExecutor {
    fn slot_pool_for_role(&self, _role: AgentRole) -> SlotPool {
        self.pool
    }

    async fn run_planner(
        &self,
        ctx: PlannerContext,
        _cancel: CancellationToken,
    ) -> Result<PlanOutput, OrchestratorError> {
        if let Some(ref p) = self.plan {
            return Ok(p.clone());
        }
        Ok(PlanOutput {
            title: "Default Plan".to_owned(),
            markdown: format!("# Plan\n\nGoal: {}", ctx.run.goal),
            tasks: vec![PlannedTask {
                id: "c1".to_owned(),
                title: "Implement".to_owned(),
                description: ctx.run.goal,
                role: AgentRole::Coder,
                deps: Vec::new(),
            }],
        })
    }

    async fn run_coder(
        &self,
        ctx: NodeExecContext,
        cancel: CancellationToken,
    ) -> Result<NodeExecOutput, OrchestratorError> {
        self.record_enter();
        self.coder_calls.lock().await.push(ctx.node.id.clone());

        if let Some(ref notify) = self.hang_notify {
            notify.notify_one();
            cancel.cancelled().await;
            self.record_exit();
            return Err(OrchestratorError::Cancelled);
        }

        if let Some(ref barrier) = self.diamond_barrier
            && (ctx.node.id == "b" || ctx.node.id == "c")
        {
            barrier.wait().await;
        }

        if self.always_fail_nodes.contains(&ctx.node.id) {
            self.record_exit();
            return Err(OrchestratorError::InvalidState(format!(
                "permanent failure on {}",
                ctx.node.id
            )));
        }

        {
            let mut map = self.fail_once_nodes.lock().await;
            if let Some(rem) = map.get_mut(&ctx.node.id)
                && *rem > 0
            {
                *rem -= 1;
                self.record_exit();
                return Err(OrchestratorError::InvalidState(format!(
                    "compile error in {}: expected i32",
                    ctx.node.id
                )));
            }
        }

        let mut edited_files = Vec::new();
        if let Some((rel, content)) = self.file_writes.get(&ctx.node.id) {
            let full = ctx.effective_workspace.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&full, content)?;
            edited_files.push(rel.clone());
        } else {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        self.record_exit();
        Ok(NodeExecOutput {
            summary: format!("Finished {}", ctx.node.id),
            edited_files,
        })
    }

    async fn run_reviewer(
        &self,
        ctx: NodeExecContext,
        _cancel: CancellationToken,
    ) -> Result<ReviewOutput, OrchestratorError> {
        Ok(ReviewOutput {
            title: format!("Review {}", ctx.node.id),
            markdown: "# Review\n\nSTATUS: PASS\n".to_owned(),
            passed: true,
            summary: "Review passed".to_owned(),
        })
    }

    async fn run_debugger(
        &self,
        ctx: DebuggerContext,
        _cancel: CancellationToken,
    ) -> Result<NodeExecOutput, OrchestratorError> {
        self.debugger_calls.fetch_add(1, Ordering::SeqCst);
        assert!(
            ctx.failure_error.contains("compile error"),
            "debugger must receive concrete failure output"
        );
        Ok(NodeExecOutput {
            summary: format!("Patched root cause for {}", ctx.failed_node.id),
            edited_files: Vec::new(),
        })
    }
}

async fn setup_engine_with_bus(
    tmp: &TempDir,
    executor: Arc<dyn NodeExecutor>,
    config: OrchestratorConfig,
) -> (OrchestratorEngine, EventBus) {
    let paths = AxvelPaths::from_root(tmp.path().join("axvel-home"));
    paths.ensure_dirs().expect("ensure dirs");
    let store = Store::open_in_memory().await.expect("open store");
    let blobs = BlobStore::new(paths.blobs_dir()).expect("blobs");
    let event_bus = EventBus::new(store.clone(), 2000);
    let artifacts = Arc::new(
        ArtifactStore::new(store.clone(), blobs)
            .await
            .expect("artifacts"),
    );
    let orch_store = OrchestratorStore::new(store).await.expect("orch store");
    let engine = OrchestratorEngine::new(
        orch_store,
        artifacts,
        event_bus.clone(),
        paths,
        config,
        executor,
    );
    (engine, event_bus)
}

async fn setup_engine(
    tmp: &TempDir,
    executor: Arc<dyn NodeExecutor>,
    config: OrchestratorConfig,
) -> OrchestratorEngine {
    setup_engine_with_bus(tmp, executor, config).await.0
}

async fn wait_for_run_status(
    engine: &OrchestratorEngine,
    run_id: &str,
    target: &[RunStatus],
) -> axvel_orchestrator::RunSnapshot {
    for _ in 0..200 {
        let snap = engine.get_run(run_id).await.expect("get_run");
        if target.contains(&snap.run.status) {
            return snap;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let last = engine.get_run(run_id).await.expect("get_run final");
    panic!(
        "timed out waiting for status {:?}; current status={:?}, error={:?}",
        target, last.run.status, last.run.error
    );
}

#[test]
fn dag_validation_rejects_cycles_self_deps_and_unknown_deps() {
    let cycle2 = vec![
        TaskNode::new("a", "A", "", AgentRole::Coder, vec!["b".into()], 1),
        TaskNode::new("b", "B", "", AgentRole::Coder, vec!["a".into()], 1),
    ];
    assert!(matches!(
        validate_dag(&cycle2),
        Err(OrchestratorError::InvalidGraph(_))
    ));

    let cycle3 = vec![
        TaskNode::new("a", "A", "", AgentRole::Coder, vec!["c".into()], 1),
        TaskNode::new("b", "B", "", AgentRole::Coder, vec!["a".into()], 1),
        TaskNode::new("c", "C", "", AgentRole::Coder, vec!["b".into()], 1),
    ];
    assert!(matches!(
        validate_dag(&cycle3),
        Err(OrchestratorError::InvalidGraph(_))
    ));

    let self_dep = vec![TaskNode::new(
        "a",
        "A",
        "",
        AgentRole::Coder,
        vec!["a".into()],
        1,
    )];
    assert!(matches!(
        validate_dag(&self_dep),
        Err(OrchestratorError::InvalidGraph(_))
    ));

    let unknown_dep = vec![TaskNode::new(
        "a",
        "A",
        "",
        AgentRole::Coder,
        vec!["missing".into()],
        1,
    )];
    assert!(matches!(
        validate_dag(&unknown_dep),
        Err(OrchestratorError::InvalidGraph(_))
    ));

    let diamond = vec![
        TaskNode::new("a", "A", "", AgentRole::Coder, vec![], 1),
        TaskNode::new("b", "B", "", AgentRole::Coder, vec!["a".into()], 1),
        TaskNode::new("c", "C", "", AgentRole::Coder, vec!["a".into()], 1),
        TaskNode::new(
            "d",
            "D",
            "",
            AgentRole::Reviewer,
            vec!["b".into(), "c".into()],
            1,
        ),
    ];
    let stages = compute_stages(&diamond).expect("valid diamond DAG");
    assert_eq!(stages.len(), 3);
    assert_eq!(stages[0], vec!["a".to_owned()]);
    assert_eq!(stages[1], vec!["b".to_owned(), "c".to_owned()]);
    assert_eq!(stages[2], vec!["d".to_owned()]);
}

#[tokio::test]
async fn topological_scheduler_runs_diamond_branches_concurrently() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&ws).expect("mkdir ws");

    let exec = Arc::new(ScriptedTestExecutor {
        diamond_barrier: Some(Arc::new(Barrier::new(2))),
        ..ScriptedTestExecutor::new(SlotPool::Cloud)
    });
    let engine = setup_engine(&tmp, exec.clone(), OrchestratorConfig::default()).await;

    let nodes = vec![
        TaskNode::new("a", "A", "", AgentRole::Coder, vec![], 1),
        TaskNode::new("b", "B", "", AgentRole::Coder, vec!["a".into()], 1),
        TaskNode::new("c", "C", "", AgentRole::Coder, vec!["a".into()], 1),
        TaskNode::new(
            "d",
            "D",
            "",
            AgentRole::Reviewer,
            vec!["b".into(), "c".into()],
            1,
        ),
    ];

    let snap = engine
        .start_preplanned_run(
            StartRunRequest {
                session_id: "s_diamond".to_owned(),
                workspace: ws,
                goal: "Run diamond".to_owned(),
                auto_approve_plan: true,
                max_local_slots: Some(1),
                max_cloud_slots: Some(3),
            },
            nodes,
        )
        .await
        .expect("start preplanned");

    let done = wait_for_run_status(&engine, &snap.run.id, &[RunStatus::Completed]).await;
    assert_eq!(done.run.status, RunStatus::Completed);
    assert!(done.nodes.iter().all(|n| n.status == NodeStatus::Completed));
    assert_eq!(exec.peak_counter.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn inference_semaphore_serializes_local_and_allows_concurrent_cloud_slots() {
    let sem = Arc::new(InferenceSemaphore::new(1, 3));
    let cancel = CancellationToken::new();

    // 1. Local pool strictly serialized (max_local_slots = 1).
    let local_active = Arc::new(AtomicUsize::new(0));
    let local_peak = Arc::new(AtomicUsize::new(0));
    let mut local_tasks = Vec::new();
    for _ in 0..4 {
        let s = Arc::clone(&sem);
        let c = cancel.clone();
        let act = Arc::clone(&local_active);
        let peak = Arc::clone(&local_peak);
        local_tasks.push(tokio::spawn(async move {
            let _permit = s.acquire(SlotPool::Local, &c).await.expect("acquire local");
            let cur = act.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(cur, Ordering::SeqCst);
            assert!(s.utilization().local_in_use <= 1);
            tokio::time::sleep(Duration::from_millis(25)).await;
            act.fetch_sub(1, Ordering::SeqCst);
        }));
    }
    for t in local_tasks {
        t.await.expect("local task");
    }
    assert_eq!(local_peak.load(Ordering::SeqCst), 1);
    assert_eq!(sem.utilization().local_in_use, 0);

    // 2. Cloud pool runs 3 concurrently (max_cloud_slots = 3) while 4th waits.
    let cloud_barrier = Arc::new(Barrier::new(3));
    let cloud_active = Arc::new(AtomicUsize::new(0));
    let cloud_peak = Arc::new(AtomicUsize::new(0));
    let mut cloud_tasks = Vec::new();
    for idx in 0..4 {
        let s = Arc::clone(&sem);
        let c = cancel.clone();
        let b = Arc::clone(&cloud_barrier);
        let act = Arc::clone(&cloud_active);
        let peak = Arc::clone(&cloud_peak);
        cloud_tasks.push(tokio::spawn(async move {
            let _permit = s.acquire(SlotPool::Cloud, &c).await.expect("acquire cloud");
            let cur = act.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(cur, Ordering::SeqCst);
            if idx < 3 {
                b.wait().await;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            act.fetch_sub(1, Ordering::SeqCst);
        }));
    }
    for t in cloud_tasks {
        t.await.expect("cloud task");
    }
    assert_eq!(cloud_peak.load(Ordering::SeqCst), 3);
    assert_eq!(sem.utilization().cloud_in_use, 0);
}

#[tokio::test]
async fn failure_triggers_bounded_debugger_retry_and_respects_max_retries() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&ws).expect("mkdir ws");

    // Case 1: Coder fails once, Debugger repairs, Coder succeeds on retry.
    let fail_once = Arc::new(Mutex::new(HashMap::from([("c1".to_owned(), 1_usize)])));
    let exec_recover = Arc::new(ScriptedTestExecutor {
        fail_once_nodes: fail_once,
        ..ScriptedTestExecutor::new(SlotPool::Cloud)
    });
    let engine = setup_engine(&tmp, exec_recover.clone(), OrchestratorConfig::default()).await;

    let snap = engine
        .start_preplanned_run(
            StartRunRequest {
                session_id: "s_retry_ok".to_owned(),
                workspace: ws.clone(),
                goal: "Recover via debugger".to_owned(),
                auto_approve_plan: true,
                max_local_slots: None,
                max_cloud_slots: None,
            },
            vec![
                TaskNode::new("c1", "Edit", "Edit code", AgentRole::Coder, vec![], 2),
                TaskNode::new(
                    "r1",
                    "Review",
                    "Review edit",
                    AgentRole::Reviewer,
                    vec!["c1".into()],
                    0,
                ),
            ],
        )
        .await
        .expect("start recover run");

    let done = wait_for_run_status(&engine, &snap.run.id, &[RunStatus::Completed]).await;
    assert_eq!(exec_recover.debugger_calls.load(Ordering::SeqCst), 1);
    assert!(
        done.nodes
            .iter()
            .any(|n| n.role == AgentRole::Debugger && n.status == NodeStatus::Completed)
    );
    let c1 = done.nodes.iter().find(|n| n.id == "c1").expect("c1");
    assert_eq!(c1.retry_count, 1);
    assert_eq!(c1.status, NodeStatus::Completed);

    // Case 2: Coder always fails -> stops cleanly at max_retries = 1.
    let fail_many = Arc::new(Mutex::new(HashMap::from([("c_bad".to_owned(), 99_usize)])));
    let exec_perm = Arc::new(ScriptedTestExecutor {
        fail_once_nodes: fail_many,
        ..ScriptedTestExecutor::new(SlotPool::Cloud)
    });
    let engine2 = setup_engine(&tmp, exec_perm.clone(), OrchestratorConfig::default()).await;
    let snap2 = engine2
        .start_preplanned_run(
            StartRunRequest {
                session_id: "s_retry_fail".to_owned(),
                workspace: ws,
                goal: "Exhaust retries".to_owned(),
                auto_approve_plan: true,
                max_local_slots: None,
                max_cloud_slots: None,
            },
            vec![TaskNode::new(
                "c_bad",
                "Broken Edit",
                "Always fails",
                AgentRole::Coder,
                vec![],
                1,
            )],
        )
        .await
        .expect("start fail run");

    let failed = wait_for_run_status(&engine2, &snap2.run.id, &[RunStatus::Failed]).await;
    assert_eq!(exec_perm.debugger_calls.load(Ordering::SeqCst), 1);
    let bad = failed
        .nodes
        .iter()
        .find(|n| n.id == "c_bad")
        .expect("c_bad");
    assert_eq!(bad.retry_count, 1);
    assert_eq!(bad.status, NodeStatus::Failed);
}

#[tokio::test]
async fn cancel_run_stops_in_flight_work_and_releases_semaphore_slots() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&ws).expect("mkdir ws");

    let notify = Arc::new(Notify::new());
    let exec = Arc::new(ScriptedTestExecutor {
        hang_notify: Some(Arc::clone(&notify)),
        ..ScriptedTestExecutor::new(SlotPool::Local)
    });
    let engine = setup_engine(&tmp, exec, OrchestratorConfig::default()).await;

    let snap = engine
        .start_preplanned_run(
            StartRunRequest {
                session_id: "s_cancel".to_owned(),
                workspace: ws,
                goal: "Hang until canceled".to_owned(),
                auto_approve_plan: true,
                max_local_slots: Some(1),
                max_cloud_slots: Some(3),
            },
            vec![TaskNode::new(
                "c_hang",
                "Long step",
                "Wait for cancel",
                AgentRole::Coder,
                vec![],
                0,
            )],
        )
        .await
        .expect("start hang run");

    notify.notified().await;
    assert_eq!(engine.slot_utilization().local_in_use, 1);

    let (ok, canceled_run, slots) = engine.cancel_run(&snap.run.id).await.expect("cancel_run");
    assert!(ok);
    assert_eq!(canceled_run.status, RunStatus::Canceled);
    assert_eq!(slots.local_in_use, 0);
    assert_eq!(slots.cloud_in_use, 0);
}

#[tokio::test]
async fn crash_recovery_marks_running_nodes_interrupted_on_reload() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("axvel.db");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&ws).expect("mkdir ws");

    let run_id = "run_crash_01".to_owned();
    {
        let store = Store::open(&db_path).await.expect("open db");
        let orch = OrchestratorStore::new(store.clone())
            .await
            .expect("init orch store");
        let now = Utc::now();
        let run = OrchestrationRun {
            id: run_id.clone(),
            session_id: "s_crash".to_owned(),
            workspace: ws.clone(),
            goal: "Recover after crash".to_owned(),
            status: RunStatus::Running,
            auto_approve_plan: true,
            max_local_slots: 1,
            max_cloud_slots: 3,
            plan_artifact_id: None,
            error: None,
            created_at: now,
            updated_at: now,
        };
        let mut node = TaskNode::new("c1", "Interrupted Node", "", AgentRole::Coder, vec![], 1);
        node.status = NodeStatus::Running;
        orch.create_run(run, vec![node])
            .await
            .expect("persist running run");
        store.shutdown().await;
    }

    // Reopen DB (simulating daemon restart) and recover orphaned running nodes.
    let paths = AxvelPaths::from_root(tmp.path().join("home"));
    paths.ensure_dirs().expect("dirs");
    let store2 = Store::open(&db_path).await.expect("reopen db");
    let blobs = BlobStore::new(paths.blobs_dir()).expect("blobs");
    let event_bus = EventBus::new(store2.clone(), 1000);
    let artifacts = Arc::new(
        ArtifactStore::new(store2.clone(), blobs)
            .await
            .expect("artifacts"),
    );
    let orch2 = OrchestratorStore::new(store2.clone())
        .await
        .expect("reinit orch");
    let exec = Arc::new(ScriptedTestExecutor::new(SlotPool::Cloud));
    let engine = OrchestratorEngine::new(
        orch2,
        artifacts,
        event_bus,
        paths,
        OrchestratorConfig::default(),
        exec,
    );

    let recovered = engine
        .recover_interrupted()
        .await
        .expect("recover_interrupted");
    assert!(recovered >= 1);

    let snap = engine.get_run(&run_id).await.expect("get_run");
    assert_eq!(snap.run.status, RunStatus::Interrupted);
    assert_eq!(snap.nodes[0].status, NodeStatus::Interrupted);

    // Retrying the interrupted node completes the run cleanly.
    let _ = engine.retry_node(&run_id, "c1").await.expect("retry_node");
    let done = wait_for_run_status(&engine, &run_id, &[RunStatus::Completed]).await;
    assert_eq!(done.nodes[0].status, NodeStatus::Completed);
}

fn init_git_repo(dir: &Path) {
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    fs::create_dir_all(dir).expect("mkdir repo");
    run(&["init"]);
    run(&["config", "user.name", "Axvel Test"]);
    run(&["config", "user.email", "test@axvel.local"]);
    run(&["config", "core.autocrlf", "false"]);
    fs::write(dir.join("README.md"), "# Test Repo\n").expect("write readme");
    run(&["add", "-A"]);
    run(&["commit", "-m", "init"]);
}

#[tokio::test]
async fn parallel_coders_isolate_in_scratch_worktrees_and_merge_sequentially_without_clobbering() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("repo");
    init_git_repo(&ws);

    let mut writes = HashMap::new();
    writes.insert(
        "c_alpha".to_owned(),
        ("alpha.txt".to_owned(), "from alpha\n".to_owned()),
    );
    writes.insert(
        "c_beta".to_owned(),
        ("beta.txt".to_owned(), "from beta\n".to_owned()),
    );

    let exec = Arc::new(ScriptedTestExecutor {
        file_writes: writes,
        ..ScriptedTestExecutor::new(SlotPool::Cloud)
    });
    let engine = setup_engine(&tmp, exec, OrchestratorConfig::default()).await;

    let snap = engine
        .start_preplanned_run(
            StartRunRequest {
                session_id: "s_wt".to_owned(),
                workspace: ws.clone(),
                goal: "Parallel worktree coders".to_owned(),
                auto_approve_plan: true,
                max_local_slots: Some(1),
                max_cloud_slots: Some(3),
            },
            vec![
                TaskNode::new(
                    "c_alpha",
                    "Alpha",
                    "Write alpha",
                    AgentRole::Coder,
                    vec![],
                    0,
                ),
                TaskNode::new("c_beta", "Beta", "Write beta", AgentRole::Coder, vec![], 0),
            ],
        )
        .await
        .expect("start worktree run");

    let done = wait_for_run_status(&engine, &snap.run.id, &[RunStatus::Completed]).await;
    assert_eq!(
        fs::read_to_string(ws.join("alpha.txt")).expect("read alpha"),
        "from alpha\n"
    );
    assert_eq!(
        fs::read_to_string(ws.join("beta.txt")).expect("read beta"),
        "from beta\n"
    );
    assert!(done.nodes.iter().all(|n| n.worktree_branch.is_some()));

    // Verify dirty main checkout protection: uncommitted edit on main is NEVER clobbered.
    let paths = AxvelPaths::from_root(tmp.path().join("wt-home"));
    paths.ensure_dirs().expect("dirs");
    let coord = WorktreeCoordinator::new();
    let lease = coord
        .create_scratch_worktree(&paths, &ws, "run_dirty_check", "node_x")
        .await
        .expect("create scratch wt");
    fs::write(lease.worktree_path.join("gamma.txt"), "scratch gamma\n").expect("write wt");
    // Dirty the main checkout before merging.
    fs::write(ws.join("README.md"), "# Uncommitted local edit\n").expect("dirty main");

    let err = coord
        .commit_and_merge(&ws, &lease, "commit gamma")
        .await
        .expect_err("must refuse merge onto dirty main workspace");
    assert!(matches!(err, OrchestratorError::MergeConflict { .. }));
    assert_eq!(
        fs::read_to_string(ws.join("README.md")).expect("main preserved"),
        "# Uncommitted local edit\n"
    );
}

#[test]
fn role_system_prompts_include_host_environment_and_tool_guidance() {
    for role in [
        AgentRole::Planner,
        AgentRole::Coder,
        AgentRole::Reviewer,
        AgentRole::Debugger,
    ] {
        let prompt = role_system_prompt(role);
        assert!(prompt.contains("## Host Environment"), "role {role:?}");
        assert!(
            prompt.contains(&format!("- OS: `{}`", std::env::consts::OS)),
            "role {role:?}"
        );
        assert!(prompt.contains("read_file"), "role {role:?}");
        assert!(
            prompt.contains("Prefer built-in workspace tools"),
            "role {role:?}"
        );
    }
}

#[tokio::test]
async fn orchestrator_emits_live_slot_utilization_during_execution_and_on_completion_or_cancel() {
    // Part 1: Active permit observed via OrchestratorNodeUpdated, then drops to 0 on completion.
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws-slots");
    fs::create_dir_all(&ws).expect("mkdir");

    let exec = Arc::new(ScriptedTestExecutor {
        diamond_barrier: Some(Arc::new(Barrier::new(2))),
        ..ScriptedTestExecutor::new(SlotPool::Cloud)
    });
    let (engine, bus) = setup_engine_with_bus(&tmp, exec, OrchestratorConfig::default()).await;
    let (mut sub, _) = bus
        .subscribe(
            None,
            None,
            vec![
                EventTopic::OrchestratorNodeUpdated,
                EventTopic::OrchestratorRunUpdated,
            ],
        )
        .await
        .expect("subscribe");

    let snap = engine
        .start_preplanned_run(
            StartRunRequest {
                session_id: "s_slots".to_owned(),
                workspace: ws.clone(),
                goal: "Live slot telemetry".to_owned(),
                auto_approve_plan: true,
                max_local_slots: Some(1),
                max_cloud_slots: Some(3),
            },
            vec![
                TaskNode::new("b", "Branch B", "Work B", AgentRole::Coder, vec![], 0),
                TaskNode::new("c", "Branch C", "Work C", AgentRole::Coder, vec![], 0),
            ],
        )
        .await
        .expect("start preplanned");

    let done = wait_for_run_status(&engine, &snap.run.id, &[RunStatus::Completed]).await;
    assert_eq!(done.slots.cloud_in_use, 0);

    let mut observed_in_use = false;
    let mut final_cloud_in_use = None;
    while let Ok(Some(env)) = tokio::time::timeout(Duration::from_millis(100), sub.recv()).await {
        match env.topic {
            EventTopic::OrchestratorNodeUpdated => {
                let data: OrchestratorNodeUpdatedData =
                    serde_json::from_value(env.data).expect("decode node_updated");
                if data.slots.cloud_in_use >= 1 {
                    observed_in_use = true;
                }
                final_cloud_in_use = Some(data.slots.cloud_in_use);
            }
            EventTopic::OrchestratorRunUpdated => {
                let data: OrchestratorRunUpdatedData =
                    serde_json::from_value(env.data).expect("decode run_updated");
                if data.slots.cloud_in_use >= 1 {
                    observed_in_use = true;
                }
                final_cloud_in_use = Some(data.slots.cloud_in_use);
                if data.run.status == OrchestrationRunStatusDto::Completed {
                    break;
                }
            }
            _ => {}
        }
    }
    assert!(
        observed_in_use,
        "must observe cloud_in_use >= 1 while nodes hold InferenceSemaphore permits"
    );
    assert_eq!(final_cloud_in_use, Some(0));

    // Part 2: Cancellation immediately drops local_in_use back to 0 in emitted events.
    let tmp2 = TempDir::new().expect("tempdir 2");
    let ws2 = tmp2.path().join("ws-slots-cancel");
    fs::create_dir_all(&ws2).expect("mkdir 2");

    let hang_notify = Arc::new(Notify::new());
    let exec_cancel = Arc::new(ScriptedTestExecutor {
        hang_notify: Some(Arc::clone(&hang_notify)),
        ..ScriptedTestExecutor::new(SlotPool::Local)
    });
    let (engine2, bus2) =
        setup_engine_with_bus(&tmp2, exec_cancel, OrchestratorConfig::default()).await;
    let (mut sub2, _) = bus2
        .subscribe(
            None,
            None,
            vec![
                EventTopic::OrchestratorNodeUpdated,
                EventTopic::OrchestratorRunUpdated,
            ],
        )
        .await
        .expect("subscribe 2");

    let snap2 = engine2
        .start_preplanned_run(
            StartRunRequest {
                session_id: "s_slots_cancel".to_owned(),
                workspace: ws2,
                goal: "Cancel slot telemetry".to_owned(),
                auto_approve_plan: true,
                max_local_slots: Some(1),
                max_cloud_slots: Some(3),
            },
            vec![TaskNode::new(
                "hang",
                "Hang",
                "Wait for cancel",
                AgentRole::Coder,
                vec![],
                0,
            )],
        )
        .await
        .expect("start cancel run");

    hang_notify.notified().await;
    assert_eq!(engine2.slot_utilization().local_in_use, 1);

    let (_, _, slots_after_cancel) = engine2.cancel_run(&snap2.run.id).await.expect("cancel_run");
    assert_eq!(slots_after_cancel.local_in_use, 0);

    let mut observed_local_in_use = false;
    let mut last_local_in_use = None;
    while let Ok(Some(env)) = tokio::time::timeout(Duration::from_millis(100), sub2.recv()).await {
        match env.topic {
            EventTopic::OrchestratorNodeUpdated => {
                let data: OrchestratorNodeUpdatedData =
                    serde_json::from_value(env.data).expect("decode node_updated");
                if data.slots.local_in_use >= 1 {
                    observed_local_in_use = true;
                }
                last_local_in_use = Some(data.slots.local_in_use);
            }
            EventTopic::OrchestratorRunUpdated => {
                let data: OrchestratorRunUpdatedData =
                    serde_json::from_value(env.data).expect("decode run_updated");
                last_local_in_use = Some(data.slots.local_in_use);
                if data.run.status == OrchestrationRunStatusDto::Canceled {
                    break;
                }
            }
            _ => {}
        }
    }
    assert!(observed_local_in_use);
    assert_eq!(last_local_in_use, Some(0));
}
