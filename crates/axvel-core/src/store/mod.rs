//! Single-writer SQLite store actor (WAL mode, `rusqlite_migration`, async handle).

pub mod migrations;

use std::path::{Path, PathBuf};
use std::thread;

use axvel_protocol::events::{EventEnvelope, EventTopic};
use axvel_protocol::ids::{SessionId, WorkspaceId};
use axvel_protocol::methods::{SessionMode, SessionSummary};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::error::CoreError;
use crate::store::migrations::MIGRATIONS;

/// Stored workspace record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRecord {
    /// Workspace identifier.
    pub id: WorkspaceId,
    /// Canonicalized or user-supplied workspace root path.
    pub root: PathBuf,
    /// UTC creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Stored blob index row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobRecord {
    /// Hex-encoded BLAKE3 digest.
    pub hash: String,
    /// Payload size in bytes.
    pub bytes: u64,
    /// MIME type.
    pub mime: String,
    /// UTC creation timestamp.
    pub created_at: DateTime<Utc>,
}

enum DbCmd {
    SchemaVersion(oneshot::Sender<Result<usize, CoreError>>),
    UpsertWorkspace {
        root: PathBuf,
        reply: oneshot::Sender<Result<WorkspaceRecord, CoreError>>,
    },
    CreateSession {
        workspace: PathBuf,
        title: String,
        mode: SessionMode,
        profile: Option<String>,
        reply: oneshot::Sender<Result<SessionSummary, CoreError>>,
    },
    GetSession {
        id: SessionId,
        reply: oneshot::Sender<Result<SessionSummary, CoreError>>,
    },
    ListSessions {
        workspace: Option<PathBuf>,
        reply: oneshot::Sender<Result<Vec<SessionSummary>, CoreError>>,
    },
    RenameSession {
        id: SessionId,
        title: String,
        reply: oneshot::Sender<Result<SessionSummary, CoreError>>,
    },
    DeleteSession {
        id: SessionId,
        reply: oneshot::Sender<Result<bool, CoreError>>,
    },
    RecordBlob {
        hash: String,
        bytes: u64,
        mime: String,
        reply: oneshot::Sender<Result<BlobRecord, CoreError>>,
    },
    GetBlobMeta {
        hash: String,
        reply: oneshot::Sender<Result<Option<BlobRecord>, CoreError>>,
    },
    AppendEvent {
        session_id: Option<SessionId>,
        topic: EventTopic,
        data: Value,
        max_rows: usize,
        reply: oneshot::Sender<Result<EventEnvelope, CoreError>>,
    },
    QueryEventsSince {
        since_seq: u64,
        session_id: Option<SessionId>,
        topics: Vec<EventTopic>,
        limit: usize,
        reply: oneshot::Sender<Result<Vec<EventEnvelope>, CoreError>>,
    },
    LatestEventSeq(oneshot::Sender<Result<u64, CoreError>>),
    Shutdown(oneshot::Sender<()>),
}

/// Async handle to the single-writer SQLite actor thread.
#[derive(Clone)]
pub struct Store {
    tx: mpsc::Sender<DbCmd>,
}

