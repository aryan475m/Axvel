//! Acceptance tests for policy precedence (`deny > ask > allow`), project approval
//! persistence, tool execution, read deduplication, nested `AGENTS.md`, and blob spill-over.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};

use axvel_agent::tools::discover_nested_agents_md;
use axvel_agent::{
    ApprovePolicy, Effects, McpHost, PolicyConfig, PolicyDecision, PolicyEngine, PolicyRule,
    ReadTracker, RuleMatch, SkillRegistry, ToolCtx, ToolRegistry,
};
use axvel_core::{BlobStore, EventBus, Store};
use axvel_protocol::ids::SessionId;
use axvel_protocol::methods::AutonomyLevel;
use serde_json::json;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

#[test]
fn policy_precedence_deny_over_ask_over_allow() {
    let config = PolicyConfig {
        approve_policy: ApprovePolicy::Strict,
        rules: vec![
            PolicyRule {
                tool: "shell".to_owned(),
                match_criteria: RuleMatch {
                    cmd_prefix: vec!["cargo test".to_owned()],
                    ..RuleMatch::default()
                },
                decision: PolicyDecision::Allow,
                reason: Some("allow cargo test".to_owned()),
            },
            PolicyRule {
                tool: "read_file".to_owned(),
                match_criteria: RuleMatch {
                    path_glob: vec!["**/*".to_owned()],
                    ..RuleMatch::default()
                },
                decision: PolicyDecision::Allow,
                reason: None,
            },
            PolicyRule {
                tool: "shell".to_owned(),
                match_criteria: RuleMatch {
                    cmd_prefix: vec!["cargo test --dangerous".to_owned()],
                    ..RuleMatch::default()
                },
                decision: PolicyDecision::Ask,
                reason: Some("requires confirmation".to_owned()),
            },
        ],
    };

    let engine = PolicyEngine::new(config);
    let sid = SessionId::new();

    // Built-in deny overrides wildcard allow on `.env` and `.ssh`.
    let env_eval = engine.evaluate(
        Some(&sid),
        "read_file",
        &Effects::Read(vec![PathBuf::from(r"C:\repo\.env")]),
    );
    assert_eq!(env_eval.decision, PolicyDecision::Deny);

    let ssh_eval = engine.evaluate(
        Some(&sid),
        "read_file",
        &Effects::Read(vec![PathBuf::from("/home/user/.ssh/id_rsa")]),
    );
    assert_eq!(ssh_eval.decision, PolicyDecision::Deny);

    // `cargo test` allowed by prefix rule.
    let cargo_ok = engine.evaluate(
        Some(&sid),
        "shell",
        &Effects::Exec {
            cmd: "cargo test --workspace".to_owned(),
            cwd: None,
        },
    );
    assert_eq!(cargo_ok.decision, PolicyDecision::Allow);

    // `ask` overrides `allow` when both match.
    let cargo_ask = engine.evaluate(
        Some(&sid),
        "shell",
        &Effects::Exec {
            cmd: "cargo test --dangerous --all".to_owned(),
            cwd: None,
        },
    );
    assert_eq!(cargo_ask.decision, PolicyDecision::Ask);

    // Built-in destructive shell deny beats everything.
    let rm_deny = engine.evaluate(
        Some(&sid),
        "shell",
        &Effects::Exec {
            cmd: "rm -rf /".to_owned(),
            cwd: None,
        },
    );
    assert_eq!(rm_deny.decision, PolicyDecision::Deny);
}

#[test]
fn project_scope_approval_persists_to_local_toml() {
    let ws = TempDir::new().expect("tempdir");
    let mut engine = PolicyEngine::default();

    let eval_before = engine.evaluate(
        None,
        "write_file",
        &Effects::Write(vec![ws.path().join("src/main.rs")]),
    );
    assert_eq!(eval_before.decision, PolicyDecision::Ask);

    engine
        .record_project_approval(
            ws.path(),
            "write_file",
            "path:**/src/**",
            PolicyDecision::Allow,
        )
        .expect("record project approval");

    // Reload into a fresh PolicyEngine and verify persistence.
    let mut reloaded = PolicyEngine::default();
    reloaded
        .load_project_rules(ws.path())
        .expect("load local policy");
    let eval_after = reloaded.evaluate(
        None,
        "write_file",
        &Effects::Write(vec![ws.path().join("src/main.rs")]),
    );
    assert_eq!(eval_after.decision, PolicyDecision::Allow);
}

