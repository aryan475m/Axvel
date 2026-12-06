//! Acceptance tests for 3-tier context prefix byte-stability, LRU tail budget eviction,
//! schema-validated compaction (+ retry), lossless `recall`, and direct vs plan agent loops.

use std::collections::HashMap;
use std::fs;
use std::sync::{Arc, RwLock};

use axvel_agent::{
    AgentRunner, ApprovalBroker, ApprovePolicy, ContextEngine, PolicyConfig, PolicyEngine,
    SkillRegistry, ToolRegistry, capture_workspace_snapshot, diff_workspace_against_snapshot,
    format_host_environment_block,
};
use axvel_core::config::ContextConfig;
use axvel_core::{BlobStore, EventBus, Store};
use axvel_inference::providers::{
    ChatEvent, EndpointConfig, EndpointKind, Message, MockProvider, ProviderRouter, Role,
    RoutingPolicy, ScriptedResponse, StopReason, TokenUsage,
};
use axvel_protocol::events::EventTopic;
use axvel_protocol::methods::{ContentPart, RewindScope, SessionMode};
use serde_json::json;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

#[test]
fn prefix_byte_stability_and_lru_slice_eviction() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path();
    fs::write(ws.join("AGENTS.md"), "Workspace rules").expect("write AGENTS.md");
    fs::create_dir_all(ws.join("src")).expect("mkdir");
    fs::write(ws.join("src/lib.rs"), "pub fn alpha() -> i32 { 1 }\n").expect("write lib.rs");

    let registry = ToolRegistry::standard();
    let cfg = ContextConfig {
        compact_at_pct: 75,
        hard_ceiling_pct: 90,
        keep_recent_turns: 2,
        context_window: 1300,
        repo_map_budget_tokens: 200,
        spill_threshold_bytes: 4096,
        max_steps_per_turn: 10,
        max_self_heal_retries: 3,
    };

    let mut ctx =
        ContextEngine::initialize(ws, SessionMode::Direct, cfg, registry.specs(), &[], &[]);

    let req1 = ctx.build_request("mock-model", None, 512, 0.2);
    let initial_hash = ctx.stable_prefix_hash();
    let initial_prefix_bytes = serde_json::to_vec(&req1.messages[0]).expect("serialize tier1");
    let initial_tools_bytes = serde_json::to_vec(&*req1.tools).expect("serialize tools");

    // Simulate multi-turn work + file modification + repo delta + file slice insertion.
    ctx.begin_turn(1);
    ctx.push_turn_message(1, Message::text(Role::User, "Read lib.rs"));
    ctx.push_turn_message(2, Message::text(Role::Assistant, "Modifying lib.rs"));
    fs::write(ws.join("src/lib.rs"), "pub fn beta() -> i32 { 2 }\n").expect("mutate lib.rs");
    ctx.record_repo_delta(&ws.join("src/lib.rs"));

    ctx.upsert_file_slice("src/old.rs".into(), "a".repeat(2500), 1);
    ctx.upsert_file_slice("src/recent.rs".into(), "b".repeat(400), 3);

    let req2 = ctx.build_request("mock-model", None, 512, 0.2);
    assert_eq!(ctx.stable_prefix_hash(), initial_hash);
    assert_eq!(
        serde_json::to_vec(&req2.messages[0]).expect("serialize tier1 turn 2"),
        initial_prefix_bytes
    );
    assert_eq!(
        serde_json::to_vec(&*req2.tools).expect("serialize tools turn 2"),
        initial_tools_bytes
    );

    // LRU eviction should evict `src/old.rs` (turn 1) before `src/recent.rs` (turn 3).
    let evicted = ctx.enforce_tail_budget();
    assert!(evicted >= 1);
    let req3 = ctx.build_request("mock-model", None, 512, 0.2);
    let tail_joined: String = req3.messages[1..]
        .iter()
        .map(Message::joined_text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!tail_joined.contains("src/old.rs"));
    assert!(tail_joined.contains("src/recent.rs"));
}

