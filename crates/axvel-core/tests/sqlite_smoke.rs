use axvel_core::rusqlite::{self, Connection};
use tempfile::TempDir;

#[test]
fn rusqlite_bundled_smoke() {
    assert!(!rusqlite::version().is_empty());

    let conn = Connection::open_in_memory().expect("open in-memory sqlite");
    conn.execute_batch(
        "CREATE TABLE kv (k TEXT PRIMARY KEY, v INTEGER NOT NULL);
         INSERT INTO kv (k, v) VALUES ('alpha', 42);",
    )
    .expect("create and insert");

    let val: i64 = conn
        .query_row("SELECT v FROM kv WHERE k = 'alpha'", [], |r| r.get(0))
        .expect("select round-trip");
    assert_eq!(val, 42);

    let json_val: i64 = conn
        .query_row("SELECT json_extract('{\"a\":1}', '$.a')", [], |r| r.get(0))
        .expect("json1 extension works");
    assert_eq!(json_val, 1);

    let dir = TempDir::new().expect("create tempdir");
    let db_path = dir.path().join("smoke.db");
    let file_conn = Connection::open(&db_path).expect("open file sqlite");
    let mode: String = file_conn
        .query_row("PRAGMA journal_mode=WAL;", [], |r| r.get(0))
        .expect("enable wal mode");
    assert_eq!(mode.to_ascii_lowercase(), "wal");
}
