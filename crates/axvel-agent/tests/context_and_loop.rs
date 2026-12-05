//! Acceptance tests for 3-tier context prefix byte-stability, LRU tail budget eviction,
//! schema-validated compaction (+ retry), lossless `recall`, and direct vs plan agent loops.

use std::fs;
use std::sync::{Arc, RwLock};

use axvel_agent::{
    AgentRunner, ApprovalBroker, ApprovePolicy, ContextEngine, PolicyConfig, PolicyEngine,
    SkillRegistry, ToolRegistry,
};
use axvel_core::config::ContextConfig;
use axvel_core::{BlobStore, EventBus, Store};
use axvel_inference::providers::{
    ChatEvent, EndpointConfig, EndpointKind, Message, MockProvider, ProviderRouter, Role,
    RoutingPolicy, ScriptedResponse, StopReason, TokenUsage,
};
use axvel_protocol::methods::{ContentPart, SessionMode};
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
        context_window: 1000,
        repo_map_budget_tokens: 200,
        spill_threshold_bytes: 4096,
        max_steps_per_turn: 10,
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