#[tokio::test]
async fn compaction_retries_invalid_json_and_preserves_lossless_recall() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&ws).expect("mkdir");
    let store = Store::open_in_memory().await.expect("store");
    let session = store
        .create_session(&ws, "compact test", SessionMode::Direct, None)
        .await
        .expect("session");

    let cfg = ContextConfig {
        compact_at_pct: 75,
        hard_ceiling_pct: 90,
        keep_recent_turns: 1,
        context_window: 2048,
        repo_map_budget_tokens: 256,
        spill_threshold_bytes: 4096,
        max_steps_per_turn: 10,
        max_self_heal_retries: 3,
    };
    let registry = ToolRegistry::standard();
    let mut ctx =
        ContextEngine::initialize(&ws, SessionMode::Direct, cfg, registry.specs(), &[], &[]);

    for t in 1..=3 {
        let u = store
            .append_message(
                &session.id,
                None,
                "user",
                serde_json::to_value(Message::text(Role::User, format!("Turn {t} question")))
                    .expect("json"),
                20,
                "tail",
            )
            .await
            .expect("append user");
        let a = store
            .append_message(
                &session.id,
                None,
                "assistant",
                serde_json::to_value(Message::text(Role::Assistant, format!("Turn {t} answer")))
                    .expect("json"),
                20,
                "tail",
            )
            .await
            .expect("append assistant");
        ctx.begin_turn(t);
        ctx.push_turn_message(
            u.seq,
            Message::text(Role::User, format!("Turn {t} question")),
        );
        ctx.push_turn_message(
            a.seq,
            Message::text(Role::Assistant, format!("Turn {t} answer")),
        );
    }

    // Attempt 1 returns invalid JSON missing fields; attempt 2 returns valid schema JSON.
    let valid_summary = json!({
        "goals": ["Keep prefix stable"],
        "constraints": ["No unwrap"],
        "decisions": [{ "decision": "Use SQLite", "why": "Single writer" }],
        "files": [{ "path": "src/lib.rs", "status": "read", "summary": "Checked helpers" }],
        "open_tasks": ["Finish tests"],
        "test_status": "passing",
        "known_errors": [],
        "recall_pointers": [{ "from_seq": 1, "to_seq": 4, "topic": "Turns 1-2" }]
    });

    let mock = MockProvider::new(
        "compactor",
        vec![
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("{\"goals\": [\"incomplete\"]}".to_owned()),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta(valid_summary.to_string()),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
        ],
    );

    let cancel = CancellationToken::new();
    let rec = ctx
        .compact(&mock, "mock-router", &store, &session.id, &[], &[], &cancel)
        .await
        .expect("compaction succeeds after retry");

    assert_eq!(mock.recorded_requests().len(), 2);
    assert_eq!(rec.upto_seq, 4);
    assert_eq!(ctx.tail_turn_count(), 1);
    assert!(ctx.compaction().is_some());

    // Recall can still retrieve the compacted SQLite messages 1..=4.
    let recalled = store
        .list_messages_in_range(&session.id, 1, 4)
        .await
        .expect("recall");
    assert_eq!(recalled.len(), 4);
}

