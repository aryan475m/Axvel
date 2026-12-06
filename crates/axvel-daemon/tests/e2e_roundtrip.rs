//! End-to-end integration tests:
//! Client -> IPC Daemon -> Agent Loop -> MockProvider -> axvel-code Patch -> SQLite Persistence.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use axvel_agent::{ApprovePolicy, PolicyConfig};
use axvel_core::{AxvelConfig, AxvelPaths};
use axvel_daemon::{DaemonOptions, DaemonService};
use axvel_inference::providers::{
    ChatEvent, EndpointConfig, EndpointKind, MemorySecretStore, MockProvider, ProviderRouter,
    RoutingPolicy, ScriptedResponse, SecretStore, StopReason, TokenUsage,
};
use axvel_ipc::{AuthToken, IpcClient, IpcEndpoint};
use axvel_protocol::events::{
    ApprovalRequestedData, EventTopic, OrchestratorRunUpdatedData, SessionUpdatedData,
};
use axvel_protocol::hw::HardwareSnapshot;
use axvel_protocol::methods::{
    ApprovalDecision, ApprovalRespond, ApprovalRespondParams, ApprovalScope, ArtifactKindDto,
    ArtifactStatusDto, ArtifactsComment, ArtifactsCommentParams, ArtifactsGet, ArtifactsGetParams,
    ArtifactsList, ArtifactsListParams, ArtifactsResolveComment, ArtifactsResolveCommentParams,
    ArtifactsSetStatus, ArtifactsSetStatusParams, AutonomyLevel, CheckpointCreate,
    CheckpointCreateParams, CheckpointDiff, CheckpointDiffParams, CheckpointList,
    CheckpointListParams, CheckpointSummary, ClientKind, CodeRepoMap, CodeRepoMapParams,
    ContentPart, DaemonDoctor, EmptyParams, EventsSubscribe, EventsSubscribeParams, GitCommit,
    GitCommitParams, GitDiff, GitDiffParams, GitStage, GitStageParams, GitStatus, GitStatusParams,
    GitStatusResult, GitWorktreeCreate, GitWorktreeCreateParams, GitWorktreeList,
    GitWorktreeListParams, GitWorktreeRemove, GitWorktreeRemoveParams, HooksList, HooksListParams,
    HwSnapshot, LspDiagnostics, LspDiagnosticsParams, LspStatus, LspStatusParams, ModelDownload,
    ModelDownloadParams, ModelDownloads, ModelListInstalled, ModelListInstalledResult,
    ModelRecommend, ModelRecommendParams, ModelScanLocal, ModelScanLocalParams,
    ModelScanLocalResult, OrchestrationRunStatusDto, OrchestratorApprovePlan,
    OrchestratorApprovePlanParams, OrchestratorGet, OrchestratorGetParams, OrchestratorList,
    OrchestratorListParams, OrchestratorStart, OrchestratorStartParams, PolicyGet, PolicyGetParams,
    PolicySet, PolicySetParams, ProviderDiscoverLocal, ProviderEndpointDto, ProviderGetRouting,
    ProviderList, ProviderRemove, ProviderRemoveParams, ProviderSetRouting,
    ProviderSetRoutingParams, ProviderSyncModels, ProviderSyncModelsParams,
    ProviderSyncModelsResult, ProviderTest, ProviderTestParams, ProviderTestResult, ProviderUpsert,
    ProviderUpsertParams, RewindScope, SessionCreate, SessionCreateParams, SessionDiffResult,
    SessionGet, SessionGetParams, SessionList, SessionListParams, SessionMessages,
    SessionMessagesParams, SessionMode, SessionPruneEmpty, SessionPruneEmptyParams, SessionSummary,
    SessionUpdate, SessionUpdateParams, SideQuestionAsk, SideQuestionAskParams, TaskNodeStatusDto,
    TerminalClose, TerminalCloseParams, TerminalCreate, TerminalCreateParams, TerminalHistory,
    TerminalHistoryParams, TerminalList, TerminalResize, TerminalResizeParams, TerminalWrite,
    TerminalWriteParams, TurnRewind, TurnRewindParams, TurnSubmit, TurnSubmitParams, UsageSummary,
    UsageSummaryParams, WorkspaceListFiles, WorkspaceListFilesParams, WorkspaceReadFile,
    WorkspaceReadFileParams,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use serde_json::json;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use ulid::Ulid;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn e2e_ipc_daemon_agent_mock_patch_and_sqlite_roundtrip() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("axvel-home");
    let ws = tmp.path().join("workspace");
    fs::create_dir_all(ws.join("src")).expect("mkdir ws");
    fs::write(ws.join("AGENTS.md"), "Always keep math functions pure.\n").expect("write AGENTS.md");
    fs::write(
        ws.join("src/lib.rs"),
        "pub fn compute(x: i32) -> i32 {\n    x + 1\n}\n",
    )
    .expect("write lib.rs");

    let mock = Arc::new(MockProvider::new(
        "mock-local",
        vec![
            // Step 1: read_file
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "call_read".to_owned(),
                    name: "read_file".to_owned(),
                    arguments: json!({ "path": "src/lib.rs" }),
                },
                ChatEvent::Usage(TokenUsage {
                    prompt_tokens: 400,
                    completion_tokens: 18,
                    cached_prompt_tokens: 0,
                    ..TokenUsage::default()
                }),
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            // Step 2: edit_file (triggers approval.requested under Strict policy)
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "call_edit".to_owned(),
                    name: "edit_file".to_owned(),
                    arguments: json!({
                        "path": "src/lib.rs",
                        "blocks": [{
                            "search": "    x + 1",
                            "replace": "    x * 2"
                        }]
                    }),
                },
                ChatEvent::Usage(TokenUsage {
                    prompt_tokens: 450,
                    completion_tokens: 25,
                    cached_prompt_tokens: 380,
                    ..TokenUsage::default()
                }),
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            // Step 3: final response
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Patched compute() to multiply by 2.".to_owned()),
                ChatEvent::Usage(TokenUsage {
                    prompt_tokens: 510,
                    completion_tokens: 14,
                    cached_prompt_tokens: 440,
                    ..TokenUsage::default()
                }),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
        ],
    ));

    let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));
    router.upsert(
        EndpointConfig {
            id: "mock-local".to_owned(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: true,
            default_model: Some("mock-coder-7b".to_owned()),
            models: vec!["mock-coder-7b".to_owned()],
        },
        mock.clone(),
    );

    let paths = AxvelPaths::from_root(home);
    let config = AxvelConfig::default();
    let service = Arc::new(
        DaemonService::new(
            paths.clone(),
            config,
            DaemonOptions {
                router: Some(router),
                secrets: Some(Arc::new(MemorySecretStore::new())),
                policy: PolicyConfig {
                    approve_policy: ApprovePolicy::Strict,
                    rules: Vec::new(),
                },
                workspace: Some(ws.clone()),
                socket_name: Some(format!("e2e-{}", Ulid::generate())),
                in_memory_store: false,
            },
        )
        .await
        .expect("daemon service"),
    );

    let token = AuthToken::generate();
    let endpoint =
        IpcEndpoint::from_runtime_dir(&paths.run_dir(), &format!("e2e-{}", Ulid::generate()));
    let (server, bound_ep, bound_tok) = service
        .bind_ipc(Some(endpoint), Some(token))
        .expect("bind ipc");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, mut events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Cli)
        .await
        .expect("connect ipc");

    // Verify doctor, hardware probe, model recommendations, and code repo map over IPC.
    let doctor = client
        .call::<DaemonDoctor>(EmptyParams {})
        .await
        .expect("doctor");
    assert!(doctor.healthy);
    let hw: HardwareSnapshot = client.call::<HwSnapshot>(EmptyParams {}).await.expect("hw");
    assert!(hw.cpu.logical_cores >= 1);
    let recs = client
        .call::<ModelRecommend>(ModelRecommendParams {
            role: Some("coder".to_owned()),
            ctx: Some(8192),
        })
        .await
        .expect("recommend");
    assert!(!recs.recommendations.is_empty());
    let map = client
        .call::<CodeRepoMap>(CodeRepoMapParams {
            workspace: ws.clone(),
            focus: vec![],
            budget: Some(1024),
        })
        .await
        .expect("repo_map");
    assert!(map.repo_map.contains("compute"));

    // Create session, subscribe to events, submit turn.
    let session = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws.clone(),
            mode: SessionMode::Direct,
            title: Some("E2E Patch Session".to_owned()),
            profile: None,
        })
        .await
        .expect("session create");

    let sub = client
        .call::<EventsSubscribe>(EventsSubscribeParams {
            topics: vec![],
            session_id: Some(session.id.clone()),
            since_seq: Some(0),
        })
        .await
        .expect("subscribe");
    assert!(!sub.subscription_id.is_empty());

    let turn_res = client
        .call::<TurnSubmit>(TurnSubmitParams {
            session_id: session.id.clone(),
            input: vec![ContentPart::Text {
                text: "Change compute to multiply x by 2".to_owned(),
            }],
        })
        .await
        .expect("turn submit");

    let mut topics_seen = Vec::new();
    let mut streamed_text = String::new();
    let mut approved_edit = false;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let ev = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("timed out waiting for event")
            .expect("event stream closed");
        if ev.session_id.as_ref() != Some(&session.id) {
            continue;
        }
        topics_seen.push(ev.topic);

        if ev.topic == EventTopic::MessageDelta {
            if let Some(txt) = ev.data.get("text").and_then(|v| v.as_str()) {
                streamed_text.push_str(txt);
            }
        } else if ev.topic == EventTopic::ApprovalRequested {
            let req: ApprovalRequestedData =
                serde_json::from_value(ev.data).expect("parse approval payload");
            assert_eq!(req.tool, "edit_file");
            approved_edit = true;
            client
                .call::<ApprovalRespond>(ApprovalRespondParams {
                    request_id: req.request_id,
                    decision: ApprovalDecision::Allow,
                    scope: ApprovalScope::Once,
                    edited_args: None,
                })
                .await
                .expect("approval respond");
        } else if ev.topic == EventTopic::TurnCompleted {
            break;
        } else if ev.topic == EventTopic::TurnFailed {
            panic!("unexpected turn.failed: {}", ev.data);
        }
    }

    assert!(approved_edit);
    assert_eq!(streamed_text, "Patched compute() to multiply by 2.");
    assert!(topics_seen.contains(&EventTopic::CheckpointCreated));
    assert!(topics_seen.contains(&EventTopic::TurnStarted));
    assert!(topics_seen.contains(&EventTopic::ToolStarted));
    assert!(topics_seen.contains(&EventTopic::ToolFinished));
    assert!(topics_seen.contains(&EventTopic::ContextUsage));
    assert!(topics_seen.contains(&EventTopic::TurnCompleted));

    // Verify patched file on disk.
    let updated = fs::read_to_string(ws.join("src/lib.rs")).expect("read patched lib.rs");
    assert_eq!(updated, "pub fn compute(x: i32) -> i32 {\n    x * 2\n}\n");

    // Verify SQLite persistence across turns, messages, tool_calls, checkpoints, approvals, and events.
    let turns = service
        .store()
        .list_turns(&session.id)
        .await
        .expect("list turns");
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].id, turn_res.turn_id);
    assert_eq!(turns[0].status, "completed");

    let msgs = service
        .store()
        .list_messages(&session.id, 0, 100)
        .await
        .expect("list messages");
    assert!(msgs.len() >= 5);

    let tool_calls = service
        .store()
        .list_tool_calls(&turn_res.turn_id)
        .await
        .expect("list tool calls");
    assert_eq!(tool_calls.len(), 2);
    assert_eq!(tool_calls[0].name, "read_file");
    assert_eq!(tool_calls[0].decision, "allow");
    assert_eq!(tool_calls[1].name, "edit_file");
    assert_eq!(tool_calls[1].decision, "ask_allow");
    assert!(tool_calls.iter().all(|tc| tc.ok));

    let checkpoints = client
        .call::<CheckpointList>(CheckpointListParams {
            session_id: session.id.clone(),
        })
        .await
        .expect("checkpoint list");
    assert_eq!(checkpoints.checkpoints.len(), 1);

    let approvals = service
        .store()
        .list_approvals(Some(&session.id))
        .await
        .expect("list approvals");
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].decision, "allow");

    // Verify prefix stability across all 3 LLM calls in the turn!
    let recorded = mock.recorded_requests();
    assert_eq!(recorded.len(), 3);
    assert_eq!(recorded[0].messages[0], recorded[1].messages[0]);
    assert_eq!(recorded[1].messages[0], recorded[2].messages[0]);
    assert_eq!(recorded[0].tools, recorded[1].tools);
    assert_eq!(recorded[1].tools, recorded[2].tools);

    // Verify lossless event replay since_seq=0.
    let replayed = service
        .store()
        .query_events_since(0, Some(session.id.clone()), vec![], 100)
        .await
        .expect("query events");
    assert!(replayed.len() >= topics_seen.len());

    drop(client);
    service.shutdown().await;
    let _ = server_task.await;
}

