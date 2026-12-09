//! Daemon IPC integration tests for `workspace.*` and `worktree.*` RPCs:
//! workspace registry persistence & sorting, active workspace switching, session/skill/config
//! isolation across repos, removal guards, managed Git worktree lifecycle, dirty-worktree
//! protection, and graceful non-Git directory handling.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axvel_agent::{ApprovePolicy, PolicyConfig};
use axvel_core::{AxvelConfig, AxvelPaths, WorkspaceUpsertInput, normalize_workspace_path};
use axvel_daemon::{DaemonOptions, DaemonService};
use axvel_inference::providers::{MemorySecretStore, ProviderRouter, RoutingPolicy};
use axvel_ipc::{AuthToken, IpcClient, IpcEndpoint};
use axvel_protocol::events::{EventTopic, WorkspaceChangedData};
use axvel_protocol::jsonrpc::error_codes;
use axvel_protocol::methods::{
    AckResult, ClientKind, ConfigScope, EmptyParams, EventsSubscribe, EventsSubscribeParams,
    SessionCreate, SessionCreateParams, SessionList, SessionListParams, SessionMode, SkillsList,
    SkillsListParams, WorkspaceList, WorkspaceListResult, WorkspaceOpen, WorkspaceOpenParams,
    WorkspacePin, WorkspacePinParams, WorkspaceRemove, WorkspaceRemoveParams, WorkspaceSummaryDto,
    WorkspaceSwitch, WorkspaceSwitchParams, WorkspaceSwitchResult, WorktreeCreate,
    WorktreeCreateParams, WorktreeCreateResult, WorktreeList, WorktreeListParams,
    WorktreeListResult, WorktreeRemove, WorktreeRemoveParams,
};
use tempfile::TempDir;
use ulid::Ulid;

struct TestDaemon {
    _tmp: TempDir,
    service: Arc<DaemonService>,
    server_task: tokio::task::JoinHandle<()>,
    client: IpcClient,
}

impl TestDaemon {
    async fn shutdown(self) {
        drop(self.client);
        self.service.shutdown().await;
        let _ = self.server_task.await;
    }
}

fn init_git_repo(dir: &Path) {
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git cmd");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init"]);
    run(&["config", "core.autocrlf", "false"]);
    run(&["config", "user.email", "test@axvel.local"]);
    run(&["config", "user.name", "Axvel Test"]);
    fs::write(dir.join("README.md"), "# Repo\n").expect("write readme");
    run(&["add", "README.md"]);
    run(&["commit", "-m", "initial"]);
}

async fn spawn_daemon(initial_ws: Option<PathBuf>) -> (TestDaemon, PathBuf) {
    let tmp = TempDir::new().expect("tempdir");
    let tmp_root = tmp.path().to_path_buf();
    let home = tmp_root.join("axvel-home");
    fs::create_dir_all(&home).expect("mkdir home");

    let paths = AxvelPaths::from_root(home);
    let config = AxvelConfig::load(&paths, initial_ws.as_deref(), None).expect("load config");
    let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));
    let secrets = Arc::new(MemorySecretStore::new());

    let service = Arc::new(
        DaemonService::new(
            paths.clone(),
            config,
            DaemonOptions {
                router: Some(router),
                secrets: Some(secrets),
                policy: PolicyConfig {
                    approve_policy: ApprovePolicy::Strict,
                    rules: Vec::new(),
                },
                workspace: initial_ws,
                socket_name: Some(format!("ws-wt-rpc-{}", Ulid::generate())),
                in_memory_store: true,
            },
        )
        .await
        .expect("daemon service"),
    );

    let token = AuthToken::generate();
    let endpoint =
        IpcEndpoint::from_runtime_dir(&paths.run_dir(), &format!("ws-wt-rpc-{}", Ulid::generate()));
    let (server, bound_ep, bound_tok) = service
        .bind_ipc(Some(endpoint), Some(token))
        .expect("bind ipc");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, _events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Cli)
        .await
        .expect("connect ipc");

    (
        TestDaemon {
            _tmp: tmp,
            service,
            server_task,
            client,
        },
        tmp_root,
    )
}