impl Store {
    /// Open (or create) an on-disk SQLite database in WAL mode and run migrations.
    pub async fn open(path: &Path) -> Result<Self, CoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let path_owned = path.to_path_buf();
        Self::spawn_actor(move || open_file_connection(&path_owned)).await
    }

    /// Open an isolated in-memory SQLite database (primarily for tests) and run migrations.
    pub async fn open_in_memory() -> Result<Self, CoreError> {
        Self::spawn_actor(open_memory_connection).await
    }

    async fn spawn_actor<F>(opener: F) -> Result<Self, CoreError>
    where
        F: FnOnce() -> Result<Connection, CoreError> + Send + 'static,
    {
        let (init_tx, init_rx) = oneshot::channel::<Result<(), CoreError>>();
        let (tx, mut rx) = mpsc::channel::<DbCmd>(256);

        thread::Builder::new()
            .name("axvel-sqlite-actor".into())
            .spawn(move || {
                let mut conn = match opener() {
                    Ok(c) => {
                        let _ = init_tx.send(Ok(()));
                        c
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };

                while let Some(cmd) = rx.blocking_recv() {
                    match cmd {
                        DbCmd::SchemaVersion(reply) => {
                            let _ = reply.send(query_schema_version(&conn));
                        }
                        DbCmd::UpsertWorkspace { root, reply } => {
                            let _ = reply.send(upsert_workspace(&conn, &root));
                        }
                        DbCmd::CreateSession {
                            workspace,
                            title,
                            mode,
                            profile,
                            reply,
                        } => {
                            let _ = reply.send(create_session(
                                &mut conn,
                                &workspace,
                                &title,
                                mode,
                                profile.as_deref(),
                            ));
                        }
                        DbCmd::GetSession { id, reply } => {
                            let _ = reply.send(get_session(&conn, &id));
                        }
                        DbCmd::ListSessions { workspace, reply } => {
                            let _ = reply.send(list_sessions(&conn, workspace.as_deref()));
                        }
                        DbCmd::RenameSession { id, title, reply } => {
                            let _ = reply.send(rename_session(&conn, &id, &title));
                        }
                        DbCmd::DeleteSession { id, reply } => {
                            let _ = reply.send(delete_session(&conn, &id));
                        }
                        DbCmd::RecordBlob {
                            hash,
                            bytes,
                            mime,
                            reply,
                        } => {
                            let _ = reply.send(record_blob(&conn, &hash, bytes, &mime));
                        }
                        DbCmd::GetBlobMeta { hash, reply } => {
                            let _ = reply.send(get_blob_meta(&conn, &hash));
                        }
                        DbCmd::AppendEvent {
                            session_id,
                            topic,
                            data,
                            max_rows,
                            reply,
                        } => {
                            let _ = reply.send(append_event(
                                &mut conn,
                                session_id.as_ref(),
                                topic,
                                &data,
                                max_rows,
                            ));
                        }
                        DbCmd::QueryEventsSince {
                            since_seq,
                            session_id,
                            topics,
                            limit,
                            reply,
                        } => {
                            let _ = reply.send(query_events_since(
                                &conn,
                                since_seq,
                                session_id.as_ref(),
                                &topics,
                                limit,
                            ));
                        }
                        DbCmd::LatestEventSeq(reply) => {
                            let _ = reply.send(latest_event_seq(&conn));
                        }
                        DbCmd::Shutdown(reply) => {
                            let _ = reply.send(());
                            break;
                        }
                    }
                }
            })
            .map_err(CoreError::Io)?;

        init_rx.await.map_err(|_| CoreError::StoreClosed)??;
        Ok(Self { tx })
    }

    async fn call<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<Result<T, CoreError>>) -> DbCmd,
    ) -> Result<T, CoreError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(build(reply_tx))
            .await
            .map_err(|_| CoreError::StoreClosed)?;
        reply_rx.await.map_err(|_| CoreError::StoreClosed)?
    }

    /// Return the current SQLite `PRAGMA user_version` schema level.
    pub async fn schema_version(&self) -> Result<usize, CoreError> {
        self.call(DbCmd::SchemaVersion).await
    }

    /// Insert or fetch the workspace row for `root`.
    pub async fn upsert_workspace(&self, root: &Path) -> Result<WorkspaceRecord, CoreError> {
        let root_owned = root.to_path_buf();
        self.call(|reply| DbCmd::UpsertWorkspace {
            root: root_owned,
            reply,
        })
        .await
    }

    /// Create a new session (auto-creating the workspace row if absent).
    pub async fn create_session(
        &self,
        workspace: &Path,
        title: impl Into<String>,
        mode: SessionMode,
        profile: Option<String>,
    ) -> Result<SessionSummary, CoreError> {
        let workspace_owned = workspace.to_path_buf();
        let title_owned = title.into();
        self.call(|reply| DbCmd::CreateSession {
            workspace: workspace_owned,
            title: title_owned,
            mode,
            profile,
            reply,
        })
        .await
    }

    /// Retrieve a session by ID.
    pub async fn get_session(&self, id: &SessionId) -> Result<SessionSummary, CoreError> {
        let id = id.clone();
        self.call(|reply| DbCmd::GetSession { id, reply }).await
    }

    /// List sessions, optionally filtered by workspace root.
    pub async fn list_sessions(
        &self,
        workspace: Option<&Path>,
    ) -> Result<Vec<SessionSummary>, CoreError> {
        let workspace = workspace.map(Path::to_path_buf);
        self.call(|reply| DbCmd::ListSessions { workspace, reply })
            .await
    }

    /// Rename an existing session.
    pub async fn rename_session(
        &self,
        id: &SessionId,
        title: impl Into<String>,
    ) -> Result<SessionSummary, CoreError> {
        let id = id.clone();
        let title = title.into();
        self.call(|reply| DbCmd::RenameSession { id, title, reply })
            .await
    }

    /// Delete a session by ID. Returns `true` if a row was removed.
    pub async fn delete_session(&self, id: &SessionId) -> Result<bool, CoreError> {
        let id = id.clone();
        self.call(|reply| DbCmd::DeleteSession { id, reply }).await
    }

    /// Record or update metadata for a stored content-addressed blob.
    pub async fn record_blob(
        &self,
        hash: impl Into<String>,
        bytes: u64,
        mime: impl Into<String>,
    ) -> Result<BlobRecord, CoreError> {
        let hash = hash.into();
        let mime = mime.into();
        self.call(|reply| DbCmd::RecordBlob {
            hash,
            bytes,
            mime,
            reply,
        })
        .await
    }

    /// Fetch recorded metadata for a blob hash if present.
    pub async fn get_blob_meta(
        &self,
        hash: impl Into<String>,
    ) -> Result<Option<BlobRecord>, CoreError> {
        let hash = hash.into();
        self.call(|reply| DbCmd::GetBlobMeta { hash, reply }).await
    }

    /// Append an event to the SQLite event log, assigning a monotonic `seq` and ring-trimming old rows.
    pub async fn append_event(
        &self,
        session_id: Option<SessionId>,
        topic: EventTopic,
        data: Value,
        max_rows: usize,
    ) -> Result<EventEnvelope, CoreError> {
        self.call(|reply| DbCmd::AppendEvent {
            session_id,
            topic,
            data,
            max_rows,
            reply,
        })
        .await
    }

    /// Replay events strictly after `since_seq` (`seq > since_seq`) matching optional filters.
    pub async fn query_events_since(
        &self,
        since_seq: u64,
        session_id: Option<SessionId>,
        topics: Vec<EventTopic>,
        limit: usize,
    ) -> Result<Vec<EventEnvelope>, CoreError> {
        self.call(|reply| DbCmd::QueryEventsSince {
            since_seq,
            session_id,
            topics,
            limit,
            reply,
        })
        .await
    }

    /// Return the highest persisted event `seq`, or `0` if the log is empty.
    pub async fn latest_event_seq(&self) -> Result<u64, CoreError> {
        self.call(DbCmd::LatestEventSeq).await
    }

    /// Gracefully flush and stop the SQLite actor thread.
    pub async fn shutdown(&self) {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(DbCmd::Shutdown(tx)).await.is_ok() {
            let _ = rx.await;
        }
    }
}