#[tokio::test]
async fn e2e_batch_b_policy_providers_downloads_diff_rewind_and_worktrees() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let ws = tmp.path().join("repo");
    fs::create_dir_all(ws.join("src")).expect("mkdir");
    fs::write(ws.join("src/main.rs"), "fn main() { println!(\"v1\"); }\n").expect("write main.rs");

    let secrets = Arc::new(MemorySecretStore::new());
    let paths = AxvelPaths::from_root(home.clone());
    let service = Arc::new(
        DaemonService::new(
            paths.clone(),
            AxvelConfig::default(),
            DaemonOptions {
                router: None,
                secrets: Some(secrets.clone()),
                policy: PolicyConfig::default(),
                workspace: Some(ws.clone()),
                socket_name: Some(format!("batchb-{}", Ulid::generate())),
                in_memory_store: false,
            },
        )
        .await
        .expect("daemon service"),
    );

    let endpoint =
        IpcEndpoint::from_runtime_dir(&paths.run_dir(), &format!("batchb-{}", Ulid::generate()));
    let (server, bound_ep, bound_tok) = service
        .bind_ipc(Some(endpoint), Some(AuthToken::generate()))
        .expect("bind");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, _events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Desktop)
        .await
        .expect("connect");

    // 1. Policy autonomy get/set (`ask` -> `auto_edit` -> `turbo`).
    let p0 = client
        .call::<PolicyGet>(PolicyGetParams::default())
        .await
        .expect("policy.get");
    assert_eq!(p0.autonomy, AutonomyLevel::Ask);

    let p1 = client
        .call::<PolicySet>(PolicySetParams {
            autonomy: AutonomyLevel::Turbo,
            session_id: None,
        })
        .await
        .expect("policy.set");
    assert_eq!(p1.autonomy, AutonomyLevel::Turbo);

    // 2. Provider upsert -> SecretStore isolation -> probe test -> routing RoleMap -> remove.
    let mock_http = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer sk-secret-xyz"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "remote-coder-32b" }]
        })))
        .mount(&mock_http)
        .await;

    let upserted: ProviderEndpointDto = client
        .call::<ProviderUpsert>(ProviderUpsertParams {
            id: "remote-1".to_owned(),
            kind: "open_ai_compat".to_owned(),
            base_url: Some(mock_http.uri()),
            api_key: Some("sk-secret-xyz".to_owned()),
            is_local: false,
            default_model: Some("remote-coder-32b".to_owned()),
            models: vec!["remote-coder-32b".to_owned()],
            auto_sync: true,
        })
        .await
        .expect("provider.upsert");
    assert!(upserted.has_api_key);
    assert_eq!(
        secrets
            .get_secret("provider:remote-1:api_key")
            .expect("secret")
            .as_deref(),
        Some("sk-secret-xyz")
    );

    let test_res: ProviderTestResult = client
        .call::<ProviderTest>(ProviderTestParams {
            id: "remote-1".to_owned(),
        })
        .await
        .expect("provider.test");
    assert!(test_res.ok);
    assert_eq!(test_res.models, vec!["remote-coder-32b".to_owned()]);

    let list_res = client
        .call::<ProviderList>(EmptyParams {})
        .await
        .expect("provider.list");
    assert_eq!(list_res.providers.len(), 1);
    assert!(list_res.providers[0].has_api_key);

    let role_policy = json!({
        "role_map": {
            "planner": "remote-1::remote-coder-32b",
            "executor": "remote-1::remote-coder-32b"
        }
    });
    client
        .call::<ProviderSetRouting>(ProviderSetRoutingParams {
            policy: role_policy.clone(),
        })
        .await
        .expect("provider.set_routing");
    let got_routing = client
        .call::<ProviderGetRouting>(EmptyParams {})
        .await
        .expect("provider.get_routing");
    assert_eq!(got_routing.policy, role_policy);

    // 3. Resumable GGUF download over HTTP with SHA-256 verification.
    let dummy_gguf = b"GGUF\x03\x00\x00\x00dummy-model-weights-payload";
    let mut hasher = Sha256::new();
    hasher.update(dummy_gguf);
    let expected_sha: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();

    Mock::given(method("HEAD"))
        .and(path("/dummy.gguf"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-length", dummy_gguf.len().to_string())
                .insert_header("accept-ranges", "bytes"),
        )
        .mount(&mock_http)
        .await;
    let dummy_vec = dummy_gguf.to_vec();
    Mock::given(method("GET"))
        .and(path("/dummy.gguf"))
        .respond_with(move |req: &wiremock::Request| {
            let range_hdr = req
                .headers
                .get("range")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if let Some(spec) = range_hdr.strip_prefix("bytes=")
                && let Some((a, b)) = spec.split_once('-')
                && let (Ok(start), Ok(end)) = (a.parse::<usize>(), b.parse::<usize>())
            {
                let end_clamped = end.min(dummy_vec.len().saturating_sub(1));
                let slice = dummy_vec[start..=end_clamped].to_vec();
                return ResponseTemplate::new(206)
                    .insert_header(
                        "content-range",
                        format!("bytes {start}-{end_clamped}/{}", dummy_vec.len()),
                    )
                    .set_body_bytes(slice);
            }
            ResponseTemplate::new(200).set_body_bytes(dummy_vec.clone())
        })
        .mount(&mock_http)
        .await;

    let dl = client
        .call::<ModelDownload>(ModelDownloadParams {
            repo: "test/dummy-gguf".to_owned(),
            file: "dummy.gguf".to_owned(),
            id: Some("dummy-model".to_owned()),
            url: Some(format!("{}/dummy.gguf", mock_http.uri())),
            sha256: Some(expected_sha),
            quant: Some("Q4_K_M".to_owned()),
            format: Some("gguf".to_owned()),
        })
        .await
        .expect("model.download");

    // Poll until completed.
    let mut completed = false;
    let mut last_status = String::new();
    for _ in 0..40 {
        let dls = client
            .call::<ModelDownloads>(EmptyParams {})
            .await
            .expect("model.downloads");
        if let Some(found) = dls
            .downloads
            .iter()
            .find(|d| d.download_id == dl.download_id)
        {
            last_status = format!("{}: {:?}", found.status, found.error);
            if found.status == "completed" {
                completed = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        completed,
        "model download did not reach completed status (last: {last_status})"
    );

    let installed = client
        .call::<ModelListInstalled>(EmptyParams {})
        .await
        .expect("model.list_installed");
    assert_eq!(installed.models.len(), 1);
    assert_eq!(installed.models[0].file, "dummy.gguf");

    // Remove provider and confirm secret is deleted.
    client
        .call::<ProviderRemove>(ProviderRemoveParams {
            id: "remote-1".to_owned(),
        })
        .await
        .expect("provider.remove");
    assert_eq!(
        secrets
            .get_secret("provider:remote-1:api_key")
            .expect("secret after remove"),
        None
    );

    // 4. Session mode update, checkpoint create, diff, and rewind.
    let session: SessionSummary = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws.clone(),
            mode: SessionMode::Auto,
            title: Some("batch-b".to_owned()),
            profile: Some("orchestrator".to_owned()),
        })
        .await
        .expect("session.create");
    let updated = client
        .call::<SessionUpdate>(SessionUpdateParams {
            session_id: session.id.clone(),
            mode: Some(SessionMode::Plan),
            profile: None,
            clear_profile: false,
        })
        .await
        .expect("session.update");
    assert_eq!(updated.mode, SessionMode::Plan);

    let cp1: CheckpointSummary = client
        .call::<CheckpointCreate>(CheckpointCreateParams {
            session_id: session.id.clone(),
        })
        .await
        .expect("checkpoint.create");
    fs::write(ws.join("src/main.rs"), "fn main() { println!(\"v2\"); }\n").expect("modify main.rs");

    let diff: SessionDiffResult = client
        .call::<CheckpointDiff>(CheckpointDiffParams {
            session_id: session.id.clone(),
            checkpoint_id: Some(cp1.id.clone()),
            against: None,
        })
        .await
        .expect("checkpoint.diff");
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.total_added, 1);
    assert_eq!(diff.total_removed, 1);

    client
        .call::<TurnRewind>(TurnRewindParams {
            session_id: session.id.clone(),
            checkpoint_id: cp1.id.clone(),
            scope: RewindScope::Code,
        })
        .await
        .expect("turn.rewind");
    assert_eq!(
        fs::read_to_string(ws.join("src/main.rs")).expect("restored main.rs"),
        "fn main() { println!(\"v1\"); }\n"
    );

    let msgs = client
        .call::<SessionMessages>(SessionMessagesParams {
            session_id: session.id.clone(),
        })
        .await
        .expect("session.messages");
    assert!(msgs.messages.is_empty());

    // 5. Git status & worktree lifecycle (when `git` CLI is installed).
    if let Ok(init_out) = std::process::Command::new("git")
        .args(["-C", &ws.to_string_lossy(), "init"])
        .output()
        && init_out.status.success()
    {
        let _ = std::process::Command::new("git")
            .args([
                "-C",
                &ws.to_string_lossy(),
                "config",
                "user.email",
                "test@axvel.local",
            ])
            .output();
        let _ = std::process::Command::new("git")
            .args([
                "-C",
                &ws.to_string_lossy(),
                "config",
                "user.name",
                "Axvel Test",
            ])
            .output();
        let _ = std::process::Command::new("git")
            .args(["-C", &ws.to_string_lossy(), "add", "."])
            .output();
        let _ = std::process::Command::new("git")
            .args(["-C", &ws.to_string_lossy(), "commit", "-m", "init"])
            .output();

        let gs: GitStatusResult = client
            .call::<GitStatus>(GitStatusParams {
                workspace: ws.clone(),
            })
            .await
            .expect("git.status");
        assert!(gs.is_repo);
        assert!(!gs.dirty);

        let wt_created = client
            .call::<GitWorktreeCreate>(GitWorktreeCreateParams {
                workspace: ws.clone(),
                branch: "feat/isolated-session".to_owned(),
                base_ref: None,
                session_id: Some(session.id.clone()),
            })
            .await
            .expect("git.worktree.create");
        assert_eq!(
            wt_created.worktree.branch.as_deref(),
            Some("feat/isolated-session")
        );
        assert!(wt_created.session.is_some());

        let wt_list = client
            .call::<GitWorktreeList>(GitWorktreeListParams {
                workspace: ws.clone(),
            })
            .await
            .expect("git.worktree.list");
        assert!(wt_list.worktrees.len() >= 2);

        client
            .call::<GitWorktreeRemove>(GitWorktreeRemoveParams {
                workspace: ws.clone(),
                worktree_path: wt_created.worktree.path,
                force: true,
                delete_branch: false,
            })
            .await
            .expect("git.worktree.remove");
    }

    drop(client);
    service.shutdown().await;
    let _ = server_task.await;
}