#[tokio::test]
async fn workspace_open_list_switch_isolation_and_remove() {
    let (daemon, tmp_root) = spawn_daemon(None).await;

    let repo_a = tmp_root.join("repo-alpha");
    let repo_b = tmp_root.join("repo-beta");
    fs::create_dir_all(&repo_a).expect("mkdir repo_a");
    fs::create_dir_all(&repo_b).expect("mkdir repo_b");
    init_git_repo(&repo_a);
    init_git_repo(&repo_b);

    // Give repo_a a dirty file, a workspace skill, and workspace-scoped config override
    // (`.axvel/` is also untracked in this fresh repo, so untracked count = 2: `dirty.txt` + `.axvel/`).
    fs::write(repo_a.join("dirty.txt"), "uncommitted\n").expect("write dirty");
    let skill_a_dir = repo_a.join(".axvel/skills/alpha-skill");
    fs::create_dir_all(&skill_a_dir).expect("mkdir skill_a");
    fs::write(
        skill_a_dir.join("SKILL.md"),
        "---\nname: alpha-skill\ndescription: Alpha only\n---\nAlpha body\n",
    )
    .expect("write skill_a");
    fs::write(
        repo_a.join(".axvel/config.toml"),
        "[agent]\nmax_steps = 17\n",
    )
    .expect("write config_a");

    // Give repo_b a different workspace skill and config override.
    let skill_b_dir = repo_b.join(".axvel/skills/beta-skill");
    fs::create_dir_all(&skill_b_dir).expect("mkdir skill_b");
    fs::write(
        skill_b_dir.join("SKILL.md"),
        "---\nname: beta-skill\ndescription: Beta only\n---\nBeta body\n",
    )
    .expect("write skill_b");
    fs::write(
        repo_b.join(".axvel/config.toml"),
        "[agent]\nmax_steps = 42\n",
    )
    .expect("write config_b");

    // Subscribe to workspace.changed events.
    let _sub = daemon
        .client
        .call::<EventsSubscribe>(EventsSubscribeParams {
            topics: vec![EventTopic::WorkspaceChanged],
            session_id: None,
            since_seq: None,
        })
        .await
        .expect("subscribe");

    // Non-existent path rejected cleanly.
    let missing_err = daemon
        .client
        .call::<WorkspaceOpen>(WorkspaceOpenParams {
            path: tmp_root.join("does-not-exist"),
            name: None,
            pinned: None,
        })
        .await
        .expect_err("missing dir should fail");
    assert!(!missing_err.to_string().is_empty());

    // Open repo_a (pinned: true) and verify active context + skills + config.
    let open_a: WorkspaceSwitchResult = daemon
        .client
        .call::<WorkspaceOpen>(WorkspaceOpenParams {
            path: repo_a.clone(),
            name: None,
            pinned: Some(true),
        })
        .await
        .expect("open repo_a");
    assert!(open_a.switched);
    assert!(open_a.workspace.active);
    assert!(open_a.workspace.pinned);
    assert!(open_a.workspace.is_git_repo);
    assert_eq!(open_a.workspace.dirty_count, 2);
    assert_eq!(daemon.service.config().agent.max_steps, 17);

    // Create a session in repo_a.
    let sess_a = daemon
        .client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: repo_a.clone(),
            mode: SessionMode::Auto,
            title: Some("Alpha session".to_owned()),
            profile: None,
        })
        .await
        .expect("create sess_a");

    // Verify repo_a skills only.
    let skills_a = daemon
        .client
        .call::<SkillsList>(SkillsListParams { workspace: None })
        .await
        .expect("skills_a");
    let ws_skills_a: Vec<&str> = skills_a
        .skills
        .iter()
        .filter(|s| s.scope == ConfigScope::Workspace)
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(ws_skills_a, vec!["alpha-skill"]);

    // Open repo_b (unpinned) -> switches active workspace, config, and skills.
    let open_b: WorkspaceSwitchResult = daemon
        .client
        .call::<WorkspaceOpen>(WorkspaceOpenParams {
            path: repo_b.clone(),
            name: None,
            pinned: Some(false),
        })
        .await
        .expect("open repo_b");
    assert!(open_b.switched);
    assert!(open_b.workspace.active);
    assert!(!open_b.workspace.pinned);
    assert_eq!(open_b.workspace.dirty_count, 1);
    assert_eq!(daemon.service.config().agent.max_steps, 42);

    // Create a session in repo_b.
    let sess_b = daemon
        .client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: repo_b.clone(),
            mode: SessionMode::Auto,
            title: Some("Beta session".to_owned()),
            profile: None,
        })
        .await
        .expect("create sess_b");

    // Verify skills in repo_b do NOT contain alpha-skill.
    let skills_b = daemon
        .client
        .call::<SkillsList>(SkillsListParams { workspace: None })
        .await
        .expect("skills_b");
    let ws_skills_b: Vec<&str> = skills_b
        .skills
        .iter()
        .filter(|s| s.scope == ConfigScope::Workspace)
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(ws_skills_b, vec!["beta-skill"]);

    // Verify session isolation by workspace root.
    let list_a = daemon
        .client
        .call::<SessionList>(SessionListParams {
            workspace: Some(repo_a.clone()),
        })
        .await
        .expect("list_a");
    assert_eq!(list_a.sessions.len(), 1);
    assert_eq!(list_a.sessions[0].id, sess_a.id);

    let list_b = daemon
        .client
        .call::<SessionList>(SessionListParams {
            workspace: Some(repo_b.clone()),
        })
        .await
        .expect("list_b");
    assert_eq!(list_b.sessions.len(), 1);
    assert_eq!(list_b.sessions[0].id, sess_b.id);

    // workspace.list sorts pinned first (repo_a) then recent (repo_b), even though repo_b is active.
    let listed: WorkspaceListResult = daemon
        .client
        .call::<WorkspaceList>(EmptyParams {})
        .await
        .expect("workspace.list");
    assert_eq!(listed.workspaces.len(), 2);
    assert_eq!(listed.workspaces[0].id, open_a.workspace.id);
    assert!(listed.workspaces[0].pinned);
    assert!(!listed.workspaces[0].active);
    assert_eq!(listed.workspaces[1].id, open_b.workspace.id);
    assert!(listed.workspaces[1].active);

    // Switch back to repo_a by workspace_id and verify workspace.changed event + config reload.
    let switched_back: WorkspaceSwitchResult = daemon
        .client
        .call::<WorkspaceSwitch>(WorkspaceSwitchParams {
            workspace_id: Some(open_a.workspace.id.clone()),
            path: None,
        })
        .await
        .expect("workspace.switch");
    assert!(switched_back.switched);
    assert_eq!(switched_back.workspace.id, open_a.workspace.id);
    assert_eq!(daemon.service.config().agent.max_steps, 17);

    // Removing the currently active workspace must be rejected.
    let rm_active_err = daemon
        .client
        .call::<WorkspaceRemove>(WorkspaceRemoveParams {
            workspace_id: Some(open_a.workspace.id.clone()),
            path: None,
        })
        .await
        .expect_err("removing active workspace should fail");
    let err_txt = rm_active_err.to_string();
    assert!(
        err_txt.contains("active") || err_txt.contains(&error_codes::INVALID_PARAMS.to_string()),
        "unexpected error: {err_txt}"
    );

    // Removing inactive repo_b removes it from registry without deleting files on disk
    // and without deleting its persisted session!
    let rm_b: AckResult = daemon
        .client
        .call::<WorkspaceRemove>(WorkspaceRemoveParams {
            workspace_id: Some(open_b.workspace.id.clone()),
            path: None,
        })
        .await
        .expect("remove repo_b");
    assert!(rm_b.ok);
    assert!(repo_b.join("README.md").is_file());

    let listed_after: WorkspaceListResult = daemon
        .client
        .call::<WorkspaceList>(EmptyParams {})
        .await
        .expect("workspace.list after remove");
    assert_eq!(listed_after.workspaces.len(), 1);
    assert_eq!(listed_after.workspaces[0].id, open_a.workspace.id);

    // Toggle pin off via workspace.pin.
    let unpinned: WorkspaceSummaryDto = daemon
        .client
        .call::<WorkspacePin>(WorkspacePinParams {
            workspace_id: Some(open_a.workspace.id.clone()),
            path: None,
            pinned: false,
        })
        .await
        .expect("unpin");
    assert!(!unpinned.pinned);

    // Also verify events were recorded in the event bus for workspace.changed.
    let events = daemon
        .service
        .store()
        .query_events_since(0, None, vec![EventTopic::WorkspaceChanged], 10)
        .await
        .expect("query workspace.changed events");
    assert_eq!(events.len(), 3);
    let last_payload: WorkspaceChangedData =
        serde_json::from_value(events[2].data.clone()).expect("parse WorkspaceChangedData");
    assert_eq!(last_payload.id, open_a.workspace.id);
    assert_eq!(
        normalize_workspace_path(&last_payload.root_path),
        normalize_workspace_path(&repo_a)
    );
    assert_eq!(
        last_payload
            .previous_root_path
            .as_deref()
            .map(normalize_workspace_path),
        Some(normalize_workspace_path(&repo_b))
    );

    daemon.shutdown().await;
}