fn open_file_connection(path: &Path) -> Result<Connection, CoreError> {
    let mut conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA foreign_keys=ON;
         PRAGMA busy_timeout=5000;",
    )?;
    MIGRATIONS.to_latest(&mut conn)?;
    Ok(conn)
}

fn open_memory_connection() -> Result<Connection, CoreError> {
    let mut conn = Connection::open_in_memory()?;
    conn.execute_batch("PRAGMA foreign_keys=ON;")?;
    MIGRATIONS.to_latest(&mut conn)?;
    Ok(conn)
}

fn query_schema_version(conn: &Connection) -> Result<usize, CoreError> {
    let ver: i64 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
    Ok(usize::try_from(ver.max(0)).unwrap_or(0))
}

fn upsert_workspace(conn: &Connection, root: &Path) -> Result<WorkspaceRecord, CoreError> {
    let root_str = root.to_string_lossy().into_owned();
    if let Some(existing) = conn
        .query_row(
            "SELECT id, root, created_at FROM workspaces WHERE root = ?1",
            params![root_str],
            |row| {
                let id_raw: String = row.get(0)?;
                let root_raw: String = row.get(1)?;
                let ts_raw: String = row.get(2)?;
                Ok((id_raw, root_raw, ts_raw))
            },
        )
        .optional()?
    {
        return Ok(WorkspaceRecord {
            id: existing.0.parse()?,
            root: PathBuf::from(existing.1),
            created_at: parse_ts(&existing.2)?,
        });
    }

    let id = WorkspaceId::new();
    let now = Utc::now();
    conn.execute(
        "INSERT INTO workspaces (id, root, created_at) VALUES (?1, ?2, ?3)",
        params![id.as_str(), root_str, now.to_rfc3339()],
    )?;
    Ok(WorkspaceRecord {
        id,
        root: root.to_path_buf(),
        created_at: now,
    })
}

fn create_session(
    conn: &mut Connection,
    workspace: &Path,
    title: &str,
    mode: SessionMode,
    profile: Option<&str>,
) -> Result<SessionSummary, CoreError> {
    let ws = upsert_workspace(conn, workspace)?;
    let id = SessionId::new();
    let now = Utc::now();
    let now_str = now.to_rfc3339();
    let mode_str = mode_to_str(mode);
    let status = "active";

    conn.execute(
        "INSERT INTO sessions (id, workspace_id, title, mode, profile, status, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id.as_str(),
            ws.id.as_str(),
            title,
            mode_str,
            profile,
            status,
            now_str,
            now_str
        ],
    )?;

    Ok(SessionSummary {
        id,
        workspace_id: ws.id,
        workspace_root: ws.root,
        title: title.to_owned(),
        mode,
        profile: profile.map(str::to_owned),
        status: status.to_owned(),
        created_at: now,
        updated_at: now,
    })
}

