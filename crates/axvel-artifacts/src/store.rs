//! SQLite + BLAKE3 blob persistence for versioned artifacts and inline review comments.

use axvel_core::rusqlite::{self, OptionalExtension, params};
use axvel_core::{BlobStore, CoreError, Store};
use chrono::{DateTime, Utc};
use ulid::Ulid;

use crate::error::ArtifactError;
use crate::model::{
    AddCommentRequest, ArtifactComment, ArtifactDocument, ArtifactKind, ArtifactStatus,
    ArtifactSummary, ArtifactVersion, CreateArtifactRequest,
};

const ARTIFACT_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS artifact_items (
    artifact_id    TEXT PRIMARY KEY,
    session_id     TEXT NOT NULL,
    run_id         TEXT,
    node_id        TEXT,
    kind           TEXT NOT NULL,
    title          TEXT NOT NULL,
    latest_version INTEGER NOT NULL,
    status         TEXT NOT NULL,
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_artifact_items_session
    ON artifact_items(session_id, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_artifact_items_run
    ON artifact_items(run_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS artifact_versions (
    artifact_id TEXT NOT NULL REFERENCES artifact_items(artifact_id) ON DELETE CASCADE,
    version     INTEGER NOT NULL,
    body_hash   TEXT NOT NULL,
    bytes       INTEGER NOT NULL,
    mime        TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    PRIMARY KEY (artifact_id, version)
);

CREATE TABLE IF NOT EXISTS artifact_inline_comments (
    comment_id  TEXT PRIMARY KEY,
    artifact_id TEXT NOT NULL REFERENCES artifact_items(artifact_id) ON DELETE CASCADE,
    version     INTEGER NOT NULL,
    line_start  INTEGER,
    line_end    INTEGER,
    section     TEXT,
    author      TEXT NOT NULL,
    body        TEXT NOT NULL,
    resolved    INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_artifact_inline_comments_ver
    ON artifact_inline_comments(artifact_id, version, created_at ASC);
"#;

/// Persistent store for versioned artifacts and anchored inline review comments.
#[derive(Clone)]
pub struct ArtifactStore {
    store: Store,
    blobs: BlobStore,
}

impl ArtifactStore {
    /// Initialize schema tables on `store` and bind to the shared `blobs` store.
    pub async fn new(store: Store, blobs: BlobStore) -> Result<Self, ArtifactError> {
        store
            .with_connection(|conn| {
                conn.execute_batch(ARTIFACT_SCHEMA_SQL)?;
                Ok(())
            })
            .await?;
        Ok(Self { store, blobs })
    }

    /// Borrow the underlying content-addressed BLAKE3 blob store.
    #[must_use]
    pub fn blobs(&self) -> &BlobStore {
        &self.blobs
    }

    /// Create a brand-new artifact at `v1`, persisting its immutable content in `BlobStore`.
    pub async fn create_artifact(
        &self,
        req: CreateArtifactRequest,
    ) -> Result<ArtifactDocument, ArtifactError> {
        let title = req.title.trim().to_owned();
        if title.is_empty() {
            return Err(ArtifactError::InvalidInput(
                "artifact title must not be empty".into(),
            ));
        }

        let blob = self
            .blobs
            .put_bytes(req.content.as_bytes(), "text/markdown")?;
        self.store
            .record_blob(&blob.hash, blob.bytes, &blob.mime)
            .await?;

        let artifact_id = format!("art_{}", Ulid::generate());
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let bytes_i64 = i64::try_from(blob.bytes).unwrap_or(i64::MAX);
        let hash = blob.hash.clone();
        let mime = blob.mime.clone();
        let session_id = req.session_id.clone();
        let run_id = req.run_id.clone();
        let node_id = req.node_id.clone();
        let kind = req.kind;
        let status = req.status;
        let title_clone = title.clone();
        let aid_clone = artifact_id.clone();

        self.store
            .with_connection(move |conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO artifact_items
                        (artifact_id, session_id, run_id, node_id, kind, title, latest_version, status, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9)",
                    params![
                        aid_clone,
                        session_id,
                        run_id,
                        node_id,
                        kind.as_str(),
                        title_clone,
                        status.as_str(),
                        now_str,
                        now_str,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO artifact_versions
                        (artifact_id, version, body_hash, bytes, mime, created_at)
                     VALUES (?1, 1, ?2, ?3, ?4, ?5)",
                    params![aid_clone, hash, bytes_i64, mime, now_str],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        self.get_artifact(&artifact_id, Some(1)).await
    }

    /// Append an immutable `v(n+1)` revision to an existing artifact.
    pub async fn add_version(
        &self,
        artifact_id: &str,
        content: &str,
        title: Option<&str>,
        status: Option<ArtifactStatus>,
    ) -> Result<ArtifactDocument, ArtifactError> {
        let blob = self.blobs.put_bytes(content.as_bytes(), "text/markdown")?;
        self.store
            .record_blob(&blob.hash, blob.bytes, &blob.mime)
            .await?;

        let aid = artifact_id.to_owned();
        let title_override = title.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        let status_override = status.map(|s| s.as_str().to_owned());
        let now_str = Utc::now().to_rfc3339();
        let bytes_i64 = i64::try_from(blob.bytes).unwrap_or(i64::MAX);
        let hash = blob.hash.clone();
        let mime = blob.mime.clone();

        let new_version: u32 = self
            .store
            .with_connection(move |conn| {
                let tx = conn.transaction()?;
                let current: Option<(u32, String, String)> = tx
                    .query_row(
                        "SELECT latest_version, title, status FROM artifact_items WHERE artifact_id = ?1",
                        params![aid],
                        |row| Ok((row.get::<_, u32>(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                let Some((cur_ver, cur_title, cur_status)) = current else {
                    return Err(CoreError::NotFound(format!("artifact {aid}")));
                };

                let next_ver = cur_ver.saturating_add(1);
                let next_title = title_override.unwrap_or(cur_title);
                let next_status = status_override.unwrap_or(cur_status);

                tx.execute(
                    "INSERT INTO artifact_versions
                        (artifact_id, version, body_hash, bytes, mime, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![aid, next_ver, hash, bytes_i64, mime, now_str],
                )?;
                tx.execute(
                    "UPDATE artifact_items
                     SET latest_version = ?2, title = ?3, status = ?4, updated_at = ?5
                     WHERE artifact_id = ?1",
                    params![aid, next_ver, next_title, next_status, now_str],
                )?;
                tx.commit()?;
                Ok(next_ver)
            })
            .await
            .map_err(map_core_not_found)?;

        self.get_artifact(artifact_id, Some(new_version)).await
    }

    /// List artifact summaries optionally filtered by `session_id` and/or `run_id`.
    pub async fn list_artifacts(
        &self,
        session_id: Option<&str>,
        run_id: Option<&str>,
    ) -> Result<Vec<ArtifactSummary>, ArtifactError> {
        let session_filter = session_id.map(str::to_owned);
        let run_filter = run_id.map(str::to_owned);
        let rows = self
            .store
            .with_connection(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT
                        i.artifact_id,
                        i.session_id,
                        i.run_id,
                        i.node_id,
                        i.kind,
                        i.title,
                        i.latest_version,
                        i.status,
                        v.body_hash,
                        (SELECT COUNT(*) FROM artifact_inline_comments c
                         WHERE c.artifact_id = i.artifact_id AND c.resolved = 0) AS unresolved_cnt,
                        i.created_at,
                        i.updated_at
                     FROM artifact_items i
                     JOIN artifact_versions v
                       ON v.artifact_id = i.artifact_id AND v.version = i.latest_version
                     WHERE (?1 IS NULL OR i.session_id = ?1)
                       AND (?2 IS NULL OR i.run_id = ?2)
                     ORDER BY i.updated_at DESC, i.artifact_id DESC",
                )?;
                let mapped = stmt.query_map(params![session_filter, run_filter], row_to_summary)?;
                let mut out = Vec::new();
                for item in mapped {
                    out.push(item?);
                }
                Ok(out)
            })
            .await?;

        rows.into_iter().map(raw_to_summary).collect()
    }

    /// Fetch a full artifact document (latest version or specific `version`) plus version history and comments.
    pub async fn get_artifact(
        &self,
        artifact_id: &str,
        version: Option<u32>,
    ) -> Result<ArtifactDocument, ArtifactError> {
        let aid = artifact_id.to_owned();
        let data = self
            .store
            .with_connection(move |conn| {
                let item = conn
                    .query_row(
                        "SELECT artifact_id, session_id, run_id, node_id, kind, title, latest_version, status, created_at, updated_at
                         FROM artifact_items WHERE artifact_id = ?1",
                        params![aid],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, Option<String>>(2)?,
                                row.get::<_, Option<String>>(3)?,
                                row.get::<_, String>(4)?,
                                row.get::<_, String>(5)?,
                                row.get::<_, u32>(6)?,
                                row.get::<_, String>(7)?,
                                row.get::<_, String>(8)?,
                                row.get::<_, String>(9)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some(item) = item else {
                    return Err(CoreError::NotFound(format!("artifact {aid}")));
                };

                let mut ver_stmt = conn.prepare(
                    "SELECT version, body_hash, bytes, created_at
                     FROM artifact_versions
                     WHERE artifact_id = ?1
                     ORDER BY version ASC",
                )?;
                let versions_raw: Vec<(u32, String, i64, String)> = ver_stmt
                    .query_map(params![aid], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let target_version = version.unwrap_or(item.6);

                let mut cmt_stmt = conn.prepare(
                    "SELECT comment_id, artifact_id, version, line_start, line_end, section, author, body, resolved, created_at
                     FROM artifact_inline_comments
                     WHERE artifact_id = ?1 AND version = ?2
                     ORDER BY created_at ASC, comment_id ASC",
                )?;
                let comments_raw = cmt_stmt
                    .query_map(params![aid, target_version], row_to_comment)?
                    .collect::<Result<Vec<_>, _>>()?;

                Ok((item, target_version, versions_raw, comments_raw))
            })
            .await
            .map_err(map_core_not_found)?;

        let (item, target_version, versions_raw, comments_raw) = data;
        let versions: Vec<ArtifactVersion> = versions_raw
            .into_iter()
            .map(|(v, body_hash, bytes, created_at)| {
                Ok(ArtifactVersion {
                    version: v,
                    body_hash,
                    bytes: u64::try_from(bytes.max(0)).unwrap_or(0),
                    created_at: parse_ts(&created_at)?,
                })
            })
            .collect::<Result<Vec<_>, ArtifactError>>()?;

        let selected = versions
            .iter()
            .find(|v| v.version == target_version)
            .ok_or_else(|| ArtifactError::InvalidVersion {
                artifact_id: artifact_id.to_owned(),
                version: target_version,
            })?;

        let raw_bytes = self.blobs.get_bytes(&selected.body_hash)?;
        let content = String::from_utf8(raw_bytes)?;
        let comments = comments_raw
            .into_iter()
            .map(raw_to_comment)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(ArtifactDocument {
            artifact_id: item.0,
            session_id: item.1,
            run_id: item.2,
            node_id: item.3,
            kind: ArtifactKind::parse(&item.4)?,
            title: item.5,
            version: target_version,
            latest_version: item.6,
            status: ArtifactStatus::parse(&item.7)?,
            body_hash: selected.body_hash.clone(),
            content,
            versions,
            comments,
            created_at: parse_ts(&item.8)?,
            updated_at: parse_ts(&item.9)?,
        })
    }

    /// Add an anchored inline review comment to an artifact version (defaults to latest version).
    pub async fn add_comment(
        &self,
        req: AddCommentRequest,
    ) -> Result<ArtifactComment, ArtifactError> {
        let body = req.body.trim().to_owned();
        if body.is_empty() {
            return Err(ArtifactError::InvalidInput(
                "comment body must not be empty".into(),
            ));
        }
        if let (Some(start), Some(end)) = (req.line_start, req.line_end)
            && start > end
        {
            return Err(ArtifactError::InvalidInput(format!(
                "line_start ({start}) must be <= line_end ({end})"
            )));
        }

        let comment_id = format!("cmt_{}", Ulid::generate());
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let aid = req.artifact_id.clone();
        let req_version = req.version;
        let line_start = req.line_start;
        let line_end = req.line_end;
        let section = req
            .section
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let author = if req.author.trim().is_empty() {
            "user".to_owned()
        } else {
            req.author.trim().to_owned()
        };
        let cid_clone = comment_id.clone();
        let body_clone = body.clone();
        let section_clone = section.clone();
        let author_clone = author.clone();

        let target_version = self
            .store
            .with_connection(move |conn| {
                let latest: Option<u32> = conn
                    .query_row(
                        "SELECT latest_version FROM artifact_items WHERE artifact_id = ?1",
                        params![aid],
                        |row| row.get(0),
                    )
                    .optional()?;
                let Some(latest_ver) = latest else {
                    return Err(CoreError::NotFound(format!("artifact {aid}")));
                };
                let target_ver = req_version.unwrap_or(latest_ver);
                let exists: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM artifact_versions WHERE artifact_id = ?1 AND version = ?2)",
                    params![aid, target_ver],
                    |row| row.get(0),
                )?;
                if !exists {
                    return Err(CoreError::Config(format!(
                        "invalid_version:{aid}:{target_ver}"
                    )));
                }
                conn.execute(
                    "INSERT INTO artifact_inline_comments
                        (comment_id, artifact_id, version, line_start, line_end, section, author, body, resolved, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9)",
                    params![
                        cid_clone,
                        aid,
                        target_ver,
                        line_start,
                        line_end,
                        section_clone,
                        author_clone,
                        body_clone,
                        now_str,
                    ],
                )?;
                Ok(target_ver)
            })
            .await
            .map_err(|err| match err {
                CoreError::Config(ref msg) if msg.starts_with("invalid_version:") => {
                    let ver = req.version.unwrap_or(0);
                    ArtifactError::InvalidVersion {
                        artifact_id: req.artifact_id.clone(),
                        version: ver,
                    }
                }
                other => map_core_not_found(other),
            })?;

        Ok(ArtifactComment {
            comment_id,
            artifact_id: req.artifact_id,
            version: target_version,
            line_start,
            line_end,
            section,
            author,
            body,
            resolved: false,
            created_at: now,
        })
    }

    /// Mark an inline comment as resolved (or reopen it when `resolved == Some(false)`).
    pub async fn resolve_comment(
        &self,
        comment_id: &str,
        resolved: Option<bool>,
    ) -> Result<ArtifactComment, ArtifactError> {
        let flag = resolved.unwrap_or(true);
        let cid = comment_id.to_owned();
        let raw = self
            .store
            .with_connection(move |conn| {
                let updated = conn.execute(
                    "UPDATE artifact_inline_comments SET resolved = ?2 WHERE comment_id = ?1",
                    params![cid, i64::from(flag)],
                )?;
                if updated == 0 {
                    return Err(CoreError::NotFound(format!("comment {cid}")));
                }
                conn.query_row(
                    "SELECT comment_id, artifact_id, version, line_start, line_end, section, author, body, resolved, created_at
                     FROM artifact_inline_comments WHERE comment_id = ?1",
                    params![cid],
                    row_to_comment,
                )
                .map_err(CoreError::from)
            })
            .await
            .map_err(map_core_not_found)?;

        raw_to_comment(raw)
    }

    /// Transition an artifact's lifecycle review status.
    pub async fn set_status(
        &self,
        artifact_id: &str,
        status: ArtifactStatus,
    ) -> Result<ArtifactSummary, ArtifactError> {
        let aid = artifact_id.to_owned();
        let now_str = Utc::now().to_rfc3339();
        let raw = self
            .store
            .with_connection(move |conn| {
                let updated = conn.execute(
                    "UPDATE artifact_items SET status = ?2, updated_at = ?3 WHERE artifact_id = ?1",
                    params![aid, status.as_str(), now_str],
                )?;
                if updated == 0 {
                    return Err(CoreError::NotFound(format!("artifact {aid}")));
                }
                conn.query_row(
                    "SELECT
                        i.artifact_id,
                        i.session_id,
                        i.run_id,
                        i.node_id,
                        i.kind,
                        i.title,
                        i.latest_version,
                        i.status,
                        v.body_hash,
                        (SELECT COUNT(*) FROM artifact_inline_comments c
                         WHERE c.artifact_id = i.artifact_id AND c.resolved = 0) AS unresolved_cnt,
                        i.created_at,
                        i.updated_at
                     FROM artifact_items i
                     JOIN artifact_versions v
                       ON v.artifact_id = i.artifact_id AND v.version = i.latest_version
                     WHERE i.artifact_id = ?1",
                    params![aid],
                    row_to_summary,
                )
                .map_err(CoreError::from)
            })
            .await
            .map_err(map_core_not_found)?;

        raw_to_summary(raw)
    }

    /// Return unresolved inline comments for an artifact (optionally scoped to `version`) so
    /// orchestrator revision passes can feed concrete user feedback directly back into Planner.
    pub async fn unresolved_comments_for_revision(
        &self,
        artifact_id: &str,
        version: Option<u32>,
    ) -> Result<Vec<ArtifactComment>, ArtifactError> {
        let aid = artifact_id.to_owned();
        let rows = self
            .store
            .with_connection(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT comment_id, artifact_id, version, line_start, line_end, section, author, body, resolved, created_at
                     FROM artifact_inline_comments
                     WHERE artifact_id = ?1 AND resolved = 0 AND (?2 IS NULL OR version = ?2)
                     ORDER BY version ASC, created_at ASC",
                )?;
                let list = stmt
                    .query_map(params![aid, version], row_to_comment)?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(list)
            })
            .await?;

        rows.into_iter().map(raw_to_comment).collect()
    }
}

struct RawSummaryRow {
    artifact_id: String,
    session_id: String,
    run_id: Option<String>,
    node_id: Option<String>,
    kind: String,
    title: String,
    latest_version: u32,
    status: String,
    body_hash: String,
    unresolved_comments: i64,
    created_at: String,
    updated_at: String,
}

struct RawCommentRow {
    comment_id: String,
    artifact_id: String,
    version: u32,
    line_start: Option<u32>,
    line_end: Option<u32>,
    section: Option<String>,
    author: String,
    body: String,
    resolved: i64,
    created_at: String,
}

fn row_to_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawSummaryRow> {
    Ok(RawSummaryRow {
        artifact_id: row.get(0)?,
        session_id: row.get(1)?,
        run_id: row.get(2)?,
        node_id: row.get(3)?,
        kind: row.get(4)?,
        title: row.get(5)?,
        latest_version: row.get(6)?,
        status: row.get(7)?,
        body_hash: row.get(8)?,
        unresolved_comments: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn row_to_comment(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawCommentRow> {
    Ok(RawCommentRow {
        comment_id: row.get(0)?,
        artifact_id: row.get(1)?,
        version: row.get(2)?,
        line_start: row.get(3)?,
        line_end: row.get(4)?,
        section: row.get(5)?,
        author: row.get(6)?,
        body: row.get(7)?,
        resolved: row.get(8)?,
        created_at: row.get(9)?,
    })
}

fn raw_to_summary(raw: RawSummaryRow) -> Result<ArtifactSummary, ArtifactError> {
    Ok(ArtifactSummary {
        artifact_id: raw.artifact_id,
        session_id: raw.session_id,
        run_id: raw.run_id,
        node_id: raw.node_id,
        kind: ArtifactKind::parse(&raw.kind)?,
        title: raw.title,
        version: raw.latest_version,
        status: ArtifactStatus::parse(&raw.status)?,
        body_hash: raw.body_hash,
        unresolved_comments: usize::try_from(raw.unresolved_comments.max(0)).unwrap_or(0),
        created_at: parse_ts(&raw.created_at)?,
        updated_at: parse_ts(&raw.updated_at)?,
    })
}

fn raw_to_comment(raw: RawCommentRow) -> Result<ArtifactComment, ArtifactError> {
    Ok(ArtifactComment {
        comment_id: raw.comment_id,
        artifact_id: raw.artifact_id,
        version: raw.version,
        line_start: raw.line_start,
        line_end: raw.line_end,
        section: raw.section,
        author: raw.author,
        body: raw.body,
        resolved: raw.resolved != 0,
        created_at: parse_ts(&raw.created_at)?,
    })
}

fn parse_ts(raw: &str) -> Result<DateTime<Utc>, ArtifactError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|err| ArtifactError::InvalidInput(format!("invalid timestamp '{raw}': {err}")))
}

fn map_core_not_found(err: CoreError) -> ArtifactError {
    match err {
        CoreError::NotFound(msg) => ArtifactError::NotFound(msg),
        other => ArtifactError::Core(other),
    }
}
