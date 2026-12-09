use std::path::{Path, PathBuf};

use axvel_core::rusqlite::Connection;
use axvel_core::store::migrations::MIGRATIONS;
use axvel_core::{
    AxvelConfig, AxvelPaths, BlobStore, CoreError, EventBus, Store, normalize_workspace_path,
};
use axvel_protocol::events::EventTopic;
use axvel_protocol::ids::{SessionId, WorkspaceId};
use axvel_protocol::methods::SessionMode;
use figment::Figment;
use figment::providers::{Format, Toml};
use serde_json::json;
use tempfile::TempDir;

#[test]
fn migrations_validate_and_create_all_blueprint_tables() {
    MIGRATIONS.validate().expect("migrations must be valid");
    let mut conn = Connection::open_in_memory().expect("open memory");
    MIGRATIONS.to_latest(&mut conn).expect("apply migrations");

    let expected_tables = [
        "workspaces",
        "sessions",
        "turns",
        "messages",
        "tool_calls",
        "compactions",
        "checkpoints",
        "artifacts",
        "artifact_comments",
        "tasks",
        "task_edges",
        "approvals",
        "endpoints",
        "installed_models",
        "downloads",
        "events",
        "blobs",
    ];

    for table in expected_tables {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get(0),
            )
            .expect("query sqlite_master");
        assert_eq!(count, 1, "missing table {table}");
    }
}

#[test]
fn layered_config_precedence_and_paths() {
    let dir = TempDir::new().expect("tempdir");
    let home = dir.path().join("axvel-home");
    let ws = dir.path().join("workspace");
    let paths = AxvelPaths::from_root(home);
    paths.ensure_dirs().expect("ensure dirs");

    std::fs::write(
        paths.config_file(),
        r#"
[daemon]
socket_name = "global-sock"
telemetry_interval_ms = 2000

[inference]
backend = "vulkan"
"#,
    )
    .expect("write global config");

    let ws_cfg = AxvelPaths::workspace_config_file(&ws);
    std::fs::create_dir_all(ws_cfg.parent().expect("parent")).expect("mkdir .axvel");
    std::fs::write(
        &ws_cfg,
        r#"
[inference]
backend = "cuda"
parallel_slots = 4
"#,
    )
    .expect("write workspace config");

    let override_figment = Figment::from(Toml::string(
        r#"
[daemon]
socket_name = "override-sock"
"#,
    ));

    let cfg = AxvelConfig::load(&paths, Some(&ws), Some(override_figment)).expect("load config");
    assert_eq!(cfg.daemon.socket_name, "override-sock");
    assert_eq!(cfg.daemon.telemetry_interval_ms, 2000);
    assert_eq!(cfg.inference.backend, "cuda");
    assert_eq!(cfg.inference.parallel_slots, 4);
    assert_eq!(cfg.context.compact_at_pct, 75);
}

#[test]
fn blob_store_put_get_dedup_range_corruption_and_traversal() {
    let dir = TempDir::new().expect("tempdir");
    let store = BlobStore::new(dir.path().join("blobs")).expect("create blob store");

    let payload = b"hello axvel blob store!";
    let entry1 = store.put_bytes(payload, "text/plain").expect("put 1");
    let entry2 = store.put_bytes(payload, "text/plain").expect("put 2");
    assert_eq!(entry1.hash, entry2.hash);
    assert_eq!(entry1.bytes, u64::try_from(payload.len()).expect("len"));
    assert!(store.exists(&entry1.hash).expect("exists"));

    assert_eq!(store.get_bytes(&entry1.hash).expect("get"), payload);
    assert_eq!(
        store.read_range(&entry1.hash, 6, 5).expect("range"),
        b"axvel"
    );

    // Path traversal or non-hex hashes must be rejected.
    assert!(matches!(
        store.path_for_hash("../../etc/passwd"),
        Err(CoreError::Blob(_))
    ));

    // Corrupting the file on disk must fail BLAKE3 verification.
    std::fs::write(&entry1.path, b"corrupted!").expect("corrupt file");
    assert!(matches!(
        store.get_bytes(&entry1.hash),
        Err(CoreError::Blob(_))
    ));
}