fn get_session(conn: &Connection, id: &SessionId) -> Result<SessionSummary, CoreError> {
    conn.query_row(
        "SELECT s.id, s.workspace_id, w.root, s.title, s.mode, s.profile, s.status, s.created_at, s.updated_at
         FROM sessions s
         JOIN workspaces w ON w.id = s.workspace_id
         WHERE s.id = ?1",
        params![id.as_str()],
        row_to_session_summary,
    )
    .optional()?
    .ok_or_else(|| CoreError::NotFound(format!("session {id}")))?
}

fn list_sessions(
    conn: &Connection,
    workspace: Option<&Path>,
) -> Result<Vec<SessionSummary>, CoreError> {
    let mut out = Vec::new();
    if let Some(ws_root) = workspace {
        let root_str = ws_root.to_string_lossy().into_owned();
        let mut stmt = conn.prepare(
            "SELECT s.id, s.workspace_id, w.root, s.title, s.mode, s.profile, s.status, s.created_at, s.updated_at
             FROM sessions s
             JOIN workspaces w ON w.id = s.workspace_id
             WHERE w.root = ?1
             ORDER BY s.updated_at DESC",
        )?;
        let rows = stmt.query_map(params![root_str], row_to_session_summary)?;
        for item in rows {
            out.push(item??);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT s.id, s.workspace_id, w.root, s.title, s.mode, s.profile, s.status, s.created_at, s.updated_at
             FROM sessions s
             JOIN workspaces w ON w.id = s.workspace_id
             ORDER BY s.updated_at DESC",
        )?;
        let rows = stmt.query_map([], row_to_session_summary)?;
        for item in rows {
            out.push(item??);
        }
    }
    Ok(out)
}

fn rename_session(
    conn: &Connection,
    id: &SessionId,
    title: &str,
) -> Result<SessionSummary, CoreError> {
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(
        "UPDATE sessions SET title = ?1, updated_at = ?2 WHERE id = ?3",
        params![title, now, id.as_str()],
    )?;
    if changed == 0 {
        return Err(CoreError::NotFound(format!("session {id}")));
    }
    get_session(conn, id)
}

fn delete_session(conn: &Connection, id: &SessionId) -> Result<bool, CoreError> {
    let changed = conn.execute("DELETE FROM sessions WHERE id = ?1", params![id.as_str()])?;
    Ok(changed > 0)
}

fn record_blob(
    conn: &Connection,
    hash: &str,
    bytes: u64,
    mime: &str,
) -> Result<BlobRecord, CoreError> {
    let now = Utc::now();
    let bytes_i64 = i64::try_from(bytes).unwrap_or(i64::MAX);
    conn.execute(
        "INSERT INTO blobs (hash, bytes, mime, created_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(hash) DO UPDATE SET bytes = excluded.bytes, mime = excluded.mime",
        params![hash, bytes_i64, mime, now.to_rfc3339()],
    )?;
    Ok(BlobRecord {
        hash: hash.to_owned(),
        bytes,
        mime: mime.to_owned(),
        created_at: now,
    })
}

fn get_blob_meta(conn: &Connection, hash: &str) -> Result<Option<BlobRecord>, CoreError> {
    let row = conn
        .query_row(
            "SELECT hash, bytes, mime, created_at FROM blobs WHERE hash = ?1",
            params![hash],
            |r| {
                let hash: String = r.get(0)?;
                let bytes: i64 = r.get(1)?;
                let mime: String = r.get(2)?;
                let ts: String = r.get(3)?;
                Ok((hash, bytes, mime, ts))
            },
        )
        .optional()?;

    match row {
        Some((hash, bytes, mime, ts)) => Ok(Some(BlobRecord {
            hash,
            bytes: u64::try_from(bytes.max(0)).unwrap_or(0),
            mime,
            created_at: parse_ts(&ts)?,
        })),
        None => Ok(None),
    }
}