#[tokio::test]
async fn agent_loop_plan_mode_blocks_mutations_and_direct_mode_patches() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(ws.join("src")).expect("mkdir");
    fs::write(ws.join("src/lib.rs"), "pub fn val() -> i32 { 1 }\n").expect("write lib.rs");

    let store = Store::open_in_memory().await.expect("store");
    let blobs = BlobStore::new(tmp.path().join("blobs")).expect("blobs");
    let bus = EventBus::new(store.clone(), 500);

    let mock = Arc::new(MockProvider::new(
        "mock",
        vec![
            // Turn 1 (Plan mode): attempts edit_file -> blocked by Plan guard -> returns plan text.
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "tc_1".to_owned(),
                    name: "edit_file".to_owned(),
                    arguments: json!({
                        "path": "src/lib.rs",
                        "blocks": [{ "search": "1", "replace": "99" }]
                    }),
                },
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Plan: update val() to return 99.".to_owned()),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
            // Turn 2 (Direct mode): reads + edits src/lib.rs -> completes.
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "tc_2".to_owned(),
                    name: "edit_file".to_owned(),
                    arguments: json!({
                        "path": "src/lib.rs",
                        "blocks": [{ "search": "1", "replace": "99" }]
                    }),
                },
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Updated val() to 99.".to_owned()),
                ChatEvent::Usage(TokenUsage {
                    prompt_tokens: 100,
                    completion_tokens: 12,
                    cached_prompt_tokens: 80,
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
            id: "mock".to_owned(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: true,
            default_model: Some("mock-1".to_owned()),
            models: vec!["mock-1".to_owned()],
        },
        mock.clone(),
    );

    let policy = Arc::new(RwLock::new(PolicyEngine::new(PolicyConfig {
        approve_policy: ApprovePolicy::Auto,
        rules: Vec::new(),
    })));

    let runner = AgentRunner::new(
        store.clone(),
        blobs,
        bus,
        router,
        policy,
        Arc::new(ApprovalBroker::new()),
        Arc::new(RwLock::new(
            SkillRegistry::load_from_roots(vec![]).expect("skills"),
        )),
        Arc::new(axvel_agent::McpHost::new()),
        Arc::new(ToolRegistry::standard()),
        ContextConfig::default(),
    );

    // Plan mode session refuses edit_file.
    let plan_session = store
        .create_session(&ws, "plan", SessionMode::Plan, None)
        .await
        .expect("plan session");
    let plan_turn = runner
        .run_turn(
            &plan_session.id,
            vec![ContentPart::Text {
                text: "Edit val to 99".to_owned(),
            }],
        )
        .await
        .expect("plan turn");
    assert_eq!(plan_turn.status, "completed");
    assert_eq!(
        fs::read_to_string(ws.join("src/lib.rs")).expect("read"),
        "pub fn val() -> i32 { 1 }\n"
    );

    // Direct mode session applies edit_file.
    let direct_session = store
        .create_session(&ws, "direct", SessionMode::Direct, None)
        .await
        .expect("direct session");
    let direct_turn = runner
        .run_turn(
            &direct_session.id,
            vec![ContentPart::Text {
                text: "Apply edit".to_owned(),
            }],
        )
        .await
        .expect("direct turn");
    assert_eq!(direct_turn.status, "completed");
    assert_eq!(
        fs::read_to_string(ws.join("src/lib.rs")).expect("read patched"),
        "pub fn val() -> i32 { 99 }\n"
    );
    let tcs = store
        .list_tool_calls(&direct_turn.id)
        .await
        .expect("tool calls");
    assert_eq!(tcs.len(), 1);
    assert!(tcs[0].ok);
}

#[tokio::test]
async fn auto_mode_planner_to_executor_and_snapshot_diff_rewind() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(ws.join("src")).expect("mkdir");
    fs::write(ws.join("src/lib.rs"), "pub fn num() -> i32 { 1 }\n").expect("write initial");

    let store = Store::open_in_memory().await.expect("store");
    let blobs = BlobStore::new(tmp.path().join("blobs")).expect("blobs");
    let bus = EventBus::new(store.clone(), 500);

    let planner = Arc::new(MockProvider::new(
        "planner-ep",
        vec![ScriptedResponse::Events(vec![
            ChatEvent::TextDelta(
                "## Execution Plan\n1. Read src/lib.rs\n2. Update num() to 7".to_owned(),
            ),
            ChatEvent::Done {
                stop_reason: StopReason::EndTurn,
            },
        ])],
    ));
    let executor = Arc::new(MockProvider::new(
        "executor-ep",
        vec![
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "call_edit".to_owned(),
                    name: "edit_file".to_owned(),
                    arguments: json!({
                        "path": "src/lib.rs",
                        "blocks": [{
                            "search": "pub fn num() -> i32 { 1 }",
                            "replace": "pub fn num() -> i32 { 7 }"
                        }]
                    }),
                },
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Updated num() to 7.".to_owned()),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
        ],
    ));

    let mut role_map = HashMap::new();
    role_map.insert("planner".to_owned(), "planner-ep::plan-m".to_owned());
    role_map.insert("executor".to_owned(), "executor-ep::exec-m".to_owned());
    let router = Arc::new(ProviderRouter::new(RoutingPolicy::RoleMap(role_map)));
    router.upsert(
        EndpointConfig {
            id: "planner-ep".to_owned(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: false,
            default_model: Some("plan-m".to_owned()),
            models: vec!["plan-m".to_owned()],
        },
        planner.clone(),
    );
    router.upsert(
        EndpointConfig {
            id: "executor-ep".to_owned(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: true,
            default_model: Some("exec-m".to_owned()),
            models: vec!["exec-m".to_owned()],
        },
        executor.clone(),
    );

    let policy = Arc::new(RwLock::new(PolicyEngine::new(PolicyConfig {
        approve_policy: ApprovePolicy::Auto,
        rules: Vec::new(),
    })));

    let runner = AgentRunner::new(
        store.clone(),
        blobs.clone(),
        bus.clone(),
        router,
        policy,
        Arc::new(ApprovalBroker::new()),
        Arc::new(RwLock::new(
            SkillRegistry::load_from_roots(vec![]).expect("skills"),
        )),
        Arc::new(axvel_agent::McpHost::new()),
        Arc::new(ToolRegistry::standard()),
        ContextConfig::default(),
    );

    let session = store
        .create_session(
            &ws,
            "auto-test",
            SessionMode::Auto,
            Some("orchestrator".to_owned()),
        )
        .await
        .expect("create session");

    let turn = runner
        .run_turn(
            &session.id,
            vec![ContentPart::Text {
                text: "Implement the multi-file update to num()".to_owned(),
            }],
        )
        .await
        .expect("auto turn");
    assert_eq!(turn.status, "completed");
    assert_eq!(planner.recorded_requests().len(), 1);
    assert_eq!(executor.recorded_requests().len(), 2);
    assert_eq!(
        fs::read_to_string(ws.join("src/lib.rs")).expect("read patched"),
        "pub fn num() -> i32 { 7 }\n"
    );

    // Check ArtifactUpdated was emitted for the Execution Plan.
    let events = store
        .query_events_since(
            0,
            Some(session.id.clone()),
            vec![EventTopic::ArtifactUpdated],
            50,
        )
        .await
        .expect("events");
    assert_eq!(events.len(), 1);

    // Diff session should report src/lib.rs modified (+1 -1).
    let diff = runner
        .diff_session(&session.id, None, None)
        .await
        .expect("diff session");
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].path, "src/lib.rs");
    assert_eq!(diff.total_added, 1);
    assert_eq!(diff.total_removed, 1);

    // Direct snapshot diff helper check with added file.
    let snap1 = capture_workspace_snapshot(&ws, &blobs).expect("snap1");
    fs::write(ws.join("src/extra.rs"), "pub fn extra() {}\n").expect("extra");
    let snap_diff = diff_workspace_against_snapshot(&ws, &blobs, &snap1, None).expect("snap diff");
    assert_eq!(snap_diff.files.len(), 1);
    assert_eq!(snap_diff.files[0].status, "added");

    // Rewind `Both` to the pre-turn checkpoint restores both code and chat, and creates `pre_rewind`.
    let cps = store.list_checkpoints(&session.id).await.expect("cps");
    let pre_turn_cp = &cps[0];
    runner
        .rewind(&session.id, &pre_turn_cp.id, RewindScope::Both)
        .await
        .expect("rewind both");

    assert_eq!(
        fs::read_to_string(ws.join("src/lib.rs")).expect("restored"),
        "pub fn num() -> i32 { 1 }\n"
    );
    assert!(!ws.join("src/extra.rs").exists());
    let msgs_after = store
        .list_messages(&session.id, 0, 100)
        .await
        .expect("msgs after rewind");
    assert!(msgs_after.is_empty());

    let cps_after = store
        .list_checkpoints(&session.id)
        .await
        .expect("cps after");
    assert!(cps_after.iter().any(|c| c.kind == "pre_rewind"));
}