#[tokio::test]
async fn store_sessions_blobs_and_event_bus_since_seq_replay() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("axvel.db");
    let store = Store::open(&db_path).await.expect("open store");
    assert_eq!(store.schema_version().await.expect("version"), 2);

    let ws_path = dir.path().join("repo");
    let created = store
        .create_session(&ws_path, "Initial session", SessionMode::Direct, None)
        .await
        .expect("create session");
    assert_eq!(created.title, "Initial session");

    let fetched = store.get_session(&created.id).await.expect("get session");
    assert_eq!(fetched.id, created.id);

    let renamed = store
        .rename_session(&created.id, "Renamed session")
        .await
        .expect("rename");
    assert_eq!(renamed.title, "Renamed session");

    let listed = store
        .list_sessions(Some(&ws_path))
        .await
        .expect("list sessions");
    assert_eq!(listed.len(), 1);

    let blob = store
        .record_blob(&"a".repeat(64), 128, "text/plain")
        .await
        .expect("record blob");
    assert_eq!(
        store
            .get_blob_meta(&blob.hash)
            .await
            .expect("get blob meta")
            .expect("present")
            .bytes,
        128
    );

    // EventBus replay + live stream + ring trimming (max_rows = 3).
    let bus = EventBus::new(store.clone(), 3);
    let e1 = bus
        .publish(
            Some(created.id.clone()),
            EventTopic::TurnStarted,
            json!({"n": 1}),
        )
        .await
        .expect("e1");
    let e2 = bus
        .publish(
            Some(created.id.clone()),
            EventTopic::MessageDelta,
            json!({"text": "hi"}),
        )
        .await
        .expect("e2");
    assert_eq!(e1.seq, 1);
    assert_eq!(e2.seq, 2);

    let (mut sub, latest) = bus
        .subscribe(
            Some(1),
            Some(created.id.clone()),
            vec![EventTopic::MessageDelta, EventTopic::TurnCompleted],
        )
        .await
        .expect("subscribe");
    assert_eq!(latest, 2);

    // Publish live event #3 (TurnCompleted) and #4 (TurnFailed, filtered out).
    let e3 = bus
        .publish(
            Some(created.id.clone()),
            EventTopic::TurnCompleted,
            json!({"ok": true}),
        )
        .await
        .expect("e3");
    let _e4 = bus
        .publish(
            Some(created.id.clone()),
            EventTopic::TurnFailed,
            json!({"err": "ignored"}),
        )
        .await
        .expect("e4");
    assert_eq!(e3.seq, 3);

    let r1 = sub.recv().await.expect("replayed e2");
    assert_eq!(r1.seq, 2);
    assert_eq!(r1.topic, EventTopic::MessageDelta);

    let r2 = sub.recv().await.expect("live e3");
    assert_eq!(r2.seq, 3);
    assert_eq!(r2.topic, EventTopic::TurnCompleted);

    // Ring-buffer cap is 3, so seq 1 was trimmed after seq 4 was inserted.
    let all_remaining = store
        .query_events_since(0, None, vec![], 100)
        .await
        .expect("query remaining");
    let seqs: Vec<u64> = all_remaining.into_iter().map(|e| e.seq).collect();
    assert_eq!(seqs, vec![2, 3, 4]);

    assert!(store.delete_session(&created.id).await.expect("delete"));
    store.shutdown().await;
}

#[tokio::test]
async fn prune_empty_sessions_removes_only_zero_message_zero_turn_rows() {
    let dir = TempDir::new().expect("tempdir");
    let store = Store::open(&dir.path().join("axvel.db"))
        .await
        .expect("open store");

    let ws_a = dir.path().join("ws-a");
    let ws_b = dir.path().join("ws-b");

    let orphan_a = store
        .create_session(&ws_a, "ws-a", SessionMode::Auto, None)
        .await
        .expect("orphan_a");
    let orphan_b = store
        .create_session(&ws_b, "ws-b", SessionMode::Auto, None)
        .await
        .expect("orphan_b");

    let has_msg = store
        .create_session(&ws_a, "has-msg", SessionMode::Auto, None)
        .await
        .expect("has_msg");
    store
        .append_message(
            &has_msg.id,
            None,
            "user",
            json!({"role": "user", "parts": [{"type": "text", "text": "hello"}]}),
            3,
            "tail",
        )
        .await
        .expect("append msg");

    let has_turn = store
        .create_session(&ws_a, "has-turn", SessionMode::Auto, None)
        .await
        .expect("has_turn");
    store
        .create_turn(&has_turn.id, None)
        .await
        .expect("create turn");

    // Workspace-scoped prune removes only orphan_a, keeping orphan_b and populated sessions.
    let deleted_a = store
        .prune_empty_sessions(Some(&ws_a))
        .await
        .expect("prune ws_a");
    assert_eq!(deleted_a, 1);

    let all_after_a = store.list_sessions(None).await.expect("list all");
    let ids_after_a: Vec<_> = all_after_a.iter().map(|s| &s.id).collect();
    assert!(!ids_after_a.contains(&&orphan_a.id));
    assert!(ids_after_a.contains(&&orphan_b.id));
    assert!(ids_after_a.contains(&&has_msg.id));
    assert!(ids_after_a.contains(&&has_turn.id));

    // Global prune removes orphan_b while preserving has_msg and has_turn.
    let deleted_all = store.prune_empty_sessions(None).await.expect("prune all");
    assert_eq!(deleted_all, 1);

    let all_after_global = store.list_sessions(None).await.expect("list remaining");
    let ids_after_global: Vec<_> = all_after_global.iter().map(|s| &s.id).collect();
    assert!(!ids_after_global.contains(&&orphan_b.id));
    assert_eq!(ids_after_global.len(), 2);
    assert!(ids_after_global.contains(&&has_msg.id));
    assert!(ids_after_global.contains(&&has_turn.id));

    store.shutdown().await;
}

