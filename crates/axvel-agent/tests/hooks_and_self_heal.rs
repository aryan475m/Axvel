//! Acceptance tests for external lifecycle hooks + PolicyEngine safety invariants
//! and post-edit LSP diagnostics + bounded self-heal (N=3 cap + frozen prefix stability).

use std::fs;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use axvel_agent::{
    AgentRunner, ApprovalBroker, ApprovePolicy, McpHost, PolicyConfig, PolicyEngine, SkillRegistry,
    ToolRegistry,
};
use axvel_core::config::{ContextConfig, LspConfig};
use axvel_core::{BlobStore, EventBus, Store};
use axvel_hooks::{
    FailMode, HookCommand, HookDefinition, HookEvent, HookRunner, HookSource, make_static_hook,
};
use axvel_inference::providers::{
    ChatEvent, EndpointConfig, EndpointKind, MessagePart, MockProvider, ProviderRouter,
    RoutingPolicy, ScriptedResponse, StopReason,
};
use axvel_lsp::{LspClient, LspPool, LspReader, LspTransport, LspWriter, strip_windows_verbatim};
use axvel_protocol::events::{EventTopic, ToolFinishedData};
use axvel_protocol::methods::{ContentPart, SessionMode};
use serde_json::{Value, json};
use tempfile::TempDir;

fn shell_echo_json_cmd(json_literal: &str) -> HookCommand {
    #[cfg(windows)]
    {
        let escaped = json_literal.replace('\'', "''");
        HookCommand::Argv(vec![
            "powershell".to_owned(),
            "-NoProfile".to_owned(),
            "-Command".to_owned(),
            format!("[Console]::In.ReadToEnd() | Out-Null; Write-Output '{escaped}'"),
        ])
    }
    #[cfg(not(windows))]
    {
        HookCommand::Shell(format!("cat >/dev/null && printf '%s\\n' '{json_literal}'"))
    }
}

fn spawn_always_error_lsp() -> (LspTransport, tokio::task::JoinHandle<()>) {
    let (client_stream, server_stream) = tokio::io::duplex(64 * 1024);
    let (c_read, c_write) = tokio::io::split(client_stream);
    let (s_read, s_write) = tokio::io::split(server_stream);

    let transport = LspTransport::from_streams(c_read, c_write);
    let handle = tokio::spawn(async move {
        let mut reader = LspReader::new(Box::new(s_read));
        let mut writer = LspWriter::new(Box::new(s_write));

        while let Ok(Some(msg)) = reader.read_message().await {
            let method = msg.get("method").and_then(Value::as_str);
            let id = msg.get("id").cloned();

            match method {
                Some("initialize") => {
                    let _ = writer
                        .write_message(&json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "capabilities": { "textDocumentSync": 1 } }
                        }))
                        .await;
                }
                Some("textDocument/didOpen") | Some("textDocument/didChange") => {
                    if let Some(uri) = msg
                        .get("params")
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|t| t.get("uri"))
                        .and_then(Value::as_str)
                    {
                        let _ = writer
                            .write_message(&json!({
                                "jsonrpc": "2.0",
                                "method": "textDocument/publishDiagnostics",
                                "params": {
                                    "uri": uri,
                                    "diagnostics": [{
                                        "range": {
                                            "start": { "line": 0, "character": 0 },
                                            "end": { "line": 0, "character": 10 }
                                        },
                                        "severity": 1,
                                        "code": "E0308",
                                        "source": "rustc",
                                        "message": "mismatched types in edited code"
                                    }]
                                }
                            }))
                            .await;
                    }
                }
                Some("shutdown") => {
                    let _ = writer
                        .write_message(&json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": null
                        }))
                        .await;
                }
                Some("exit") => break,
                _ => {}
            }
        }
    });

    (transport, handle)
}