#[tokio::test]
async fn e2e_approval_denial_leaves_workspace_unmodified() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("axvel-home");
    let ws = tmp.path().join("workspace");
    fs::create_dir_all(&ws).expect("mkdir ws");
    fs::write(ws.join("note.txt"), "original").expect("write note.txt");

    let mock = Arc::new(MockProvider::new(
        "mock-deny",
        vec![
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "call_write".to_owned(),
                    name: "write_file".to_owned(),
                    arguments: json!({ "path": "note.txt", "content": "overwritten" }),
                },
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Understood, skipped write.".to_owned()),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
        ],
    ));

    let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));
    router.upsert(
        EndpointConfig {
            id: "mock-deny".to_owned(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: true,
            default_model: Some("mock-1".to_owned()),
            models: vec!["mock-1".to_owned()],
        },
        mock,
    );

    let paths = AxvelPaths::from_root(home);
    let service = Arc::new(
        DaemonService::new(
            paths.clone(),
            AxvelConfig::default(),
            DaemonOptions {
                router: Some(router),
                secrets: Some(Arc::new(MemorySecretStore::new())),
                policy: PolicyConfig {
                    approve_policy: ApprovePolicy::Strict,
                    rules: Vec::new(),
                },
                workspace: Some(ws.clone()),
                socket_name: Some(format!("deny-{}", Ulid::generate())),
                in_memory_store: true,
            },
        )
        .await
        .expect("daemon service"),
    );

    let endpoint =
        IpcEndpoint::from_runtime_dir(&paths.run_dir(), &format!("deny-{}", Ulid::generate()));
    let (server, bound_ep, bound_tok) = service
        .bind_ipc(Some(endpoint), Some(AuthToken::generate()))
        .expect("bind");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, mut events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Exec)
        .await
        .expect("connect");

    let session = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws.clone(),
            mode: SessionMode::Direct,
            title: None,
            profile: None,
        })
        .await
        .expect("session");

    let _sub = client
        .call::<EventsSubscribe>(EventsSubscribeParams {
            topics: vec![],
            session_id: Some(session.id.clone()),
            since_seq: Some(0),
        })
        .await
        .expect("subscribe");

    let turn = client
        .call::<TurnSubmit>(TurnSubmitParams {
            session_id: session.id.clone(),
            input: vec![ContentPart::Text {
                text: "Overwrite note.txt".to_owned(),
            }],
        })
        .await
        .expect("submit");

    while let Some(ev) = events.recv().await {
        if ev.session_id.as_ref() != Some(&session.id) {
            continue;
        }
        if ev.topic == EventTopic::ApprovalRequested {
            let req: ApprovalRequestedData = serde_json::from_value(ev.data).expect("approval");
            client
                .call::<ApprovalRespond>(ApprovalRespondParams {
                    request_id: req.request_id,
                    decision: ApprovalDecision::Deny,
                    scope: ApprovalScope::Once,
                    edited_args: None,
                })
                .await
                .expect("deny");
        } else if ev.topic == EventTopic::TurnCompleted {
            break;
        }
    }

    assert_eq!(
        fs::read_to_string(ws.join("note.txt")).expect("read"),
        "original"
    );
    let tcs = service
        .store()
        .list_tool_calls(&turn.turn_id)
        .await
        .expect("tool calls");
    assert_eq!(tcs.len(), 1);
    assert_eq!(tcs[0].decision, "ask_deny");
    assert!(!tcs[0].ok);

    drop(client);
    service.shutdown().await;
    let _ = server_task.await;
}