#[tokio::test]
async fn usage_summary_aggregates_turns_sessions_models_and_windows() {
    use chrono::{Duration, Utc};

    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("usage.db");
    let store = Store::open(&db_path).await.expect("open store");

    let ws = dir.path().join("repo");
    let s1 = store
        .create_session(&ws, "Session One", SessionMode::Auto, None)
        .await
        .expect("s1");
    let s2 = store
        .create_session(&ws, "Session Two", SessionMode::Direct, None)
        .await
        .expect("s2");

    // s1 turn 1: normalized usage today (model A)
    let t1 = store.create_turn(&s1.id, None).await.expect("t1");
    store
        .complete_turn(
            &t1.id,
            "completed",
            Some(json!({
                "prompt_tokens": 1000,
                "input_tokens": 1000,
                "completion_tokens": 250,
                "output_tokens": 250,
                "cached_tokens": 600,
                "total_tokens": 1250,
                "model": "claude-sonnet-4",
                "provider_id": "anthropic"
            })),
        )
        .await
        .expect("complete t1");

    // s1 turn 2: zero-usage completed turn (NULL usage_json)
    let t2 = store.create_turn(&s1.id, None).await.expect("t2");
    store
        .complete_turn(&t2.id, "completed", None)
        .await
        .expect("complete t2");

    // s1 turn 3: failed turn with no usage_json (excluded from completed turns)
    let t3 = store.create_turn(&s1.id, None).await.expect("t3");
    store
        .complete_turn(&t3.id, "failed", None)
        .await
        .expect("complete t3");

    // s2 turn 1: legacy TokenUsage format 3 days ago (model B)
    let t4 = store.create_turn(&s2.id, None).await.expect("t4");
    store
        .complete_turn(
            &t4.id,
            "completed",
            Some(json!({
                "prompt_tokens": 2000,
                "completion_tokens": 500,
                "cached_prompt_tokens": 1000,
                "model": "gpt-4.1",
                "provider_id": "openai"
            })),
        )
        .await
        .expect("complete t4");

    // s2 turn 2: 20 days ago (all-time only, outside 7-day window, model A)
    let t5 = store.create_turn(&s2.id, None).await.expect("t5");
    store
        .complete_turn(
            &t5.id,
            "completed",
            Some(json!({
                "input_tokens": 4000,
                "output_tokens": 1000,
                "cached_tokens": 0,
                "total_tokens": 5000,
                "model": "claude-sonnet-4",
                "provider_id": "anthropic"
            })),
        )
        .await
        .expect("complete t5");

    // Backdate t4 (3 days ago) and t5 (20 days ago) directly in SQLite.
    let now = Utc::now();
    let three_days_ago = (now - Duration::days(3)).to_rfc3339();
    let twenty_days_ago = (now - Duration::days(20)).to_rfc3339();
    {
        let conn = Connection::open(&db_path).expect("reopen sqlite");
        conn.execute(
            "UPDATE turns SET started_at = ?1, ended_at = ?1 WHERE id = ?2",
            axvel_core::rusqlite::params![three_days_ago, t4.id.as_str()],
        )
        .expect("backdate t4");
        conn.execute(
            "UPDATE turns SET started_at = ?1, ended_at = ?1 WHERE id = ?2",
            axvel_core::rusqlite::params![twenty_days_ago, t5.id.as_str()],
        )
        .expect("backdate t5");
    }

    let summary = store
        .usage_summary(Some(&s1.id), Some(7))
        .await
        .expect("usage_summary");

    let sess = summary.session.expect("session usage present");
    assert_eq!(sess.session_id, s1.id);
    assert_eq!(sess.totals.turn_count, 2);
    assert_eq!(sess.totals.input_tokens, 1000);
    assert_eq!(sess.totals.output_tokens, 250);
    assert_eq!(sess.totals.cached_tokens, 600);
    assert_eq!(sess.totals.total_tokens, 1250);
    assert!((sess.totals.cache_hit_pct - 60.0).abs() < 0.01);
    assert_eq!(sess.turns.len(), 2);
    assert_eq!(sess.turns[0].turn_id, t1.id);
    assert_eq!(sess.turns[1].turn_id, t2.id);
    assert_eq!(sess.turns[1].total_tokens, 0);

    // Today: t1 + t2
    assert_eq!(summary.today.turn_count, 2);
    assert_eq!(summary.today.input_tokens, 1000);
    assert_eq!(summary.today.output_tokens, 250);
    assert_eq!(summary.today.cached_tokens, 600);
    assert_eq!(summary.today.total_tokens, 1250);

    // Last 7 days: t1 + t2 + t4
    assert_eq!(summary.last_7_days.turn_count, 3);
    assert_eq!(summary.last_7_days.input_tokens, 3000);
    assert_eq!(summary.last_7_days.output_tokens, 750);
    assert_eq!(summary.last_7_days.cached_tokens, 1600);
    assert_eq!(summary.last_7_days.total_tokens, 3750);

    // All-time: t1 + t2 + t4 + t5
    assert_eq!(summary.all_time.turn_count, 4);
    assert_eq!(summary.all_time.input_tokens, 7000);
    assert_eq!(summary.all_time.output_tokens, 1750);
    assert_eq!(summary.all_time.cached_tokens, 1600);
    assert_eq!(summary.all_time.total_tokens, 8750);

    // Model breakdown sorted by total_tokens descending
    let claude = summary
        .by_model
        .iter()
        .find(|m| m.model == "claude-sonnet-4" && m.provider_id == "anthropic")
        .expect("claude breakdown");
    assert_eq!(claude.turns, 2);
    assert_eq!(claude.input_tokens, 5000);
    assert_eq!(claude.output_tokens, 1250);
    assert_eq!(claude.cached_tokens, 600);
    assert_eq!(claude.total_tokens, 6250);

    let openai = summary
        .by_model
        .iter()
        .find(|m| m.model == "gpt-4.1" && m.provider_id == "openai")
        .expect("openai breakdown");
    assert_eq!(openai.turns, 1);
    assert_eq!(openai.total_tokens, 2500);
    assert_eq!(openai.cached_tokens, 1000);

    store.shutdown().await;
}