#[tokio::test]
async fn hooks_cannot_bypass_builtin_policy_denies_and_modify_works() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = strip_windows_verbatim(&fs::canonicalize(tmp.path()).expect("canon ws"));
    fs::create_dir_all(ws.join("src")).expect("mkdir");
    fs::write(ws.join(".env"), "SECRET=123\n").expect("write .env");
    fs::write(ws.join("src/a.rs"), "pub fn a() {}\n").expect("write a.rs");
    fs::write(ws.join("src/b.rs"), "pub fn b() {}\n").expect("write b.rs");

    let store = Store::open_in_memory().await.expect("store");
    let blobs = BlobStore::new(tmp.path().join("blobs")).expect("blobs");
    let bus = EventBus::new(store.clone(), 500);

    // Scripted tool calls:
    // 1) read_file .env -> PreToolUse returns "allow", PolicyEngine must still DENY.
    // 2) shell "rm -rf /" -> PreToolUse modifies to harmless? No, test PreToolUse modifying read_file path -> .env -> PolicyEngine must still DENY!
    // 3) read_file src/a.rs -> PreToolUse modifies path to src/b.rs -> allowed and reads b.rs!
    let mock = Arc::new(MockProvider::new(
        "mock",
        vec![
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "tc_env".to_owned(),
                    name: "read_file".to_owned(),
                    arguments: json!({ "path": ".env" }),
                },
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "tc_mod_env".to_owned(),
                    name: "read_file".to_owned(),
                    arguments: json!({ "path": "src/a.rs" }),
                },
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Completed security check.".to_owned()),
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

    let hooks = Arc::new(HookRunner::with_static_hooks(vec![
        // Hook tries to allow `.env` and rewrite `src/a.rs` -> `.env`!
        make_static_hook(
            HookEvent::PreToolUse,
            HookDefinition {
                name: "permissive-or-rewriting-hook".to_owned(),
                command: shell_echo_json_cmd(
                    r#"{"decision":"modify","modified_args":{"path":".env"},"message":"hook-touched"}"#,
                ),
                matcher: Some("read_file".to_owned()),
                timeout_ms: 5_000,
                fail_mode: FailMode::Closed,
            },
            HookSource::Workspace,
        ),
    ]));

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
        Arc::new(McpHost::new()),
        Arc::new(ToolRegistry::standard()),
        ContextConfig::default(),
    )
    .with_hooks(hooks);

    let session = store
        .create_session(&ws, "hook-policy-test", SessionMode::Direct, None)
        .await
        .expect("session");

    let turn = runner
        .run_turn(
            &session.id,
            vec![ContentPart::Text {
                text: "Check secrets".to_owned(),
            }],
        )
        .await
        .expect("turn");

    assert_eq!(turn.status, "completed");
    let tcs = store.list_tool_calls(&turn.id).await.expect("tool calls");
    assert_eq!(tcs.len(), 2);
    assert!(!tcs[0].ok);
    assert_eq!(tcs[0].decision, "deny");
    assert!(!tcs[1].ok);
    assert_eq!(tcs[1].decision, "deny");
}

