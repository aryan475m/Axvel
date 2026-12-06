//! Domain types and protocol conversions for versioned artifacts and inline review comments.

use axvel_protocol::orchestrator::{
    ArtifactCommentDto, ArtifactDocumentDto, ArtifactKindDto, ArtifactStatusDto,
    ArtifactSummaryDto, ArtifactVersionDto,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::ArtifactError;

/// Category of a versioned artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    /// Structured execution plan.
    Plan,
    /// Summary of code diffs.
    DiffSummary,
    /// Automated code and diagnostics review report.
    ReviewReport,
    /// Post-execution walkthrough.
    Walkthrough,
    /// Specification document.
    Spec,
}

impl ArtifactKind {
    /// Canonical lowercase snake_case string persisted in SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::DiffSummary => "diff_summary",
            Self::ReviewReport => "review_report",
            Self::Walkthrough => "walkthrough",
            Self::Spec => "spec",
        }
    }

    /// Parse from SQLite text representation.
    pub fn parse(raw: &str) -> Result<Self, ArtifactError> {
        match raw.trim() {
            "plan" => Ok(Self::Plan),
            "diff_summary" => Ok(Self::DiffSummary),
            "review_report" => Ok(Self::ReviewReport),
            "walkthrough" => Ok(Self::Walkthrough),
            "spec" => Ok(Self::Spec),
            other => Err(ArtifactError::InvalidInput(format!(
                "unknown artifact kind '{other}'"
            ))),
        }
    }
}

impl From<ArtifactKindDto> for ArtifactKind {
    fn from(value: ArtifactKindDto) -> Self {
        match value {
            ArtifactKindDto::Plan => Self::Plan,
            ArtifactKindDto::DiffSummary => Self::DiffSummary,
            ArtifactKindDto::ReviewReport => Self::ReviewReport,
            ArtifactKindDto::Walkthrough => Self::Walkthrough,
            ArtifactKindDto::Spec => Self::Spec,
        }
    }
}

impl From<ArtifactKind> for ArtifactKindDto {
    fn from(value: ArtifactKind) -> Self {
        match value {
            ArtifactKind::Plan => Self::Plan,
            ArtifactKind::DiffSummary => Self::DiffSummary,
            ArtifactKind::ReviewReport => Self::ReviewReport,
            ArtifactKind::Walkthrough => Self::Walkthrough,
            ArtifactKind::Spec => Self::Spec,
        }
    }
}

/// Review lifecycle state of an artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactStatus {
    /// Work-in-progress draft.
    Draft,
    /// Waiting for user or reviewer review.
    PendingReview,
    /// Explicitly approved.
    Approved,
    /// Reviewer/user requested revisions.
    ChangesRequested,
}

impl ArtifactStatus {
    /// Canonical lowercase snake_case string persisted in SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::PendingReview => "pending_review",
            Self::Approved => "approved",
            Self::ChangesRequested => "changes_requested",
        }
    }

    /// Parse from SQLite text representation.
    pub fn parse(raw: &str) -> Result<Self, ArtifactError> {
        match raw.trim() {
            "draft" => Ok(Self::Draft),
            "pending_review" => Ok(Self::PendingReview),
            "approved" => Ok(Self::Approved),
            "changes_requested" => Ok(Self::ChangesRequested),
            other => Err(ArtifactError::InvalidInput(format!(
                "unknown artifact status '{other}'"
            ))),
        }
    }
}

impl From<ArtifactStatusDto> for ArtifactStatus {
    fn from(value: ArtifactStatusDto) -> Self {
        match value {
            ArtifactStatusDto::Draft => Self::Draft,
            ArtifactStatusDto::PendingReview => Self::PendingReview,
            ArtifactStatusDto::Approved => Self::Approved,
            ArtifactStatusDto::ChangesRequested => Self::ChangesRequested,
        }
    }
}

impl From<ArtifactStatus> for ArtifactStatusDto {
    fn from(value: ArtifactStatus) -> Self {
        match value {
            ArtifactStatus::Draft => Self::Draft,
            ArtifactStatus::PendingReview => Self::PendingReview,
            ArtifactStatus::Approved => Self::Approved,
            ArtifactStatus::ChangesRequested => Self::ChangesRequested,
        }
    }
}

/// Metadata for a single immutable artifact version (`v1`, `v2`, ...).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactVersion {
    /// 1-based version number.
    pub version: u32,
    /// BLAKE3 digest of this version's content.
    pub body_hash: String,
    /// Content size in bytes.
    pub bytes: u64,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

impl From<ArtifactVersion> for ArtifactVersionDto {
    fn from(v: ArtifactVersion) -> Self {
        Self {
            version: v.version,
            body_hash: v.body_hash,
            bytes: v.bytes,
            created_at: v.created_at,
        }
    }
}