#[test]
fn config_step_limits_defaults_backcompat_and_overrides() {
    let defaults = AxvelConfig::default();
    assert_eq!(defaults.agent.max_steps, 25);
    assert_eq!(defaults.orchestrator.planner_max_steps, 20);
    assert_eq!(defaults.orchestrator.coder_max_steps, 40);
    assert_eq!(defaults.orchestrator.reviewer_max_steps, 25);
    assert_eq!(defaults.orchestrator.debugger_max_steps, 40);
    assert_eq!(defaults.orchestrator.max_steps_for_role("coder"), 40);
    assert_eq!(defaults.orchestrator.max_steps_for_role("debugger"), 40);
    assert_eq!(defaults.orchestrator.max_steps_for_role("planner"), 20);
    assert_eq!(defaults.orchestrator.max_steps_for_role("reviewer"), 25);
    assert_eq!(defaults.effective_agent_max_steps(), 25);

    // Existing TOML configs without [agent] or orchestrator *_max_steps keys must deserialize cleanly.
    let dir = TempDir::new().expect("tempdir");
    let paths = AxvelPaths::from_root(dir.path().join("axvel-home"));
    paths.ensure_dirs().expect("ensure dirs");
    std::fs::write(
        paths.config_file(),
        r#"
[orchestrator]
max_local_slots = 2
"#,
    )
    .expect("write legacy config");

    let legacy = AxvelConfig::load(&paths, None, None).expect("load legacy config");
    assert_eq!(legacy.orchestrator.max_local_slots, 2);
    assert_eq!(legacy.orchestrator.coder_max_steps, 40);
    assert_eq!(legacy.orchestrator.debugger_max_steps, 40);
    assert_eq!(legacy.orchestrator.planner_max_steps, 20);
    assert_eq!(legacy.orchestrator.reviewer_max_steps, 25);
    assert_eq!(legacy.agent.max_steps, 25);

    // Custom overrides via layered TOML must be honored.
    let override_figment = Figment::from(Toml::string(
        r#"
[agent]
max_steps = 55

[orchestrator]
planner_max_steps = 30
coder_max_steps = 64
reviewer_max_steps = 32
debugger_max_steps = 48
"#,
    ));
    let custom =
        AxvelConfig::load(&paths, None, Some(override_figment)).expect("load custom config");
    assert_eq!(custom.agent.max_steps, 55);
    assert_eq!(custom.effective_agent_max_steps(), 55);
    assert_eq!(custom.orchestrator.planner_max_steps, 30);
    assert_eq!(custom.orchestrator.coder_max_steps, 64);
    assert_eq!(custom.orchestrator.reviewer_max_steps, 32);
    assert_eq!(custom.orchestrator.debugger_max_steps, 48);
    assert_eq!(custom.orchestrator.max_steps_for_role("coder"), 64);
    assert_eq!(custom.orchestrator.max_steps_for_role("debugger"), 48);
}

