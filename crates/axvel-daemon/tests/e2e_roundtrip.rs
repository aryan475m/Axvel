//! End-to-end integration tests:
//! Client -> IPC Daemon -> Agent Loop -> MockProvider -> axvel-code Patch -> SQLite Persistence.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use axvel_agent::{ApprovePolicy, PolicyConfig};
use axvel_core::{AxvelConfig, AxvelPaths};
use axvel_daemon::{DaemonOptions, DaemonService};
use axvel_inference::providers::{
    ChatEvent, EndpointConfig, EndpointKind, MockProvider, ProviderRouter, RoutingPolicy,
    ScriptedResponse, StopReason, TokenUsage,
};
use axvel_ipc::{AuthToken, IpcClient, IpcEndpoint};
use axvel_protocol::events::{ApprovalRequestedData, EventTopic};
use axvel_protocol::hw::HardwareSnapshot;
use axvel_protocol::methods::{
    ApprovalDecision, ApprovalRespond, ApprovalRespondParams, ApprovalScope, CheckpointList,
    CheckpointListParams, ClientKind, CodeRepoMap, CodeRepoMapParams, ContentPart, DaemonDoctor,
    EmptyParams, EventsSubscribe, EventsSubscribeParams, HwSnapshot, ModelRecommend,
    ModelRecommendParams, SessionCreate, SessionCreateParams, SessionMode, TurnSubmit,
    TurnSubmitParams,
};
use serde_json::json;
use tempfile::TempDir;
use ulid::Ulid;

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