#[tokio::test]
async fn worktree_create_list_dirty_remove_and_non_git_graceful() {
    let (daemon, tmp_root) = spawn_daemon(None).await;

    // 1. Non-Git directory handled gracefully by worktree.list.
    let plain_dir = tmp_root.join("plain-folder");
    fs::create_dir_all(&plain_dir).expect("mkdir plain");
    daemon
        .client
        .call::<WorkspaceOpen>(WorkspaceOpenParams {
            path: plain_dir.clone(),
            name: None,
            pinned: None,
        })
        .await
        .expect("open plain dir");

    let non_git_wt: WorktreeListResult = daemon
        .client
        .call::<WorktreeList>(WorktreeListParams { workspace: None })
        .await
        .expect("worktree.list on non-git");
    assert!(!non_git_wt.is_git_repo);
    assert!(non_git_wt.repo_root.is_none());
    assert!(non_git_wt.worktrees.is_empty());

    // 2. Git repo worktree lifecycle.
    let repo = tmp_root.join("app-repo");
    fs::create_dir_all(&repo).expect("mkdir repo");
    init_git_repo(&repo);

    daemon
        .client
        .call::<WorkspaceOpen>(WorkspaceOpenParams {
            path: repo.clone(),
            name: None,
            pinned: None,
        })
        .await
        .expect("open repo");

    // Path traversal / invalid branch names must be rejected.
    let bad_branch = daemon
        .client
        .call::<WorktreeCreate>(WorktreeCreateParams {
            workspace: None,
            branch: "../escape".to_owned(),
            base_ref: None,
            switch: true,
        })
        .await
        .expect_err("invalid branch should fail");
    assert!(!bad_branch.to_string().is_empty());

    // Create a worktree and switch to it immediately.
    let created: WorktreeCreateResult = daemon
        .client
        .call::<WorktreeCreate>(WorktreeCreateParams {
            workspace: None,
            branch: "feat/worktree-ui".to_owned(),
            base_ref: None,
            switch: true,
        })
        .await
        .expect("worktree.create");
    assert!(created.switched);
    assert!(created.workspace.is_worktree);
    assert!(created.workspace.active);
    assert_eq!(
        created
            .workspace
            .parent_repo_path
            .as_deref()
            .map(normalize_workspace_path),
        Some(normalize_workspace_path(&repo))
    );
    let expected_wt_dir = normalize_workspace_path(
        &tmp_root
            .join(".axvel-worktrees")
            .join("app-repo")
            .join("feat-worktree-ui"),
    );
    assert_eq!(
        normalize_workspace_path(&created.worktree.path),
        expected_wt_dir
    );
    assert!(expected_wt_dir.is_dir());

    // Dirty the newly created worktree.
    fs::write(expected_wt_dir.join("README.md"), "# Modified in WT\n").expect("modify wt");
    fs::write(expected_wt_dir.join("scratch.txt"), "untracked\n").expect("untracked wt");

    // worktree.list should show both main and feat/worktree-ui with active & dirty status.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let wt_list: WorktreeListResult = daemon
        .client
        .call::<WorktreeList>(WorktreeListParams { workspace: None })
        .await
        .expect("worktree.list");
    assert!(wt_list.is_git_repo);
    assert_eq!(wt_list.worktrees.len(), 2);

    let wt_item = wt_list
        .worktrees
        .iter()
        .find(|w| w.branch.as_deref() == Some("feat/worktree-ui"))
        .expect("feat/worktree-ui item");
    assert!(!wt_item.is_main);
    assert!(wt_item.is_active);
    assert!(wt_item.dirty);
    assert_eq!(wt_item.dirty_count, 2);

    // Non-force worktree.remove must fail on dirty worktree.
    let dirty_rm_err = daemon
        .client
        .call::<WorktreeRemove>(WorktreeRemoveParams {
            workspace: Some(repo.clone()),
            path: expected_wt_dir.clone(),
            force: false,
            delete_branch: false,
        })
        .await
        .expect_err("dirty worktree remove without force must fail");
    assert!(!dirty_rm_err.to_string().is_empty());
    assert!(expected_wt_dir.exists());

    // Force worktree.remove succeeds, switches active workspace back to main repo,
    // and cleans up the worktree's workspace registry entry.
    let forced_rm: AckResult = daemon
        .client
        .call::<WorktreeRemove>(WorktreeRemoveParams {
            workspace: Some(repo.clone()),
            path: expected_wt_dir.clone(),
            force: true,
            delete_branch: true,
        })
        .await
        .expect("force worktree.remove");
    assert!(forced_rm.ok);
    assert!(!expected_wt_dir.exists());

    let ws_after: WorkspaceListResult = daemon
        .client
        .call::<WorkspaceList>(EmptyParams {})
        .await
        .expect("workspace.list after worktree remove");
    assert!(
        !ws_after
            .workspaces
            .iter()
            .any(|w| normalize_workspace_path(&w.root_path) == expected_wt_dir)
    );
    assert_eq!(
        ws_after
            .active_root_path
            .as_deref()
            .map(normalize_workspace_path),
        Some(normalize_workspace_path(&repo))
    );

    daemon.shutdown().await;
}

