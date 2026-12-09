//! SQLite schema migrations (`v1` Blueprint §8.5 + `v2` workspace registry metadata).

use std::sync::LazyLock;

use rusqlite_migration::{M, Migrations};

/// Initial v1 SQLite schema matching Blueprint §8.5.
const V1_SCHEMA: &str = r#"
CREATE TABLE workspaces (
    id         TEXT PRIMARY KEY,
    root       TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL
);

CREATE TABLE sessions (
    id           TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    title        TEXT NOT NULL,
    mode         TEXT NOT NULL,
    profile      TEXT,
    status       TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL
);
CREATE INDEX idx_sessions_workspace ON sessions(workspace_id, updated_at DESC);

CREATE TABLE turns (
    id            TEXT PRIMARY KEY,
    session_id    TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    idx           INTEGER NOT NULL,
    checkpoint_id TEXT,
    status        TEXT NOT NULL,
    usage_json    TEXT,
    started_at    TEXT NOT NULL,
    ended_at      TEXT
);
CREATE INDEX idx_turns_session_idx ON turns(session_id, idx);

CREATE TABLE messages (
    id           TEXT PRIMARY KEY,
    session_id   TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn_id      TEXT REFERENCES turns(id) ON DELETE SET NULL,
    seq          INTEGER NOT NULL,
    role         TEXT NOT NULL,
    content_json TEXT NOT NULL,
    tokens       INTEGER NOT NULL DEFAULT 0,
    tier         TEXT NOT NULL
);
CREATE INDEX idx_messages_session_seq ON messages(session_id, seq);

CREATE TABLE tool_calls (
    id          TEXT PRIMARY KEY,
    turn_id     TEXT NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    args_json   TEXT NOT NULL,
    decision    TEXT NOT NULL,
    ok          INTEGER NOT NULL,
    output_blob TEXT,
    duration_ms INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE compactions (
    id            TEXT PRIMARY KEY,
    session_id    TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    upto_seq      INTEGER NOT NULL,
    summary_json  TEXT NOT NULL,
    tokens_before INTEGER NOT NULL,
    tokens_after  INTEGER NOT NULL,
    created_at    TEXT NOT NULL
);

CREATE TABLE checkpoints (
    id         TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn_id    TEXT,
    git_oid    TEXT,
    msg_seq    INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE artifacts (
    id         TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    kind       TEXT NOT NULL,
    title      TEXT NOT NULL,
    version    INTEGER NOT NULL,
    body_blob  TEXT NOT NULL,
    meta_json  TEXT NOT NULL,
    status     TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE artifact_comments (
    id          TEXT PRIMARY KEY,
    artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
    anchor_json TEXT NOT NULL,
    body        TEXT NOT NULL,
    author      TEXT NOT NULL,
    resolved    INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL
);

CREATE TABLE tasks (
    id            TEXT PRIMARY KEY,
    session_id    TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    parent_id     TEXT,
    role          TEXT NOT NULL,
    title         TEXT NOT NULL,
    status        TEXT NOT NULL,
    worktree_path TEXT,
    branch        TEXT,
    result_json   TEXT
);

CREATE TABLE task_edges (
    from_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    to_id   TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    PRIMARY KEY (from_id, to_id)
);

CREATE TABLE approvals (
    id         TEXT PRIMARY KEY,
    session_id TEXT,
    tool       TEXT NOT NULL,
    pattern    TEXT NOT NULL,
    decision   TEXT NOT NULL,
    scope      TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE endpoints (
    id           TEXT PRIMARY KEY,
    kind         TEXT NOT NULL,
    base_url     TEXT NOT NULL,
    key_ref      TEXT,
    models_json  TEXT NOT NULL,
    routing_json TEXT NOT NULL,
    health_json  TEXT
);

CREATE TABLE installed_models (
    id        TEXT PRIMARY KEY,
    repo      TEXT NOT NULL,
    file      TEXT NOT NULL,
    path      TEXT NOT NULL,
    sha256    TEXT NOT NULL,
    bytes     INTEGER NOT NULL,
    format    TEXT NOT NULL,
    quant     TEXT,
    meta_json TEXT NOT NULL
);

CREATE TABLE downloads (
    id         TEXT PRIMARY KEY,
    url        TEXT NOT NULL,
    path       TEXT NOT NULL,
    bytes_done INTEGER NOT NULL DEFAULT 0,
    total      INTEGER,
    sha256     TEXT,
    state_json TEXT NOT NULL,
    status     TEXT NOT NULL
);

CREATE TABLE events (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT,
    topic      TEXT NOT NULL,
    data_json  TEXT NOT NULL,
    ts         TEXT NOT NULL
);
CREATE INDEX idx_events_session_seq ON events(session_id, seq);

CREATE TABLE blobs (
    hash       TEXT PRIMARY KEY,
    bytes      INTEGER NOT NULL,
    mime       TEXT NOT NULL,
    created_at TEXT NOT NULL
);
"#;

/// v2 migration: extend `workspaces` with name, last_opened_at, worktree metadata, pinned, and hidden flags.
const V2_WORKSPACES_METADATA: &str = r#"
ALTER TABLE workspaces ADD COLUMN name TEXT NOT NULL DEFAULT '';
ALTER TABLE workspaces ADD COLUMN last_opened_at TEXT NOT NULL DEFAULT '';
ALTER TABLE workspaces ADD COLUMN is_worktree INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspaces ADD COLUMN parent_repo_path TEXT;
ALTER TABLE workspaces ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspaces ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
UPDATE workspaces SET last_opened_at = created_at WHERE last_opened_at = '';
CREATE INDEX IF NOT EXISTS idx_workspaces_sort ON workspaces(hidden, pinned DESC, last_opened_at DESC);
"#;

/// Compiled workspace SQLite migrations.
pub static MIGRATIONS: LazyLock<Migrations<'static>> =
    LazyLock::new(|| Migrations::new(vec![M::up(V1_SCHEMA), M::up(V2_WORKSPACES_METADATA)]));
