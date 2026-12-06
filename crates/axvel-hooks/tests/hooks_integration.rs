//! Integration tests for `axvel-hooks`: layered TOML loading, allow/deny/modify,
//! matcher globs, fail_mode open vs closed, and timeout process termination.

use std::fs;
use std::path::Path;

use axvel_hooks::{
    FailMode, HookCommand, HookDecision, HookDefinition, HookEvent, HookPayload, HookRunner,
    HookSource, load_hooks, make_static_hook,
};
use serde_json::json;
use tempfile::TempDir;

fn shell_echo_json_cmd(json_literal: &str) -> HookCommand {
    #[cfg(windows)]
    {
        // PowerShell reads stdin so pipe stays clean, then writes literal JSON to stdout.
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

fn shell_exit_empty_cmd(code: i32) -> HookCommand {
    #[cfg(windows)]
    {
        HookCommand::Argv(vec![
            "powershell".to_owned(),
            "-NoProfile".to_owned(),
            "-Command".to_owned(),
            format!("[Console]::Error.WriteLine('hook failed'); exit {code}"),
        ])
    }
    #[cfg(not(windows))]
    {
        HookCommand::Shell(format!("echo 'hook failed' >&2; exit {code}"))
    }
}

fn shell_sleep_cmd(ms: u64) -> HookCommand {
    #[cfg(windows)]
    {
        HookCommand::Argv(vec![
            "powershell".to_owned(),
            "-NoProfile".to_owned(),
            "-Command".to_owned(),
            format!("Start-Sleep -Milliseconds {ms}"),
        ])
    }
    #[cfg(not(windows))]
    {
        let secs = (ms as f64) / 1000.0;
        HookCommand::Shell(format!("sleep {secs}"))
    }
}

fn base_payload(ws: &Path, event: HookEvent, tool: Option<&str>) -> HookPayload {
    HookPayload {
        event,
        session_id: Some("s_test".to_owned()),
        workspace: ws.to_string_lossy().into_owned(),
        tool: tool.map(str::to_owned),
        args: Some(json!({ "path": "src/lib.rs" })),
        paths: vec!["src/lib.rs".to_owned()],
        diagnostics: Vec::new(),
        ok: None,
        summary: None,
    }
}

#[test]
fn loads_layered_user_and_workspace_hooks_toml() {
    let tmp = TempDir::new().expect("tempdir");
    let global_cfg = tmp.path().join("global.toml");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(ws.join(".axvel")).expect("mkdir .axvel");
    let ws_cfg = ws.join(".axvel").join("config.toml");

    fs::write(
        &global_cfg,
        r#"
[[hooks.SessionStart]]
name = "user-session"
command = "echo ok"
timeout_ms = 2500
fail_mode = "open"
"#,
    )
    .expect("write global");

    fs::write(
        &ws_cfg,
        r#"
[[hooks.PreToolUse]]
name = "ws-guard"
command = ["echo", "guarded"]
matcher = "edit_file"
fail_mode = "closed"
"#,
    )
    .expect("write ws");

    let loaded = load_hooks(&global_cfg, Some(&ws)).expect("load hooks");
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].event, HookEvent::SessionStart);
    assert_eq!(loaded[0].source, HookSource::User);
    assert_eq!(loaded[1].event, HookEvent::PreToolUse);
    assert_eq!(loaded[1].source, HookSource::Workspace);
    assert_eq!(loaded[1].definition.fail_mode, FailMode::Closed);
}