#[tokio::test]
async fn tools_read_dedup_spillover_patch_and_nested_agents() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(ws.join("src/nested")).expect("mkdirs");
    fs::write(ws.join("AGENTS.md"), "root instructions").expect("write root AGENTS.md");
    fs::write(ws.join("src/nested/AGENTS.md"), "nested instructions")
        .expect("write nested AGENTS.md");
    let big_line = "x".repeat(60);
    let mut big_content = String::from("fn hello() -> i32 { 1 }\n");
    for i in 0..40 {
        big_content.push_str(&format!("// line {i}: {big_line}\n"));
    }
    fs::write(ws.join("src/nested/mod.rs"), &big_content).expect("write mod.rs");

    let store = Store::open_in_memory().await.expect("store");
    let blobs = BlobStore::new(tmp.path().join("blobs")).expect("blobs");
    let _bus = EventBus::new(store.clone(), 100);
    let session = store
        .create_session(
            &ws,
            "tool test",
            axvel_protocol::methods::SessionMode::Direct,
            None,
        )
        .await
        .expect("session");

    let tracker = Mutex::new(ReadTracker::new());
    let loaded_skills = Mutex::new(std::collections::HashSet::new());
    let skills = RwLock::new(SkillRegistry::load_from_roots(vec![]).expect("skills"));
    let mcp = McpHost::new();
    let cancel = CancellationToken::new();
    let registry = ToolRegistry::standard();
    assert_eq!(registry.specs().len(), 19);

    let ctx = ToolCtx {
        session_id: &session.id,
        turn_idx: 1,
        workspace_root: &ws,
        store: &store,
        blobs: &blobs,
        spill_threshold_bytes: 512,
        read_tracker: &tracker,
        loaded_skills: &loaded_skills,
        skills: &skills,
        mcp: &mcp,
        browser: None,
        cancel: &cancel,
    };

    // 1. First read spills to blob and supports `read_output` paging.
    let read_tool = registry.get("read_file").expect("read_file");
    let out1 = read_tool
        .call(&ctx, json!({ "path": "src/nested/mod.rs" }))
        .await
        .expect("first read");
    let blob_id = out1.output_blob.clone().expect("should spill to blob");
    assert!(out1.content.contains("output spilled"));

    let read_output_tool = registry.get("read_output").expect("read_output");
    let paged = read_output_tool
        .call(
            &ctx,
            json!({ "blob_id": blob_id, "offset": 0, "limit": 64 }),
        )
        .await
        .expect("read_output");
    assert!(paged.content.contains("fn hello() -> i32 { 1 }"));

    // 2. Second read on unchanged file returns dedup notice.
    let out2 = read_tool
        .call(&ctx, json!({ "path": "src/nested/mod.rs" }))
        .await
        .expect("dedup read");
    assert!(out2.content.starts_with("unchanged since turn 1:"));

    // 3. Nested AGENTS.md discovery finds `src/nested/AGENTS.md` once and skips root.
    let mut disclosed = HashSet::new();
    let nested = discover_nested_agents_md(&ws, &ws.join("src/nested/mod.rs"), &mut disclosed);
    assert_eq!(nested.len(), 1);
    assert_eq!(nested[0].1.trim(), "nested instructions");
    let nested_again =
        discover_nested_agents_md(&ws, &ws.join("src/nested/mod.rs"), &mut disclosed);
    assert!(nested_again.is_empty());

    // 4. Edit file invalidates dedup cache and patches disk atomically.
    let edit_tool = registry.get("edit_file").expect("edit_file");
    let edit_out = edit_tool
        .call(
            &ctx,
            json!({
                "path": "src/nested/mod.rs",
                "blocks": [{ "search": "fn hello() -> i32 { 1 }", "replace": "fn hello() -> i32 { 42 }" }]
            }),
        )
        .await
        .expect("edit_file");
    assert!(edit_out.ok);
    assert!(
        fs::read_to_string(ws.join("src/nested/mod.rs"))
            .expect("read updated")
            .contains("fn hello() -> i32 { 42 }")
    );

    // 5. Write file rejects `..` path traversal outside workspace.
    let write_tool = registry.get("write_file").expect("write_file");
    let traversal_err = write_tool
        .call(&ctx, json!({ "path": "../escape.txt", "content": "bad" }))
        .await;
    assert!(traversal_err.is_err());

    // 6. Shell executes non-interactively inside workspace.
    let shell_tool = registry.get("shell").expect("shell");
    let shell_out = shell_tool
        .call(&ctx, json!({ "command": "echo axvel-shell-ok" }))
        .await
        .expect("shell");
    assert!(shell_out.ok);
    assert!(shell_out.content.contains("axvel-shell-ok"));
}