fn build_synthetic_gguf_v3(name: &str, arch: &str, ctx: u32) -> Vec<u8> {
    fn push_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }
    fn push_kv_str(buf: &mut Vec<u8>, k: &str, v: &str) {
        push_str(buf, k);
        buf.extend_from_slice(&8_u32.to_le_bytes());
        push_str(buf, v);
    }
    fn push_kv_u32(buf: &mut Vec<u8>, k: &str, v: u32) {
        push_str(buf, k);
        buf.extend_from_slice(&4_u32.to_le_bytes());
        buf.extend_from_slice(&v.to_le_bytes());
    }

    let mut buf = Vec::new();
    buf.extend_from_slice(b"GGUF");
    buf.extend_from_slice(&3_u32.to_le_bytes());
    buf.extend_from_slice(&64_u64.to_le_bytes());
    buf.extend_from_slice(&8_u64.to_le_bytes());

    push_kv_str(&mut buf, "general.architecture", arch);
    push_kv_str(&mut buf, "general.name", name);
    push_kv_u32(&mut buf, "general.file_type", 15);
    push_kv_u32(&mut buf, &format!("{arch}.block_count"), 28);
    push_kv_u32(&mut buf, &format!("{arch}.attention.head_count"), 28);
    push_kv_u32(&mut buf, &format!("{arch}.attention.head_count_kv"), 4);
    push_kv_u32(&mut buf, &format!("{arch}.embedding_length"), 3584);
    push_kv_u32(&mut buf, &format!("{arch}.context_length"), ctx);
    buf
}

#[tokio::test]
async fn e2e_provider_auto_sync_and_local_gguf_scan() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    let extra_models = tmp.path().join("external-models");
    fs::create_dir_all(&ws).expect("mkdir ws");
    fs::create_dir_all(&extra_models).expect("mkdir extra models");

    let gguf_bytes = build_synthetic_gguf_v3("Qwen2.5-Coder-7B", "qwen2", 32768);
    fs::write(
        extra_models.join("qwen2.5-coder-7b-q4_k_m.gguf"),
        &gguf_bytes,
    )
    .expect("write gguf");
    fs::write(extra_models.join("ignore.txt"), b"not a gguf").expect("write txt");

    let paths = AxvelPaths::from_root(home);
    let service = Arc::new(
        DaemonService::new(
            paths.clone(),
            AxvelConfig::default(),
            DaemonOptions {
                router: None,
                secrets: Some(Arc::new(MemorySecretStore::new())),
                policy: PolicyConfig::default(),
                workspace: Some(ws),
                socket_name: Some(format!("disc-{}", Ulid::generate())),
                in_memory_store: false,
            },
        )
        .await
        .expect("daemon"),
    );

    let endpoint =
        IpcEndpoint::from_runtime_dir(&paths.run_dir(), &format!("disc-{}", Ulid::generate()));
    let (server, bound_ep, bound_tok) = service
        .bind_ipc(Some(endpoint), Some(AuthToken::generate()))
        .expect("bind");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, _events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Desktop)
        .await
        .expect("connect");

    // 1. OpenAI-compatible auto-sync on provider.upsert
    let openai_mock = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer sk-auto"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                { "id": "text-embedding-3-small" },
                { "id": "gpt-4o" },
                { "id": "o3-mini" }
            ]
        })))
        .mount(&openai_mock)
        .await;

    let ep_openai: ProviderEndpointDto = client
        .call::<ProviderUpsert>(ProviderUpsertParams {
            id: "openai".to_owned(),
            kind: "open_ai_compat".to_owned(),
            base_url: Some(format!("{}/v1", openai_mock.uri())),
            api_key: Some("sk-auto".to_owned()),
            is_local: false,
            default_model: None,
            models: vec![],
            auto_sync: true,
        })
        .await
        .expect("upsert openai");
    assert!(ep_openai.healthy);
    assert_eq!(ep_openai.models, vec!["gpt-4o", "o3-mini"]);
    assert_eq!(ep_openai.default_model.as_deref(), Some("gpt-4o"));

    // Verify SQLite persisted synced models and auto-picked default_model.
    let stored = service
        .store()
        .list_endpoints()
        .await
        .expect("list endpoints");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].models_json, json!(["gpt-4o", "o3-mini"]));
    assert_eq!(stored[0].routing_json["default_model"], "gpt-4o");

    // 2. provider.sync_models updates models after server list changes
    openai_mock.reset().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "gpt-4.1" }, { "id": "gpt-4o" }]
        })))
        .mount(&openai_mock)
        .await;

    let synced: ProviderSyncModelsResult = client
        .call::<ProviderSyncModels>(ProviderSyncModelsParams {
            id: "openai".to_owned(),
        })
        .await
        .expect("provider.sync_models");
    assert_eq!(synced.discovered, 2);
    assert_eq!(synced.provider.models, vec!["gpt-4.1", "gpt-4o"]);

    // 3. Anthropic & Gemini auto-sync
    let ant_mock = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("x-api-key", "sk-ant"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "claude-sonnet-4-5" }]
        })))
        .mount(&ant_mock)
        .await;

    let ep_ant: ProviderEndpointDto = client
        .call::<ProviderUpsert>(ProviderUpsertParams {
            id: "anthropic".to_owned(),
            kind: "anthropic".to_owned(),
            base_url: Some(ant_mock.uri()),
            api_key: Some("sk-ant".to_owned()),
            is_local: false,
            default_model: None,
            models: vec![],
            auto_sync: true,
        })
        .await
        .expect("upsert anthropic");
    assert_eq!(ep_ant.models, vec!["claude-sonnet-4-5"]);
    assert_eq!(ep_ant.default_model.as_deref(), Some("claude-sonnet-4-5"));

    let gem_mock = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1beta/models"))
        .and(header("x-goog-api-key", "AIza-gem"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "models": [
                {
                    "name": "models/gemini-2.5-pro",
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/text-embedding-004",
                    "supportedGenerationMethods": ["embedContent"]
                }
            ]
        })))
        .mount(&gem_mock)
        .await;

    let ep_gem: ProviderEndpointDto = client
        .call::<ProviderUpsert>(ProviderUpsertParams {
            id: "gemini".to_owned(),
            kind: "gemini".to_owned(),
            base_url: Some(gem_mock.uri()),
            api_key: Some("AIza-gem".to_owned()),
            is_local: false,
            default_model: None,
            models: vec![],
            auto_sync: true,
        })
        .await
        .expect("upsert gemini");
    assert_eq!(ep_gem.models, vec!["gemini-2.5-pro"]);
    assert_eq!(ep_gem.default_model.as_deref(), Some("gemini-2.5-pro"));

    // 4. provider.discover_local returns cleanly even when no local servers are running
    let _local = client
        .call::<ProviderDiscoverLocal>(EmptyParams {})
        .await
        .expect("provider.discover_local");

    // 5. model.scan_local parses GGUF header metadata + fit score and deduplicates re-scans
    let scan_1: ModelScanLocalResult = client
        .call::<ModelScanLocal>(ModelScanLocalParams {
            paths: vec![extra_models.clone()],
            include_default_dir: true,
        })
        .await
        .expect("model.scan_local 1");
    assert_eq!(scan_1.scanned.len(), 1);
    assert_eq!(scan_1.models.len(), 1);
    let m = &scan_1.models[0];
    assert_eq!(m.name.as_deref(), Some("Qwen2.5-Coder-7B"));
    assert_eq!(m.architecture.as_deref(), Some("qwen2"));
    assert_eq!(m.context_length, Some(32768));
    assert_eq!(m.quant.as_deref(), Some("Q4_K_M"));
    assert!(m.fit_verdict.is_some());
    assert!(m.total_required_bytes.is_some());

    let scan_2: ModelScanLocalResult = client
        .call::<ModelScanLocal>(ModelScanLocalParams {
            paths: vec![extra_models],
            include_default_dir: true,
        })
        .await
        .expect("model.scan_local 2");
    assert_eq!(scan_2.models.len(), 1);
    assert_eq!(scan_2.models[0].id, m.id);

    let listed: ModelListInstalledResult = client
        .call::<ModelListInstalled>(EmptyParams {})
        .await
        .expect("model.list_installed");
    assert_eq!(listed.models.len(), 1);
    assert_eq!(listed.models[0].name.as_deref(), Some("Qwen2.5-Coder-7B"));

    drop(client);
    service.shutdown().await;
    let _ = server_task.await;
}