#[test]
fn host_environment_block_is_in_frozen_prefix_and_deterministic() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path();
    fs::create_dir_all(ws.join("src")).expect("mkdir");
    fs::write(ws.join("src/lib.rs"), "pub fn ping() {}\n").expect("write lib.rs");

    let registry = ToolRegistry::standard();
    let cfg = ContextConfig::default();

    let mut ctx1 = ContextEngine::initialize(
        ws,
        SessionMode::Auto,
        cfg.clone(),
        registry.specs(),
        &[],
        &[],
    );
    let ctx2 = ContextEngine::initialize(ws, SessionMode::Auto, cfg, registry.specs(), &[], &[]);

    let prefix1 = ctx1.frozen_prefix();
    let prefix2 = ctx2.frozen_prefix();
    assert_eq!(prefix1.prefix_hash, prefix2.prefix_hash);

    let system_text = prefix1.system_message.joined_text();
    assert!(system_text.contains("## Host Environment"));
    assert!(system_text.contains(&format!("- OS: `{}`", std::env::consts::OS)));
    assert!(system_text.contains(&format!("- Architecture: `{}`", std::env::consts::ARCH)));
    assert!(system_text.contains("read_file"));
    assert!(system_text.contains("edit_file"));
    assert!(system_text.contains("write_file"));
    assert!(system_text.contains("list_dir"));
    assert!(system_text.contains("search"));
    assert!(system_text.contains("Prefer built-in workspace tools"));

    let initial_hash = ctx1.stable_prefix_hash();
    ctx1.begin_turn(1);
    ctx1.push_turn_message(1, Message::text(Role::User, "List files"));
    ctx1.push_turn_message(2, Message::text(Role::Assistant, "Using list_dir"));
    assert_eq!(ctx1.stable_prefix_hash(), initial_hash);
}

#[test]
fn windows_host_environment_warns_against_unix_shell_patterns() {
    let block = format_host_environment_block(
        "windows",
        "x86_64",
        "PowerShell (pwsh.exe / powershell.exe)",
    );
    assert!(block.contains("- OS: `windows`"));
    assert!(block.contains("- Shell: `PowerShell (pwsh.exe / powershell.exe)`"));
    assert!(block.contains("PowerShell / Windows syntax"));
    assert!(block.contains("find ... 2>/dev/null"));
    assert!(block.contains("ls -la"));
}