fn append_event(
    conn: &mut Connection,
    session_id: Option<&SessionId>,
    topic: EventTopic,
    data: &Value,
    max_rows: usize,
) -> Result<EventEnvelope, CoreError> {
    let ts = Utc::now();
    let ts_str = ts.to_rfc3339();
    let data_json = serde_json::to_string(data)?;
    let tx = conn.transaction()?;

    tx.execute(
        "INSERT INTO events (session_id, topic, data_json, ts) VALUES (?1, ?2, ?3, ?4)",
        params![
            session_id.map(SessionId::as_str),
            topic.as_str(),
            data_json,
            ts_str
        ],
    )?;
    let seq_i64 = tx.last_insert_rowid();
    let seq = u64::try_from(seq_i64.max(0)).unwrap_or(0);

    if max_rows > 0 {
        let cutoff = seq.saturating_sub(u64::try_from(max_rows).unwrap_or(u64::MAX));
        if cutoff > 0 {
            let cutoff_i64 = i64::try_from(cutoff).unwrap_or(i64::MAX);
            tx.execute("DELETE FROM events WHERE seq <= ?1", params![cutoff_i64])?;
        }
    }

    tx.commit()?;

    Ok(EventEnvelope {
        seq,
        ts,
        session_id: session_id.cloned(),
        topic,
        data: data.clone(),
    })
}

fn query_events_since(
    conn: &Connection,
    since_seq: u64,
    session_id: Option<&SessionId>,
    topics: &[EventTopic],
    limit: usize,
) -> Result<Vec<EventEnvelope>, CoreError> {
    let since_i64 = i64::try_from(since_seq).unwrap_or(i64::MAX);
    let limit_i64 = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);

    let mut stmt = conn.prepare(
        "SELECT seq, session_id, topic, data_json, ts
         FROM events
         WHERE seq > ?1 AND (?2 IS NULL OR session_id = ?2)
         ORDER BY seq ASC
         LIMIT ?3",
    )?;
    let session_str = session_id.map(SessionId::as_str);
    let rows = stmt.query_map(params![since_i64, session_str, limit_i64], |r| {
        let seq: i64 = r.get(0)?;
        let sid: Option<String> = r.get(1)?;
        let topic: String = r.get(2)?;
        let data_json: String = r.get(3)?;
        let ts: String = r.get(4)?;
        Ok((seq, sid, topic, data_json, ts))
    })?;

    let mut events = Vec::new();
    for item in rows {
        let (seq, sid, topic_str, data_json, ts_str) = item?;
        let topic: EventTopic = topic_str.parse()?;
        if !topics.is_empty() && !topics.contains(&topic) {
            continue;
        }
        let session_id = sid.map(|s| s.parse()).transpose()?;
        let data: Value = serde_json::from_str(&data_json)?;
        let ts = parse_ts(&ts_str)?;
        events.push(EventEnvelope {
            seq: u64::try_from(seq.max(0)).unwrap_or(0),
            ts,
            session_id,
            topic,
            data,
        });
    }
    Ok(events)
}

fn latest_event_seq(conn: &Connection) -> Result<u64, CoreError> {
    let max_seq: Option<i64> = conn.query_row("SELECT MAX(seq) FROM events", [], |r| r.get(0))?;
    Ok(u64::try_from(max_seq.unwrap_or(0).max(0)).unwrap_or(0))
}

fn row_to_session_summary(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<SessionSummary, CoreError>> {
    let id_raw: String = row.get(0)?;
    let ws_id_raw: String = row.get(1)?;
    let ws_root: String = row.get(2)?;
    let title: String = row.get(3)?;
    let mode_raw: String = row.get(4)?;
    let profile: Option<String> = row.get(5)?;
    let status: String = row.get(6)?;
    let created_raw: String = row.get(7)?;
    let updated_raw: String = row.get(8)?;

    Ok((|| {
        Ok(SessionSummary {
            id: id_raw.parse()?,
            workspace_id: ws_id_raw.parse()?,
            workspace_root: PathBuf::from(ws_root),
            title,
            mode: str_to_mode(&mode_raw)?,
            profile,
            status,
            created_at: parse_ts(&created_raw)?,
            updated_at: parse_ts(&updated_raw)?,
        })
    })())
}

fn parse_ts(raw: &str) -> Result<DateTime<Utc>, CoreError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|err| CoreError::Config(format!("invalid RFC3339 timestamp '{raw}': {err}")))
}

fn mode_to_str(mode: SessionMode) -> &'static str {
    match mode {
        SessionMode::Plan => "plan",
        SessionMode::Direct => "direct",
        SessionMode::Orchestrate => "orchestrate",
    }
}

fn str_to_mode(raw: &str) -> Result<SessionMode, CoreError> {
    match raw {
        "plan" => Ok(SessionMode::Plan),
        "direct" => Ok(SessionMode::Direct),
        "orchestrate" => Ok(SessionMode::Orchestrate),
        other => Err(CoreError::Config(format!("unknown session mode '{other}'"))),
    }
}