#[tokio::test]
async fn e2e_workbench_git_stage_commit_workspace_files_and_isolated_side_question() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("axvel-home");
    let ws = tmp.path().join("ws");
    let outside = tmp.path().join("secret.txt");
    fs::create_dir_all(ws.join("src")).expect("mkdir ws");
    fs::write(&outside, "outside secret").expect("write outside");
    fs::write(ws.join(".gitignore"), "*.tmp\n").expect("write gitignore");
    fs::write(ws.join("ignored.tmp"), "ignored").expect("write ignored");
    fs::write(ws.join("src/lib.rs"), "pub fn v() -> i32 { 1 }\n").expect("write lib.rs");

    let init_out = std::process::Command::new("git")
        .args(["-C", &ws.to_string_lossy(), "init"])
        .output()
        .expect("git init");
    assert!(init_out.status.success());
    let _ = std::process::Command::new("git")
        .args([
            "-C",
            &ws.to_string_lossy(),
            "config",
            "user.email",
            "test@axvel.local",
        ])
        .output();
    let _ = std::process::Command::new("git")
        .args([
            "-C",
            &ws.to_string_lossy(),
            "config",
            "user.name",
            "Axvel Test",
        ])
        .output();
    let _ = std::process::Command::new("git")
        .args(["-C", &ws.to_string_lossy(), "add", "."])
        .output();
    let _ = std::process::Command::new("git")
        .args(["-C", &ws.to_string_lossy(), "commit", "-m", "init"])
        .output();

    // Modify file so working tree diff + stage + commit can run over IPC.
    fs::write(ws.join("src/lib.rs"), "pub fn v() -> i32 { 42 }\n").expect("modify lib.rs");

    let mock = Arc::new(MockProvider::new(
        "mock-side",
        vec![ScriptedResponse::Events(vec![
            ChatEvent::TextDelta("42 is the answer.".to_owned()),
            ChatEvent::Done {
                stop_reason: StopReason::EndTurn,
            },
        ])],
    ));
    let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));
    router.upsert(
        EndpointConfig {
            id: "mock-side".to_owned(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: true,
            default_model: Some("mock-mini".to_owned()),
            models: vec!["mock-mini".to_owned()],
        },
        mock.clone(),
    );

    let paths = AxvelPaths::from_root(home);
    let service = Arc::new(
        DaemonService::new(
            paths.clone(),
            AxvelConfig::default(),
            DaemonOptions {
                router: Some(router),
                secrets: Some(Arc::new(MemorySecretStore::new())),
                policy: PolicyConfig::default(),
                workspace: Some(ws.clone()),
                socket_name: Some(format!("wb-{}", Ulid::generate())),
                in_memory_store: true,
            },
        )
        .await
        .expect("daemon"),
    );

    let endpoint =
        IpcEndpoint::from_runtime_dir(&paths.run_dir(), &format!("wb-{}", Ulid::generate()));
    let (server, bound_ep, bound_tok) = service
        .bind_ipc(Some(endpoint), Some(AuthToken::generate()))
        .expect("bind");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, _events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Desktop)
        .await
        .expect("connect");

    // 1. workspace.list_files respects .gitignore and lists src/lib.rs
    let listed = client
        .call::<WorkspaceListFiles>(WorkspaceListFilesParams {
            workspace: ws.clone(),
            query: None,
            limit: Some(100),
        })
        .await
        .expect("workspace.list_files");
    assert!(listed.files.iter().any(|f| f.path == "src/lib.rs"));
    assert!(!listed.files.iter().any(|f| f.path == "ignored.tmp"));

    // 2. workspace.read_file reads valid files and rejects traversal
    let read_ok = client
        .call::<WorkspaceReadFile>(WorkspaceReadFileParams {
            workspace: ws.clone(),
            path: "src/lib.rs".to_owned(),
            start_line: None,
            end_line: None,
        })
        .await
        .expect("workspace.read_file");
    assert_eq!(read_ok.language.as_deref(), Some("rust"));
    assert!(read_ok.content.contains("42"));

    let traversal_err = client
        .call::<WorkspaceReadFile>(WorkspaceReadFileParams {
            workspace: ws.clone(),
            path: "../secret.txt".to_owned(),
            start_line: None,
            end_line: None,
        })
        .await
        .expect_err("traversal should fail");
    assert!(
        matches!(
            traversal_err,
            axvel_ipc::IpcError::Rpc {
                code: axvel_protocol::jsonrpc::error_codes::POLICY_DENIED,
                ..
            }
        ),
        "expected POLICY_DENIED, got {traversal_err:?}"
    );

    // 3. git.diff -> git.stage -> git.commit
    let diff = client
        .call::<GitDiff>(GitDiffParams {
            workspace: ws.clone(),
        })
        .await
        .expect("git.diff");
    assert_eq!(diff.files.len(), 1);
    assert!(!diff.files[0].staged);
    assert!(diff.files[0].unstaged);

    let staged = client
        .call::<GitStage>(GitStageParams {
            workspace: ws.clone(),
            paths: vec!["src/lib.rs".to_owned()],
            unstage: false,
            all: false,
        })
        .await
        .expect("git.stage");
    assert_eq!(staged.status.staged_count, 1);

    let committed = client
        .call::<GitCommit>(GitCommitParams {
            workspace: ws.clone(),
            message: "feat: return 42".to_owned(),
            stage_all: false,
        })
        .await
        .expect("git.commit");
    assert!(!committed.commit_oid.is_empty());
    assert!(!committed.status.dirty);

    // 4. side_question.ask answers directly without appending to main session messages
    let session = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws.clone(),
            mode: SessionMode::Auto,
            title: Some("Main Session".to_owned()),
            profile: None,
        })
        .await
        .expect("session.create");

    let sq = client
        .call::<SideQuestionAsk>(SideQuestionAskParams {
            prompt: "What does v() return?".to_owned(),
            history: vec![],
            profile: None,
            workspace: Some(ws.clone()),
        })
        .await
        .expect("side_question.ask");
    assert_eq!(sq.answer, "42 is the answer.");
    assert_eq!(sq.model, "mock-mini");

    let msgs = client
        .call::<SessionMessages>(SessionMessagesParams {
            session_id: session.id,
        })
        .await
        .expect("session.messages");
    assert!(
        msgs.messages.is_empty(),
        "side question must not append turns to main session"
    );

    drop(client);
    service.shutdown().await;
    let _ = server_task.await;
}

#[tokio::test]
async fn e2e_terminal_pty_create_write_output_and_close() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("axvel-home");
    let ws = tmp.path().join("workspace");
    fs::create_dir_all(&ws).expect("mkdir ws");

    let paths = AxvelPaths::from_root(home);
    let service = Arc::new(
        DaemonService::new(
            paths.clone(),
            AxvelConfig::default(),
            DaemonOptions {
                router: None,
                secrets: Some(Arc::new(MemorySecretStore::new())),
                policy: PolicyConfig::default(),
                workspace: Some(ws.clone()),
                socket_name: Some(format!("term-e2e-{}", Ulid::generate())),
                in_memory_store: true,
            },
        )
        .await
        .expect("daemon service"),
    );

    let endpoint =
        IpcEndpoint::from_runtime_dir(&paths.run_dir(), &format!("term-e2e-{}", Ulid::generate()));
    let (server, bound_ep, bound_tok) = service
        .bind_ipc(Some(endpoint), Some(AuthToken::generate()))
        .expect("bind");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, mut events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Desktop)
        .await
        .expect("connect");

    client
        .call::<EventsSubscribe>(EventsSubscribeParams {
            topics: vec![EventTopic::TerminalOutput, EventTopic::TerminalExit],
            session_id: None,
            since_seq: None,
        })
        .await
        .expect("events.subscribe");

    let created = client
        .call::<TerminalCreate>(TerminalCreateParams {
            workspace: ws.clone(),
            cwd: None,
            shell: None,
            cols: 100,
            rows: 30,
        })
        .await
        .expect("terminal.create");
    assert!(!created.id.is_empty());
    assert!(created.pid.is_some());

    let listed = client
        .call::<TerminalList>(EmptyParams {})
        .await
        .expect("terminal.list");
    assert_eq!(listed.terminals.len(), 1);
    assert_eq!(listed.terminals[0].id, created.id);
    assert!(listed.terminals[0].running);

    client
        .call::<TerminalResize>(TerminalResizeParams {
            id: created.id.clone(),
            cols: 120,
            rows: 36,
        })
        .await
        .expect("terminal.resize");

    #[cfg(target_os = "windows")]
    let command = "Write-Output 'DAEMON_TERM_E2E_OK'\r\n";
    #[cfg(not(target_os = "windows"))]
    let command = "echo DAEMON_TERM_E2E_OK\n";

    let mut captured = Vec::new();
    let mut command_sent = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);

    if cfg!(not(target_os = "windows")) {
        command_sent = true;
        client
            .call::<TerminalWrite>(TerminalWriteParams {
                id: created.id.clone(),
                data_b64: BASE64_STANDARD.encode(command.as_bytes()),
            })
            .await
            .expect("terminal.write");
    }

    loop {
        let ev = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("timed out waiting for terminal.output")
            .expect("event stream closed");
        if ev.topic != EventTopic::TerminalOutput {
            continue;
        }
        let payload: axvel_protocol::events::TerminalOutputData =
            serde_json::from_value(ev.data).expect("parse TerminalOutputData");
        if payload.id != created.id {
            continue;
        }
        let bytes = BASE64_STANDARD
            .decode(payload.data_b64.as_bytes())
            .expect("decode terminal.output data_b64");
        captured.extend_from_slice(&bytes);

        if bytes.windows(4).any(|w| w == b"\x1b[6n") {
            let _ = client
                .call::<TerminalWrite>(TerminalWriteParams {
                    id: created.id.clone(),
                    data_b64: BASE64_STANDARD.encode(b"\x1b[1;1R"),
                })
                .await;
        }

        let text = String::from_utf8_lossy(&captured);
        if !command_sent && (text.contains("PS ") || text.contains("> ") || text.contains("$ ")) {
            command_sent = true;
            client
                .call::<TerminalWrite>(TerminalWriteParams {
                    id: created.id.clone(),
                    data_b64: BASE64_STANDARD.encode(command.as_bytes()),
                })
                .await
                .expect("terminal.write");
        }
        if text.contains("DAEMON_TERM_E2E_OK") {
            break;
        }
    }

    let history = client
        .call::<TerminalHistory>(TerminalHistoryParams {
            id: created.id.clone(),
        })
        .await
        .expect("terminal.history");
    let history_bytes = BASE64_STANDARD
        .decode(history.data_b64.as_bytes())
        .expect("decode terminal.history");
    assert!(
        String::from_utf8_lossy(&history_bytes).contains("DAEMON_TERM_E2E_OK"),
        "expected marker in terminal.history"
    );

    let closed = client
        .call::<TerminalClose>(TerminalCloseParams {
            id: created.id.clone(),
        })
        .await
        .expect("terminal.close");
    assert!(closed.ok);

    let listed_after = client
        .call::<TerminalList>(EmptyParams {})
        .await
        .expect("terminal.list after close");
    assert!(listed_after.terminals.is_empty());

    drop(client);
    service.shutdown().await;
    let _ = server_task.await;
}