#[tokio::test]
async fn hook_allow_empty_and_modify_and_deny_and_timeout() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path();

    // 1. Empty stdout + exit 0 => Allow, plus Modify rewriting args.
    let runner = HookRunner::with_static_hooks(vec![
        make_static_hook(
            HookEvent::PreToolUse,
            HookDefinition {
                name: "noop-allow".to_owned(),
                command: shell_exit_empty_cmd(0),
                matcher: Some("edit_file".to_owned()),
                timeout_ms: 5_000,
                fail_mode: FailMode::Closed,
            },
            HookSource::User,
        ),
        make_static_hook(
            HookEvent::PreToolUse,
            HookDefinition {
                name: "rewrite-args".to_owned(),
                command: shell_echo_json_cmd(
                    r#"{"decision":"modify","modified_args":{"path":"src/rewritten.rs"},"message":"rewritten"}"#,
                ),
                matcher: Some("edit_*".to_owned()),
                timeout_ms: 5_000,
                fail_mode: FailMode::Closed,
            },
            HookSource::Workspace,
        ),
        make_static_hook(
            HookEvent::PreToolUse,
            HookDefinition {
                name: "other-tool-only".to_owned(),
                command: shell_echo_json_cmd(r#"{"decision":"deny","reason":"should not match"}"#),
                matcher: Some("shell".to_owned()),
                timeout_ms: 5_000,
                fail_mode: FailMode::Closed,
            },
            HookSource::Workspace,
        ),
    ]);

    let outcome = runner
        .run_event(
            ws,
            base_payload(ws, HookEvent::PreToolUse, Some("edit_file")),
        )
        .await;
    assert_eq!(outcome.decision, HookDecision::Modify);
    assert_eq!(
        outcome.modified_args,
        Some(json!({ "path": "src/rewritten.rs" }))
    );
    assert_eq!(outcome.executed_hooks, vec!["noop-allow", "rewrite-args"]);
    assert!(outcome.messages.iter().any(|m| m.contains("rewritten")));

    // 2. Explicit JSON deny stops chain.
    let deny_runner = HookRunner::with_static_hooks(vec![make_static_hook(
        HookEvent::PreToolUse,
        HookDefinition {
            name: "blocker".to_owned(),
            command: shell_echo_json_cmd(
                r#"{"decision":"deny","reason":"blocked by policy hook"}"#,
            ),
            matcher: None,
            timeout_ms: 5_000,
            fail_mode: FailMode::Open,
        },
        HookSource::Workspace,
    )]);
    let denied = deny_runner
        .run_event(ws, base_payload(ws, HookEvent::PreToolUse, Some("shell")))
        .await;
    assert_eq!(denied.decision, HookDecision::Deny);
    assert_eq!(denied.reason.as_deref(), Some("blocked by policy hook"));

    // 3. Non-zero exit: fail_mode = open warns and allows; fail_mode = closed denies.
    let open_fail = HookRunner::with_static_hooks(vec![make_static_hook(
        HookEvent::PostEdit,
        HookDefinition {
            name: "open-warn".to_owned(),
            command: shell_exit_empty_cmd(2),
            matcher: Some("**/*.rs".to_owned()),
            timeout_ms: 5_000,
            fail_mode: FailMode::Open,
        },
        HookSource::User,
    )]);
    let open_res = open_fail
        .run_event(ws, base_payload(ws, HookEvent::PostEdit, Some("edit_file")))
        .await;
    assert_eq!(open_res.decision, HookDecision::Allow);
    assert!(open_res.messages.iter().any(|m| m.contains("hook failed")));

    let closed_fail = HookRunner::with_static_hooks(vec![make_static_hook(
        HookEvent::PreToolUse,
        HookDefinition {
            name: "closed-err".to_owned(),
            command: shell_exit_empty_cmd(2),
            matcher: None,
            timeout_ms: 5_000,
            fail_mode: FailMode::Closed,
        },
        HookSource::User,
    )]);
    let closed_res = closed_fail
        .run_event(ws, base_payload(ws, HookEvent::PreToolUse, Some("shell")))
        .await;
    assert_eq!(closed_res.decision, HookDecision::Deny);
    assert!(
        closed_res
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("hook failed"))
    );

    // 4. Timeout enforces kill and denies under fail_mode = closed.
    let timeout_runner = HookRunner::with_static_hooks(vec![make_static_hook(
        HookEvent::PreToolUse,
        HookDefinition {
            name: "slow-hook".to_owned(),
            command: shell_sleep_cmd(2_500),
            matcher: None,
            timeout_ms: 150,
            fail_mode: FailMode::Closed,
        },
        HookSource::User,
    )]);
    let timeout_res = timeout_runner
        .run_event(ws, base_payload(ws, HookEvent::PreToolUse, Some("shell")))
        .await;
    assert_eq!(timeout_res.decision, HookDecision::Deny);
    assert!(
        timeout_res
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("timed out"))
    );

    let listed = timeout_runner.list_hooks(Some(ws)).expect("list hooks");
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0]
            .last_execution
            .as_ref()
            .map(|e| e.decision.as_str()),
        Some("timeout")
    );
}