#[test]
fn autonomy_levels_and_turbo_built_in_denies() {
    let mut engine = PolicyEngine::new(PolicyConfig::default());
    let write_fx = Effects::Write(vec![PathBuf::from("src/main.rs")]);
    let safe_exec = Effects::Exec {
        cmd: "cargo test --workspace".to_owned(),
        cwd: None,
    };
    let chained_destructive = Effects::Exec {
        cmd: "echo ok && rm -rf /".to_owned(),
        cwd: None,
    };
    let force_push = Effects::Exec {
        cmd: "git push --force origin main".to_owned(),
        cwd: None,
    };
    let secret_read = Effects::Read(vec![PathBuf::from(".env.production")]);

    // 1. Ask: prompts on both edits and shell commands.
    engine.set_approve_policy(ApprovePolicy::from(AutonomyLevel::Ask));
    assert_eq!(
        engine.evaluate(None, "edit_file", &write_fx).decision,
        PolicyDecision::Ask
    );
    assert_eq!(
        engine.evaluate(None, "shell", &safe_exec).decision,
        PolicyDecision::Ask
    );

    // 2. Auto-Edit: auto-approves workspace edits, prompts on shell commands.
    engine.set_approve_policy(ApprovePolicy::from(AutonomyLevel::AutoEdit));
    assert_eq!(
        engine.evaluate(None, "edit_file", &write_fx).decision,
        PolicyDecision::Allow
    );
    assert_eq!(
        engine.evaluate(None, "shell", &safe_exec).decision,
        PolicyDecision::Ask
    );

    // 3. Turbo: auto-approves edits & safe shell commands, strictly denies secrets & destructive commands.
    engine.set_approve_policy(ApprovePolicy::from(AutonomyLevel::Turbo));
    assert_eq!(
        engine.evaluate(None, "edit_file", &write_fx).decision,
        PolicyDecision::Allow
    );
    assert_eq!(
        engine.evaluate(None, "shell", &safe_exec).decision,
        PolicyDecision::Allow
    );
    assert_eq!(
        engine.evaluate(None, "read_file", &secret_read).decision,
        PolicyDecision::Deny
    );
    assert_eq!(
        engine
            .evaluate(None, "shell", &chained_destructive)
            .decision,
        PolicyDecision::Deny
    );
    assert_eq!(
        engine.evaluate(None, "shell", &force_push).decision,
        PolicyDecision::Deny
    );
}

#[test]
fn browser_tools_policy_routing() {
    let ws = PathBuf::from(".");
    let registry = ToolRegistry::standard();
    let nav = registry.get("browser_navigate").expect("browser_navigate");
    let eval_tool = registry.get("browser_eval").expect("browser_eval");
    let snapshot = registry.get("browser_snapshot").expect("browser_snapshot");

    let mut strict = PolicyEngine::new(PolicyConfig {
        approve_policy: ApprovePolicy::Strict,
        rules: Vec::new(),
    });

    // Loopback URLs are low-risk and allowed even under Strict policy.
    for local_url in [
        "http://localhost:3000/app",
        "http://127.0.0.1:8080",
        "http://[::1]:5173/",
    ] {
        let fx = nav.effects(&ws, &json!({ "url": local_url }));
        let ev = strict.evaluate(None, "browser_navigate", &fx);
        assert_eq!(
            ev.decision,
            PolicyDecision::Allow,
            "expected allow for {local_url}"
        );
    }

    // External URLs require approval under Strict and Ci, allowed under Auto.
    let ext_fx = nav.effects(&ws, &json!({ "url": "https://example.com/docs" }));
    assert_eq!(
        strict.evaluate(None, "browser_navigate", &ext_fx).decision,
        PolicyDecision::Ask
    );
    strict.set_approve_policy(ApprovePolicy::Ci);
    assert_eq!(
        strict.evaluate(None, "browser_navigate", &ext_fx).decision,
        PolicyDecision::Ask
    );
    strict.set_approve_policy(ApprovePolicy::Auto);
    assert_eq!(
        strict.evaluate(None, "browser_navigate", &ext_fx).decision,
        PolicyDecision::Allow
    );

    // Blocked schemes remain denied even under Auto policy.
    for bad_url in [
        "javascript:alert(1)",
        "chrome://settings",
        "file:///etc/passwd",
    ] {
        let fx = nav.effects(&ws, &json!({ "url": bad_url }));
        assert_eq!(
            strict.evaluate(None, "browser_navigate", &fx).decision,
            PolicyDecision::Deny,
            "expected deny for {bad_url}"
        );
    }

    // `browser_eval` routes through execution approval under Strict/Ci.
    let eval_fx = eval_tool.effects(&ws, &json!({ "script": "document.title" }));
    strict.set_approve_policy(ApprovePolicy::Strict);
    let eval_decision = strict.evaluate(None, "browser_eval", &eval_fx);
    assert_eq!(eval_decision.decision, PolicyDecision::Ask);
    assert_eq!(eval_decision.risk, axvel_protocol::events::RiskLevel::High);

    // Read-only DOM snapshot is low-risk and allowed.
    let snap_fx = snapshot.effects(&ws, &json!({}));
    assert_eq!(
        strict.evaluate(None, "browser_snapshot", &snap_fx).decision,
        PolicyDecision::Allow
    );
}