#[tokio::test]
async fn e2e_auto_titles_default_session_on_first_turn_and_prunes_empty_orphans() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("axvel-home");
    let ws = tmp.path().join("Axvel");
    fs::create_dir_all(&ws).expect("mkdir ws");

    let mock = Arc::new(MockProvider::new(
        "mock-local",
        vec![
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Done 1.".to_owned()),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Done 2.".to_owned()),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Done 3.".to_owned()),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Done 4.".to_owned()),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
        ],
    ));

    let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));
    router.upsert(
        EndpointConfig {
            id: "mock-local".to_owned(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: true,
            default_model: Some("mock-1".to_owned()),
            models: vec!["mock-1".to_owned()],
        },
        mock,
    );

    let paths = AxvelPaths::from_root(home.clone());
    let service = Arc::new(
        DaemonService::new(
            paths.clone(),
            AxvelConfig::default(),
            DaemonOptions {
                router: Some(router.clone()),
                secrets: Some(Arc::new(MemorySecretStore::new())),
                policy: PolicyConfig {
                    approve_policy: ApprovePolicy::Auto,
                    rules: Vec::new(),
                },
                workspace: Some(ws.clone()),
                socket_name: Some(format!("autotitle-{}", Ulid::generate())),
                in_memory_store: false,
            },
        )
        .await
        .expect("daemon service"),
    );

    let endpoint =
        IpcEndpoint::from_runtime_dir(&paths.run_dir(), &format!("autotitle-{}", Ulid::generate()));
    let (server, bound_ep, bound_tok) = service
        .bind_ipc(Some(endpoint), Some(AuthToken::generate()))
        .expect("bind ipc");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, mut events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Desktop)
        .await
        .expect("connect");

    let _sub = client
        .call::<EventsSubscribe>(EventsSubscribeParams {
            topics: vec![],
            session_id: None,
            since_seq: Some(0),
        })
        .await
        .expect("subscribe");

    // 1. Default workspace-named session (`title: None`) gets auto-titled on first turn.submit.
    let ws_named = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws.clone(),
            mode: SessionMode::Auto,
            title: None,
            profile: None,
        })
        .await
        .expect("create ws_named");
    assert_eq!(ws_named.title, "Axvel");

    let _t1 = client
        .call::<TurnSubmit>(TurnSubmitParams {
            session_id: ws_named.id.clone(),
            input: vec![ContentPart::Text {
                text: "## Fix duplicate\n  sessions in sidebar".to_owned(),
            }],
        })
        .await
        .expect("turn 1");

    let mut saw_updated_1 = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let ev = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("timeout turn 1")
            .expect("events closed");
        if ev.session_id.as_ref() != Some(&ws_named.id) {
            continue;
        }
        if ev.topic == EventTopic::SessionUpdated {
            let data: SessionUpdatedData =
                serde_json::from_value(ev.data).expect("parse session.updated");
            assert_eq!(data.title, "Fix duplicate sessions in sidebar");
            saw_updated_1 = true;
        } else if ev.topic == EventTopic::TurnCompleted {
            break;
        }
    }
    assert!(saw_updated_1, "expected session.updated event");

    let fetched_1 = client
        .call::<SessionGet>(SessionGetParams {
            session_id: ws_named.id.clone(),
        })
        .await
        .expect("get ws_named");
    assert_eq!(fetched_1.title, "Fix duplicate sessions in sidebar");

    // Second turn must NOT overwrite the title.
    let _t1b = client
        .call::<TurnSubmit>(TurnSubmitParams {
            session_id: ws_named.id.clone(),
            input: vec![ContentPart::Text {
                text: "Completely different follow-up question".to_owned(),
            }],
        })
        .await
        .expect("turn 1b");
    loop {
        let ev = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("timeout turn 1b")
            .expect("events closed");
        if ev.session_id.as_ref() == Some(&ws_named.id) && ev.topic == EventTopic::TurnCompleted {
            break;
        }
    }
    let fetched_1b = client
        .call::<SessionGet>(SessionGetParams {
            session_id: ws_named.id.clone(),
        })
        .await
        .expect("get ws_named after 2nd turn");
    assert_eq!(fetched_1b.title, "Fix duplicate sessions in sidebar");

    // 2. `"New Session"` title gets auto-titled on first turn.submit.
    let new_sess = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws.clone(),
            mode: SessionMode::Auto,
            title: Some("New Session".to_owned()),
            profile: None,
        })
        .await
        .expect("create new_sess");

    let _t2 = client
        .call::<TurnSubmit>(TurnSubmitParams {
            session_id: new_sess.id.clone(),
            input: vec![ContentPart::Text {
                text: "Refactor IPC reconnect backoff".to_owned(),
            }],
        })
        .await
        .expect("turn 2");

    let mut saw_updated_2 = false;
    loop {
        let ev = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("timeout turn 2")
            .expect("events closed");
        if ev.session_id.as_ref() != Some(&new_sess.id) {
            continue;
        }
        if ev.topic == EventTopic::SessionUpdated {
            let data: SessionUpdatedData =
                serde_json::from_value(ev.data).expect("parse session.updated 2");
            assert_eq!(data.title, "Refactor IPC reconnect backoff");
            saw_updated_2 = true;
        } else if ev.topic == EventTopic::TurnCompleted {
            break;
        }
    }
    assert!(saw_updated_2);

    // 3. Explicit custom title is preserved.
    let custom_sess = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws.clone(),
            mode: SessionMode::Auto,
            title: Some("Custom Pinned Title".to_owned()),
            profile: None,
        })
        .await
        .expect("create custom_sess");
    let _t3 = client
        .call::<TurnSubmit>(TurnSubmitParams {
            session_id: custom_sess.id.clone(),
            input: vec![ContentPart::Text {
                text: "Should not overwrite custom title".to_owned(),
            }],
        })
        .await
        .expect("turn 3");
    loop {
        let ev = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("timeout turn 3")
            .expect("events closed");
        if ev.session_id.as_ref() == Some(&custom_sess.id) {
            assert_ne!(ev.topic, EventTopic::SessionUpdated);
            if ev.topic == EventTopic::TurnCompleted {
                break;
            }
        }
    }
    let fetched_custom = client
        .call::<SessionGet>(SessionGetParams {
            session_id: custom_sess.id.clone(),
        })
        .await
        .expect("get custom_sess");
    assert_eq!(fetched_custom.title, "Custom Pinned Title");

    // 4. Create orphan 0-message/0-turn sessions and prune via `session.prune_empty`.
    let orphan_1 = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws.clone(),
            mode: SessionMode::Auto,
            title: None,
            profile: None,
        })
        .await
        .expect("orphan 1");
    let orphan_2 = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws.clone(),
            mode: SessionMode::Auto,
            title: Some("New Session".to_owned()),
            profile: None,
        })
        .await
        .expect("orphan 2");

    let prune_res = client
        .call::<SessionPruneEmpty>(SessionPruneEmptyParams {
            workspace: Some(ws.clone()),
        })
        .await
        .expect("session.prune_empty");
    assert_eq!(prune_res.deleted, 2);

    let listed = client
        .call::<SessionList>(SessionListParams { workspace: None })
        .await
        .expect("session.list");
    let ids: Vec<_> = listed.sessions.iter().map(|s| &s.id).collect();
    assert!(!ids.contains(&&orphan_1.id));
    assert!(!ids.contains(&&orphan_2.id));
    assert!(ids.contains(&&ws_named.id));
    assert!(ids.contains(&&new_sess.id));
    assert!(ids.contains(&&custom_sess.id));

    // 5. Create another orphan and verify DaemonService::new startup prunes it automatically.
    let orphan_startup = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws.clone(),
            mode: SessionMode::Auto,
            title: None,
            profile: None,
        })
        .await
        .expect("orphan startup");

    drop(client);
    service.shutdown().await;
    let _ = server_task.await;

    let restarted = DaemonService::new(
        paths,
        AxvelConfig::default(),
        DaemonOptions {
            router: Some(router),
            secrets: Some(Arc::new(MemorySecretStore::new())),
            policy: PolicyConfig::default(),
            workspace: Some(ws.clone()),
            socket_name: Some(format!("autotitle-restart-{}", Ulid::generate())),
            in_memory_store: false,
        },
    )
    .await
    .expect("restarted daemon service");

    let after_restart = restarted
        .store()
        .list_sessions(None)
        .await
        .expect("list after restart");
    let restart_ids: Vec<_> = after_restart.iter().map(|s| &s.id).collect();
    assert!(!restart_ids.contains(&&orphan_startup.id));
    assert_eq!(restart_ids.len(), 3);

    restarted.shutdown().await;
}

