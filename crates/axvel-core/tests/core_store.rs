use axvel_core::rusqlite::Connection;
use axvel_core::store::migrations::MIGRATIONS;
use axvel_core::{AxvelConfig, AxvelPaths, BlobStore, CoreError, EventBus, Store};
use axvel_protocol::events::EventTopic;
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
    assert_eq!(store.schema_version().await.expect("version"), 1);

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