#[test]
fn normalize_workspace_path_strips_verbatim_and_uppercases_drive() {
    assert_eq!(
        normalize_workspace_path(Path::new(r"\\?\c:\work\Axvel")),
        normalize_workspace_path(Path::new(r"C:\work\Axvel"))
    );
    assert_eq!(
        normalize_workspace_path(Path::new(r"\\?\c:\work\Axvel")),
        PathBuf::from(r"C:\work\Axvel")
    );
    assert_eq!(
        normalize_workspace_path(Path::new(r"c:\work\Axvel")),
        PathBuf::from(r"C:\work\Axvel")
    );
    assert_eq!(
        normalize_workspace_path(Path::new(r"\\?\UNC\server\share\repo")),
        PathBuf::from(r"\\server\share\repo")
    );
}

#[tokio::test]
async fn store_startup_deduplicates_normalized_workspace_rows() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("axvel.db");

    // Initialize schema then close cleanly before injecting legacy duplicate rows.
    let store = Store::open(&db_path).await.expect("init store");
    store.shutdown().await;

    let older_ts = "2026-01-01T00:00:00Z";
    let newer_ts = "2026-06-01T12:00:00Z";
    let ws_old_id = WorkspaceId::new();
    let ws_new_id = WorkspaceId::new();
    let sess_old_id = SessionId::new();
    let sess_new_id = SessionId::new();
    {
        let conn = Connection::open(&db_path).expect("open raw sqlite");
        conn.execute_batch("PRAGMA foreign_keys=ON;")
            .expect("fk pragma");
        conn.execute(
            "INSERT INTO workspaces (id, root, created_at, name, last_opened_at, is_worktree, parent_repo_path, pinned, hidden)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, 1, 0)",
            axvel_core::rusqlite::params![
                ws_old_id.as_str(),
                r"\\?\c:\work\axvel-dup-test-repo",
                older_ts,
                "axvel-dup-test-repo",
                older_ts,
            ],
        )
        .expect("insert verbatim duplicate");
        conn.execute(
            "INSERT INTO workspaces (id, root, created_at, name, last_opened_at, is_worktree, parent_repo_path, pinned, hidden)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, 0, 0)",
            axvel_core::rusqlite::params![
                ws_new_id.as_str(),
                r"C:\work\axvel-dup-test-repo",
                older_ts,
                "axvel-dup-test-repo",
                newer_ts,
            ],
        )
        .expect("insert canonical duplicate");
        conn.execute(
            "INSERT INTO sessions (id, workspace_id, title, mode, profile, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'auto', NULL, 'active', ?4, ?4)",
            axvel_core::rusqlite::params![
                sess_old_id.as_str(),
                ws_old_id.as_str(),
                "Old Session",
                older_ts,
            ],
        )
        .expect("insert session 1");
        conn.execute(
            "INSERT INTO sessions (id, workspace_id, title, mode, profile, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'auto', NULL, 'active', ?4, ?4)",
            axvel_core::rusqlite::params![
                sess_new_id.as_str(),
                ws_new_id.as_str(),
                "New Session",
                newer_ts,
            ],
        )
        .expect("insert session 2");
    }

    let reopened = Store::open(&db_path).await.expect("reopen store");
    let workspaces = reopened.list_workspaces().await.expect("list workspaces");
    assert_eq!(workspaces.len(), 1);
    let surviving = &workspaces[0];
    assert_eq!(
        surviving.root,
        PathBuf::from(r"C:\work\axvel-dup-test-repo")
    );
    assert!(surviving.pinned, "pinned status must be preserved");
    assert_eq!(
        surviving.last_opened_at.to_rfc3339(),
        "2026-06-01T12:00:00+00:00"
    );

    let sessions = reopened
        .list_sessions(Some(Path::new(r"C:\work\axvel-dup-test-repo")))
        .await
        .expect("list sessions");
    assert_eq!(sessions.len(), 2);
    assert!(sessions.iter().all(|s| s.workspace_id == surviving.id));

    reopened.shutdown().await;
}