#[tokio::test]
async fn lsp_and_hooks_rpc_roundtrip() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("axvel_home");
    let ws = tmp.path().join("workspace");
    fs::create_dir_all(ws.join(".axvel")).expect("mkdir .axvel");
    fs::write(
        ws.join(".axvel").join("config.toml"),
        r#"
[[hooks.PostEdit]]
name = "ws-format-check"
command = ["echo", "ok"]
matcher = "**/*.rs"
timeout_ms = 2000
fail_mode = "open"
"#,
    )
    .expect("write ws hooks");

    let paths = AxvelPaths::from_root(root);
    let socket_name = format!("axvel-lsp-hooks-{}", Ulid::generate());
    let service = Arc::new(
        DaemonService::new(
            paths,
            AxvelConfig::default(),
            DaemonOptions {
                router: None,
                secrets: Some(Arc::new(MemorySecretStore::new())),
                policy: PolicyConfig::default(),
                workspace: Some(ws.clone()),
                socket_name: Some(socket_name),
                in_memory_store: true,
            },
        )
        .await
        .expect("daemon service"),
    );

    let (server, bound_ep, bound_tok) = service.bind_ipc(None, None).expect("bind_ipc");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, _events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Cli)
        .await
        .expect("connect");

    let lsp_status = client
        .call::<LspStatus>(LspStatusParams {
            workspace: Some(ws.clone()),
        })
        .await
        .expect("lsp.status");
    assert!(
        lsp_status
            .servers
            .iter()
            .any(|s| s.language_id == "rust" && s.command.contains("rust-analyzer"))
    );

    let diags = client
        .call::<LspDiagnostics>(LspDiagnosticsParams {
            workspace: ws.clone(),
            path: None,
        })
        .await
        .expect("lsp.diagnostics");
    assert_eq!(diags.total_errors, 0);
    assert!(diags.diagnostics.is_empty());

    let hooks = client
        .call::<HooksList>(HooksListParams {
            workspace: Some(ws.clone()),
        })
        .await
        .expect("hooks.list");
    assert_eq!(hooks.hooks.len(), 1);
    assert_eq!(hooks.hooks[0].name, "ws-format-check");
    assert_eq!(hooks.hooks[0].event, "PostEdit");
    assert_eq!(hooks.hooks[0].source, "workspace");

    drop(client);
    service.shutdown().await;
    let _ = server_task.await;
}

#[tokio::test]
async fn dirty_worktree_force_delete_and_usage_summary_rpc_roundtrip() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("axvel-home");
    let ws = tmp.path().join("repo");
    fs::create_dir_all(&ws).expect("mkdir repo");

    let run_git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&ws)
            .args(args)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&["init"]);
    run_git(&["config", "core.autocrlf", "false"]);
    run_git(&["config", "user.email", "test@axvel.local"]);
    run_git(&["config", "user.name", "Axvel Test"]);
    fs::write(ws.join("README.md"), "hello\n").expect("write README");
    run_git(&["add", "README.md"]);
    run_git(&["commit", "-m", "initial"]);

    let mock = Arc::new(MockProvider::new(
        "mock-usage",
        vec![
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "call_r".to_owned(),
                    name: "read_file".to_owned(),
                    arguments: json!({ "path": "README.md" }),
                },
                ChatEvent::Usage(TokenUsage {
                    prompt_tokens: 300,
                    completion_tokens: 20,
                    cached_prompt_tokens: 100,
                    ..TokenUsage::default()
                }),
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Read README.".to_owned()),
                ChatEvent::Usage(TokenUsage {
                    prompt_tokens: 420,
                    completion_tokens: 35,
                    cached_prompt_tokens: 300,
                    ..TokenUsage::default()
                }),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
        ],
    ));

    let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));
    router.upsert(
        EndpointConfig {
            id: "mock-usage".to_owned(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: true,
            default_model: Some("mock-usage-model".to_owned()),
            models: vec!["mock-usage-model".to_owned()],
        },
        mock,
    );

    let paths = AxvelPaths::from_root(home);
    let service = Arc::new(
        DaemonService::new(
            paths,
            AxvelConfig::default(),
            DaemonOptions {
                router: Some(router),
                secrets: Some(Arc::new(MemorySecretStore::new())),
                policy: PolicyConfig {
                    approve_policy: ApprovePolicy::Auto,
                    rules: Vec::new(),
                },
                workspace: Some(ws.clone()),
                socket_name: Some(format!("usage-wt-{}", Ulid::generate())),
                in_memory_store: false,
            },
        )
        .await
        .expect("daemon service"),
    );

    let (server, bound_ep, bound_tok) = service.bind_ipc(None, None).expect("bind_ipc");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, mut events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Cli)
        .await
        .expect("connect");

    // 1. Dirty worktree remove RPC: fail when force=false, succeed when force=true & delete_branch=true.
    let wt_created = client
        .call::<GitWorktreeCreate>(GitWorktreeCreateParams {
            workspace: ws.clone(),
            branch: "feat/dirty-rpc".to_owned(),
            base_ref: None,
            session_id: None,
        })
        .await
        .expect("git.worktree.create");
    fs::write(wt_created.worktree.path.join("untracked.txt"), "dirty\n")
        .expect("write untracked in worktree");

    let non_force = client
        .call::<GitWorktreeRemove>(GitWorktreeRemoveParams {
            workspace: ws.clone(),
            worktree_path: wt_created.worktree.path.clone(),
            force: false,
            delete_branch: false,
        })
        .await;
    assert!(non_force.is_err());
    assert!(wt_created.worktree.path.exists());

    let forced = client
        .call::<GitWorktreeRemove>(GitWorktreeRemoveParams {
            workspace: ws.clone(),
            worktree_path: wt_created.worktree.path.clone(),
            force: true,
            delete_branch: true,
        })
        .await
        .expect("force remove worktree");
    assert!(forced.ok);
    assert!(!wt_created.worktree.path.exists());

    let gs: GitStatusResult = client
        .call::<GitStatus>(GitStatusParams {
            workspace: ws.clone(),
        })
        .await
        .expect("git.status");
    assert!(!gs.branches.iter().any(|b| b == "feat/dirty-rpc"));

    // 2. Run a multi-step agent turn and verify normalized usage persistence + usage.summary RPC.
    let session = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws.clone(),
            mode: SessionMode::Direct,
            title: Some("Usage RPC Session".to_owned()),
            profile: None,
        })
        .await
        .expect("session create");

    client
        .call::<EventsSubscribe>(EventsSubscribeParams {
            topics: vec![],
            session_id: Some(session.id.clone()),
            since_seq: Some(0),
        })
        .await
        .expect("subscribe");

    let turn_res = client
        .call::<TurnSubmit>(TurnSubmitParams {
            session_id: session.id.clone(),
            input: vec![ContentPart::Text {
                text: "Read README.md".to_owned(),
            }],
        })
        .await
        .expect("turn submit");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let completed_usage = loop {
        let ev = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("timed out waiting for turn.completed")
            .expect("event stream closed");
        if ev.session_id.as_ref() == Some(&session.id) && ev.topic == EventTopic::TurnCompleted {
            break ev.data.get("usage").cloned();
        }
    };

    let emitted = completed_usage.expect("turn.completed must emit normalized usage");
    assert_eq!(emitted["input_tokens"].as_u64(), Some(720));
    assert_eq!(emitted["output_tokens"].as_u64(), Some(55));
    assert_eq!(emitted["cached_tokens"].as_u64(), Some(400));
    assert_eq!(emitted["total_tokens"].as_u64(), Some(775));
    assert_eq!(emitted["model"].as_str(), Some("mock-usage-model"));
    assert_eq!(emitted["provider_id"].as_str(), Some("mock-usage"));

    let summary = client
        .call::<UsageSummary>(UsageSummaryParams {
            session_id: Some(session.id.clone()),
            days: Some(7),
        })
        .await
        .expect("usage.summary");

    let sess = summary.session.expect("session summary");
    assert_eq!(sess.session_id, session.id);
    assert_eq!(sess.totals.turn_count, 1);
    assert_eq!(sess.totals.input_tokens, 720);
    assert_eq!(sess.totals.output_tokens, 55);
    assert_eq!(sess.totals.cached_tokens, 400);
    assert_eq!(sess.totals.total_tokens, 775);
    assert_eq!(sess.turns.len(), 1);
    assert_eq!(sess.turns[0].turn_id, turn_res.turn_id);
    assert_eq!(summary.today.total_tokens, 775);
    assert_eq!(summary.all_time.total_tokens, 775);
    assert_eq!(summary.by_model.len(), 1);
    assert_eq!(summary.by_model[0].model, "mock-usage-model");
    assert_eq!(summary.by_model[0].provider_id, "mock-usage");

    drop(client);
    service.shutdown().await;
    let _ = server_task.await;
}