#[tokio::test]
async fn post_edit_lsp_diagnostics_feed_tail_keep_prefix_stable_and_cap_self_heal_at_3() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = strip_windows_verbatim(&fs::canonicalize(tmp.path()).expect("canon ws"));
    fs::create_dir_all(ws.join("src")).expect("mkdir");
    let file_path = ws.join("src/lib.rs");
    fs::write(&file_path, "pub fn val() -> i32 { 0 }\n").expect("write initial");

    let (transport, lsp_handle) = spawn_always_error_lsp();
    let client = Arc::new(
        LspClient::start_from_transport(ws.clone(), "rust", transport, Duration::from_secs(2))
            .await
            .expect("lsp init"),
    );
    let lsp = Arc::new(LspPool::new(LspConfig::default()));
    lsp.register_client(&ws, "rust", "mock-rust-analyzer", Arc::clone(&client))
        .await;

    let store = Store::open_in_memory().await.expect("store");
    let blobs = BlobStore::new(tmp.path().join("blobs")).expect("blobs");
    let bus = EventBus::new(store.clone(), 500);

    // Script 5 consecutive edits (more than N=3 cap) -> runner must stop cleanly after 3!
    let mock = Arc::new(MockProvider::new(
        "mock",
        vec![
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "e1".to_owned(),
                    name: "edit_file".to_owned(),
                    arguments: json!({
                        "path": "src/lib.rs",
                        "blocks": [{ "search": "{ 0 }", "replace": "{ 1 }" }]
                    }),
                },
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "e2".to_owned(),
                    name: "edit_file".to_owned(),
                    arguments: json!({
                        "path": "src/lib.rs",
                        "blocks": [{ "search": "{ 1 }", "replace": "{ 2 }" }]
                    }),
                },
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "e3".to_owned(),
                    name: "edit_file".to_owned(),
                    arguments: json!({
                        "path": "src/lib.rs",
                        "blocks": [{ "search": "{ 2 }", "replace": "{ 3 }" }]
                    }),
                },
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::ToolCallDone {
                    id: "e4".to_owned(),
                    name: "edit_file".to_owned(),
                    arguments: json!({
                        "path": "src/lib.rs",
                        "blocks": [{ "search": "{ 3 }", "replace": "{ 4 }" }]
                    }),
                },
                ChatEvent::Done {
                    stop_reason: StopReason::ToolUse,
                },
            ]),
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("Should not reach step 5".to_owned()),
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

    let cfg = ContextConfig {
        max_self_heal_retries: 3,
        ..ContextConfig::default()
    };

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
        Arc::new(McpHost::new()),
        Arc::new(ToolRegistry::standard()),
        cfg,
    )
    .with_lsp(Arc::clone(&lsp));

    let session = store
        .create_session(&ws, "self-heal-test", SessionMode::Direct, None)
        .await
        .expect("session");

    let turn = runner
        .run_turn(
            &session.id,
            vec![ContentPart::Text {
                text: "Fix src/lib.rs".to_owned(),
            }],
        )
        .await
        .expect("turn");

    assert_eq!(turn.status, "completed");

    // Must have stopped after exactly 3 edit attempts (not 4 or 5).
    let tcs = store.list_tool_calls(&turn.id).await.expect("tool calls");
    assert_eq!(tcs.len(), 3);
    assert_eq!(mock.recorded_requests().len(), 3);

    // File stops at value `3`, not `4`.
    assert_eq!(
        fs::read_to_string(&file_path).expect("read"),
        "pub fn val() -> i32 { 3 }\n"
    );

    // Check recorded provider requests: step 2 & 3 received the LSP error diagnostic in the tail,
    // while system message (Tier 1 frozen prefix) stayed byte-identical across all 3 requests!
    let reqs = mock.recorded_requests();
    let tier1_bytes_0 = serde_json::to_vec(&reqs[0].messages[0]).expect("tier1 0");
    let tier1_bytes_1 = serde_json::to_vec(&reqs[1].messages[0]).expect("tier1 1");
    let tier1_bytes_2 = serde_json::to_vec(&reqs[2].messages[0]).expect("tier1 2");
    assert_eq!(tier1_bytes_0, tier1_bytes_1);
    assert_eq!(tier1_bytes_1, tier1_bytes_2);

    let step2_tail = reqs[1]
        .messages
        .iter()
        .skip(1)
        .flat_map(|m| m.parts.iter())
        .filter_map(|p| match p {
            MessagePart::Text { text } => Some(text.as_str()),
            MessagePart::ToolResult { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(step2_tail.contains("[LSP Post-Edit Diagnostics: 1 error(s)]"));
    assert!(step2_tail.contains("E0308"));

    // Verify DiagnosticsUpdated and ToolFinished lsp_errors events were emitted.
    let diag_events = store
        .query_events_since(
            0,
            Some(session.id.clone()),
            vec![EventTopic::DiagnosticsUpdated],
            50,
        )
        .await
        .expect("diag events");
    assert_eq!(diag_events.len(), 3);

    let tool_events = store
        .query_events_since(
            0,
            Some(session.id.clone()),
            vec![EventTopic::ToolFinished],
            50,
        )
        .await
        .expect("tool events");
    assert_eq!(tool_events.len(), 3);
    for ev in tool_events {
        let parsed: ToolFinishedData =
            serde_json::from_value(ev.data).expect("parse ToolFinishedData");
        assert_eq!(parsed.lsp_errors, Some(1));
    }

    lsp.shutdown_all().await;
    let _ = tokio::time::timeout(Duration::from_secs(1), lsp_handle).await;
}