#[tokio::test]
async fn workspace_list_prunes_missing_and_temp_unpinned_entries() {
    let (daemon, tmp_root) = spawn_daemon(None).await;

    let temp_unpinned = tmp_root.join("temp-unpinned");
    let temp_pinned = tmp_root.join("temp-pinned");
    let active_ws = tmp_root.join("active-ws");
    let missing_dir = tmp_root.join("missing-unpinned");
    fs::create_dir_all(&temp_unpinned).expect("mkdir temp_unpinned");
    fs::create_dir_all(&temp_pinned).expect("mkdir temp_pinned");
    fs::create_dir_all(&active_ws).expect("mkdir active_ws");

    // Register a pinned workspace in temp_dir (must be kept).
    let pinned_res: WorkspaceSwitchResult = daemon
        .client
        .call::<WorkspaceOpen>(WorkspaceOpenParams {
            path: temp_pinned.clone(),
            name: None,
            pinned: Some(true),
        })
        .await
        .expect("open temp_pinned");

    // Register an unpinned workspace in temp_dir, then switch away so it becomes inactive.
    daemon
        .client
        .call::<WorkspaceOpen>(WorkspaceOpenParams {
            path: temp_unpinned.clone(),
            name: None,
            pinned: Some(false),
        })
        .await
        .expect("open temp_unpinned");

    // Also register a non-existent unpinned workspace directly in the store.
    daemon
        .service
        .store()
        .register_workspace(WorkspaceUpsertInput {
            root: missing_dir.clone(),
            pinned: Some(false),
            touch_last_opened: true,
            ..WorkspaceUpsertInput::default()
        })
        .await
        .expect("register missing_dir");

    // Switch to active_ws (unpinned, but currently active -> must be kept while active).
    let active_res: WorkspaceSwitchResult = daemon
        .client
        .call::<WorkspaceOpen>(WorkspaceOpenParams {
            path: active_ws.clone(),
            name: None,
            pinned: Some(false),
        })
        .await
        .expect("open active_ws");

    let listed: WorkspaceListResult = daemon
        .client
        .call::<WorkspaceList>(EmptyParams {})
        .await
        .expect("workspace.list");

    let ids: Vec<_> = listed.workspaces.iter().map(|w| w.id.clone()).collect();
    assert_eq!(ids.len(), 2, "expected only pinned and active workspaces");
    assert!(ids.contains(&pinned_res.workspace.id));
    assert!(ids.contains(&active_res.workspace.id));

    // Confirm the pruned rows are removed from the underlying SQLite registry too.
    assert!(
        daemon
            .service
            .store()
            .get_workspace_by_root(&temp_unpinned)
            .await
            .expect("query temp_unpinned")
            .is_none()
    );
    assert!(
        daemon
            .service
            .store()
            .get_workspace_by_root(&missing_dir)
            .await
            .expect("query missing_dir")
            .is_none()
    );

    daemon.shutdown().await;
}