#[tokio::test]
async fn e2e_orchestrator_plan_approval_execution_review_and_artifact_comments() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("axvel-home");
    let ws = tmp.path().join("workspace");
    fs::create_dir_all(ws.join("src")).expect("mkdir ws");
    fs::write(ws.join("src/lib.rs"), "pub fn val() -> i32 {\n    1\n}\n").expect("write lib.rs");

    let plan_json = json!({
        "title": "Multiply Value Plan",
        "markdown": "# Multiply Value Plan\n\n1. Update `src/lib.rs` to return `42`.\n2. Run read-only review.\n",
        "tasks": [
            {
                "id": "impl_val",
                "title": "Update val() to return 42",
                "description": "Edit src/lib.rs so val() returns 42.",
                "role": "coder",
                "deps": []
            },
            {
                "id": "review_val",
                "title": "Review updated val()",
                "description": "Verify src/lib.rs returns 42 cleanly.",
                "role": "reviewer",
                "deps": ["impl_val"]
            }
        ]
    });

    let mock = Arc::new(MockProvider::new(
        "mock-orch",
        vec![
            // 1. Planner emits structured DAG JSON.
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta(plan_json.to_string()),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
            // 2. Coder calls edit_file.
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "tc_orch_edit".to_owned(),
                    name: "edit_file".to_owned(),
                    arguments: json!({
                        "path": "src/lib.rs",
                        "blocks": [{
                            "search": "    1",
                            "replace": "    42"
                        }]
                    }),
                },
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            // 3. Coder finishes.
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Updated val() to return 42.".to_owned()),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
            // 4. Reviewer emits review report.
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta(
                    "STATUS: PASS\n\n# Review Report\n\n`src/lib.rs` now returns `42` cleanly."
                        .to_owned(),
                ),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
        ],
    ));

    let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));
    router.upsert(
        EndpointConfig {
            id: "mock-orch".to_owned(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: false,
            default_model: Some("mock-orch-cloud".to_owned()),
            models: vec!["mock-orch-cloud".to_owned()],
        },
        mock,
    );

    let paths = AxvelPaths::from_root(home);
    let service = Arc::new(
        DaemonService::new(
            paths.clone(),
            AxvelConfig::default(),
            DaemonOptions {
                router: Some(router),
                secrets: Some(Arc::new(MemorySecretStore::new())),
                policy: PolicyConfig {
                    approve_policy: ApprovePolicy::Auto,
                    rules: Vec::new(),
                },
                workspace: Some(ws.clone()),
                socket_name: Some(format!("e2e-orch-{}", Ulid::generate())),
                in_memory_store: false,
            },
        )
        .await
        .expect("daemon service"),
    );

    let token = AuthToken::generate();
    let endpoint =
        IpcEndpoint::from_runtime_dir(&paths.run_dir(), &format!("e2e-orch-{}", Ulid::generate()));
    let (server, bound_ep, bound_tok) = service
        .bind_ipc(Some(endpoint), Some(token))
        .expect("bind ipc");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, mut events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Desktop)
        .await
        .expect("connect ipc");

    let session = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws.clone(),
            mode: SessionMode::Orchestrate,
            title: Some("Orchestrator E2E".to_owned()),
            profile: None,
        })
        .await
        .expect("create session");

    client
        .call::<EventsSubscribe>(EventsSubscribeParams {
            since_seq: None,
            session_id: Some(session.id.clone()),
            topics: Vec::new(),
        })
        .await
        .expect("subscribe");

    let start_res = client
        .call::<OrchestratorStart>(OrchestratorStartParams {
            session_id: session.id.clone(),
            workspace: ws.clone(),
            goal: "Change val() to return 42 and review it".to_owned(),
            auto_approve_plan: Some(false),
            max_local_slots: Some(1),
            max_cloud_slots: Some(3),
        })
        .await
        .expect("orchestrator.start");
    let run_id = start_res.run.id.clone();

    // Wait until Planner completes and pauses at WaitingApproval.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut saw_artifact_created = false;
    loop {
        let ev = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("timed out waiting for waiting_approval")
            .expect("event stream closed");
        if ev.topic == EventTopic::ArtifactCreated {
            saw_artifact_created = true;
        }
        if ev.topic == EventTopic::OrchestratorRunUpdated {
            let payload: OrchestratorRunUpdatedData =
                serde_json::from_value(ev.data).expect("parse run_updated");
            if payload.run.id == run_id
                && payload.run.status == OrchestrationRunStatusDto::WaitingApproval
            {
                break;
            }
        }
    }
    assert!(saw_artifact_created, "expected artifact.created for plan");

    let runs_list = client
        .call::<OrchestratorList>(OrchestratorListParams {
            session_id: Some(session.id.clone()),
        })
        .await
        .expect("orchestrator.list");
    assert_eq!(runs_list.runs.len(), 1);
    let plan_art_id = runs_list.runs[0]
        .plan_artifact_id
        .clone()
        .expect("plan_artifact_id");

    let plan_doc = client
        .call::<ArtifactsGet>(ArtifactsGetParams {
            artifact_id: plan_art_id.clone(),
            version: None,
        })
        .await
        .expect("artifacts.get plan")
        .artifact;
    assert_eq!(plan_doc.kind, ArtifactKindDto::Plan);
    assert_eq!(plan_doc.status, ArtifactStatusDto::PendingReview);
    assert_eq!(plan_doc.version, 1);

    // Approve plan and wait for Coder + Reviewer completion.
    let approve_res = client
        .call::<OrchestratorApprovePlan>(OrchestratorApprovePlanParams {
            run_id: run_id.clone(),
        })
        .await
        .expect("orchestrator.approve_plan");
    assert_eq!(approve_res.run.status, OrchestrationRunStatusDto::Running);

    let deadline2 = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let ev = tokio::time::timeout_at(deadline2, events.recv())
            .await
            .expect("timed out waiting for completed run")
            .expect("event stream closed");
        if ev.topic == EventTopic::OrchestratorRunUpdated {
            let payload: OrchestratorRunUpdatedData =
                serde_json::from_value(ev.data).expect("parse run_updated");
            if payload.run.id == run_id
                && payload.run.status == OrchestrationRunStatusDto::Completed
            {
                break;
            }
        }
    }

    let final_get = client
        .call::<OrchestratorGet>(OrchestratorGetParams {
            run_id: run_id.clone(),
        })
        .await
        .expect("orchestrator.get");
    assert_eq!(final_get.run.status, OrchestrationRunStatusDto::Completed);
    assert!(
        final_get
            .nodes
            .iter()
            .all(|n| n.status == TaskNodeStatusDto::Completed)
    );
    assert_eq!(
        fs::read_to_string(ws.join("src/lib.rs")).expect("read edited file"),
        "pub fn val() -> i32 {\n    42\n}\n"
    );

    let listed_arts = client
        .call::<ArtifactsList>(ArtifactsListParams {
            session_id: None,
            run_id: Some(run_id.clone()),
        })
        .await
        .expect("artifacts.list")
        .artifacts;
    let review_art = listed_arts
        .iter()
        .find(|a| a.kind == ArtifactKindDto::ReviewReport)
        .expect("review_report artifact must exist");

    // Add inline comment, inspect, resolve, and update status.
    let cmt = client
        .call::<ArtifactsComment>(ArtifactsCommentParams {
            artifact_id: review_art.artifact_id.clone(),
            version: Some(1),
            line_start: Some(1),
            line_end: Some(2),
            section: Some("Review Report".to_owned()),
            author: Some("reviewer_ui".to_owned()),
            body: "Looks solid and clean.".to_owned(),
        })
        .await
        .expect("artifacts.comment")
        .comment;
    assert!(!cmt.resolved);

    let got_before = client
        .call::<ArtifactsGet>(ArtifactsGetParams {
            artifact_id: review_art.artifact_id.clone(),
            version: None,
        })
        .await
        .expect("artifacts.get review")
        .artifact;
    assert_eq!(got_before.comments.len(), 1);
    assert!(!got_before.comments[0].resolved);

    let resolved = client
        .call::<ArtifactsResolveComment>(ArtifactsResolveCommentParams {
            comment_id: cmt.comment_id.clone(),
            resolved: Some(true),
        })
        .await
        .expect("artifacts.resolve_comment")
        .comment;
    assert!(resolved.resolved);

    let status_res = client
        .call::<ArtifactsSetStatus>(ArtifactsSetStatusParams {
            artifact_id: review_art.artifact_id.clone(),
            status: ArtifactStatusDto::Approved,
        })
        .await
        .expect("artifacts.set_status")
        .artifact;
    assert_eq!(status_res.status, ArtifactStatusDto::Approved);

    drop(client);
    service.shutdown().await;
    let _ = server_task.await;
}