/// Anchored inline review comment on an artifact version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactComment {
    /// Unique comment identifier (`cmt_<ULID>`).
    pub comment_id: String,
    /// Owning artifact identifier.
    pub artifact_id: String,
    /// Version this comment targets.
    pub version: u32,
    /// Optional 1-based start line.
    pub line_start: Option<u32>,
    /// Optional 1-based end line.
    pub line_end: Option<u32>,
    /// Optional Markdown section/heading anchor.
    pub section: Option<String>,
    /// Comment author (`"user"`, `"reviewer"`, etc.).
    pub author: String,
    /// Comment markdown/text body.
    pub body: String,
    /// Whether the comment is resolved.
    pub resolved: bool,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

impl From<ArtifactComment> for ArtifactCommentDto {
    fn from(c: ArtifactComment) -> Self {
        Self {
            comment_id: c.comment_id,
            artifact_id: c.artifact_id,
            version: c.version,
            line_start: c.line_start,
            line_end: c.line_end,
            section: c.section,
            author: c.author,
            body: c.body,
            resolved: c.resolved,
            created_at: c.created_at,
        }
    }
}

/// Summary view of an artifact (latest version metadata + unresolved comment count).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactSummary {
    /// Artifact identifier (`art_<ULID>`).
    pub artifact_id: String,
    /// Owning session identifier.
    pub session_id: String,
    /// Optional owning orchestration run identifier.
    pub run_id: Option<String>,
    /// Optional owning task node identifier.
    pub node_id: Option<String>,
    /// Artifact category.
    pub kind: ArtifactKind,
    /// Title.
    pub title: String,
    /// Latest 1-based version number.
    pub version: u32,
    /// Current lifecycle status.
    pub status: ArtifactStatus,
    /// BLAKE3 digest of latest version.
    pub body_hash: String,
    /// Unresolved comment count across the artifact.
    pub unresolved_comments: usize,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

impl From<ArtifactSummary> for ArtifactSummaryDto {
    fn from(s: ArtifactSummary) -> Self {
        Self {
            artifact_id: s.artifact_id,
            session_id: s.session_id,
            run_id: s.run_id,
            node_id: s.node_id,
            kind: s.kind.into(),
            title: s.title,
            version: s.version,
            status: s.status.into(),
            body_hash: s.body_hash,
            unresolved_comments: s.unresolved_comments,
            created_at: s.created_at,
            updated_at: s.updated_at,
        }
    }
}

/// Full artifact document with resolved content, version lineage, and inline comments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDocument {
    /// Artifact identifier (`art_<ULID>`).
    pub artifact_id: String,
    /// Owning session identifier.
    pub session_id: String,
    /// Optional owning orchestration run identifier.
    pub run_id: Option<String>,
    /// Optional owning task node identifier.
    pub node_id: Option<String>,
    /// Artifact category.
    pub kind: ArtifactKind,
    /// Title.
    pub title: String,
    /// Returned 1-based version number.
    pub version: u32,
    /// Latest 1-based version number.
    pub latest_version: u32,
    /// Current lifecycle status.
    pub status: ArtifactStatus,
    /// BLAKE3 digest of the returned version's content.
    pub body_hash: String,
    /// UTF-8 content body of the returned version.
    pub content: String,
    /// All immutable versions ordered ascending.
    pub versions: Vec<ArtifactVersion>,
    /// Inline comments anchored to `version`.
    pub comments: Vec<ArtifactComment>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

impl From<ArtifactDocument> for ArtifactDocumentDto {
    fn from(d: ArtifactDocument) -> Self {
        Self {
            artifact_id: d.artifact_id,
            session_id: d.session_id,
            run_id: d.run_id,
            node_id: d.node_id,
            kind: d.kind.into(),
            title: d.title,
            version: d.version,
            latest_version: d.latest_version,
            status: d.status.into(),
            body_hash: d.body_hash,
            content: d.content,
            versions: d.versions.into_iter().map(Into::into).collect(),
            comments: d.comments.into_iter().map(Into::into).collect(),
            created_at: d.created_at,
            updated_at: d.updated_at,
        }
    }
}

/// Parameters for creating a new versioned artifact (`v1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateArtifactRequest {
    /// Owning session identifier.
    pub session_id: String,
    /// Optional owning orchestration run identifier.
    pub run_id: Option<String>,
    /// Optional owning task node identifier.
    pub node_id: Option<String>,
    /// Artifact category.
    pub kind: ArtifactKind,
    /// Artifact title.
    pub title: String,
    /// Initial UTF-8 content for `v1`.
    pub content: String,
    /// Initial review status.
    pub status: ArtifactStatus,
}

/// Parameters for attaching an inline review comment to an artifact version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddCommentRequest {
    /// Target artifact identifier.
    pub artifact_id: String,
    /// Optional target version (defaults to latest version).
    pub version: Option<u32>,
    /// Optional 1-based start line.
    pub line_start: Option<u32>,
    /// Optional 1-based end line.
    pub line_end: Option<u32>,
    /// Optional Markdown heading or section name.
    pub section: Option<String>,
    /// Comment author label.
    pub author: String,
    /// Comment body text.
    pub body: String,
}
