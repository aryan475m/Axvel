//! Workspace file snapshot capture, checkpoint restore, and unified diff generation
//! backed by `axvel_core::BlobStore`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use axvel_core::BlobStore;
use axvel_protocol::methods::{DiffHunkDto, DiffLineDto, FileDiffDto, SessionDiffResult};
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use similar::TextDiff;

use crate::error::AgentError;

const SNAPSHOT_PREFIX: &str = "snap:";
const MAX_TRACKED_FILE_BYTES: u64 = 1_048_576; // 1 MiB per text snapshot file
const MAX_TRACKED_FILES: usize = 2_500;

/// Serialized workspace file tree manifest stored in `BlobStore`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSnapshotManifest {
    /// Workspace-relative normalized path (`/` separators) -> BLAKE3 blob hash.
    pub files: BTreeMap<String, String>,
}

/// Capture a content-addressed snapshot of trackable text files under `workspace_root`.
/// Returns an identifier of the form `"snap:<manifest_blob_hash>"`.
pub fn capture_workspace_snapshot(
    workspace_root: &Path,
    blobs: &BlobStore,
) -> Result<String, AgentError> {
    let manifest = scan_workspace_manifest(workspace_root, blobs, true)?;
    let bytes = serde_json::to_vec(&manifest)?;
    let entry = blobs.put_bytes(&bytes, "application/json")?;
    Ok(format!("{SNAPSHOT_PREFIX}{}", entry.hash))
}

/// Restore `workspace_root` to the exact tracked file state recorded in `snap_id`.
/// Returns the number of files restored or removed.
pub fn restore_workspace_snapshot(
    workspace_root: &Path,
    blobs: &BlobStore,
    snap_id: &str,
) -> Result<usize, AgentError> {
    let target = load_manifest(blobs, snap_id)?;
    let current = scan_workspace_manifest(workspace_root, blobs, false)?;
    let mut changed = 0_usize;

    // Remove files that were created after the target snapshot.
    for rel in current.files.keys() {
        if !target.files.contains_key(rel) {
            let abs = safe_join_relative(workspace_root, rel)?;
            if abs.is_file() {
                fs::remove_file(&abs)?;
                changed += 1;
            }
        }
    }

    // Restore files whose contents differ or that were deleted.
    for (rel, target_hash) in &target.files {
        if current.files.get(rel) == Some(target_hash) {
            continue;
        }
        let abs = safe_join_relative(workspace_root, rel)?;
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent)?;
        }
        let content = blobs.get_bytes(target_hash)?;
        fs::write(&abs, &content)?;
        changed += 1;
    }

    Ok(changed)
}

/// Compute structured unified diffs between `base_snap_id` and either `target_snap_id`
/// or the live workspace on disk.
pub fn diff_workspace_against_snapshot(
    workspace_root: &Path,
    blobs: &BlobStore,
    base_snap_id: &str,
    target_snap_id: Option<&str>,
) -> Result<SessionDiffResult, AgentError> {
    let base = load_manifest(blobs, base_snap_id)?;
    let target = match target_snap_id {
        Some(id) => load_manifest(blobs, id)?,
        None => scan_workspace_manifest(workspace_root, blobs, true)?,
    };

    let mut all_paths: BTreeSet<String> = BTreeSet::new();
    all_paths.extend(base.files.keys().cloned());
    all_paths.extend(target.files.keys().cloned());

    let mut files = Vec::new();
    let mut total_added = 0_usize;
    let mut total_removed = 0_usize;

    for rel in all_paths {
        let old_hash = base.files.get(&rel);
        let new_hash = target.files.get(&rel);
        if old_hash == new_hash {
            continue;
        }

        let old_bytes = match old_hash {
            Some(h) => blobs.get_bytes(h).unwrap_or_default(),
            None => Vec::new(),
        };
        let new_bytes = match new_hash {
            Some(h) => blobs.get_bytes(h).unwrap_or_default(),
            None => Vec::new(),
        };

        let old_text = String::from_utf8_lossy(&old_bytes);
        let new_text = String::from_utf8_lossy(&new_bytes);
        let status = match (old_hash, new_hash) {
            (None, Some(_)) => "added",
            (Some(_), None) => "deleted",
            _ => "modified",
        };

        let (hunks, added, removed) = build_hunks(&old_text, &new_text);
        if added == 0 && removed == 0 {
            continue;
        }
        total_added += added;
        total_removed += removed;
        let git_status = match status {
            "added" => "A",
            "deleted" => "D",
            _ => "M",
        };
        files.push(FileDiffDto {
            path: rel,
            status: status.to_owned(),
            added,
            removed,
            hunks,
            staged: false,
            unstaged: true,
            git_status: Some(git_status.to_owned()),
        });
    }

    Ok(SessionDiffResult {
        files,
        total_added,
        total_removed,
    })
}

/// Build structured unified hunks from two UTF-8 file contents using `similar`.
#[must_use]
pub fn build_hunks(old_text: &str, new_text: &str) -> (Vec<DiffHunkDto>, usize, usize) {
    let diff = TextDiff::from_lines(old_text, new_text);
    let mut hunks = Vec::new();
    let mut total_added = 0_usize;
    let mut total_removed = 0_usize;

    for group in diff.grouped_ops(3) {
        let Some(first) = group.first() else {
            continue;
        };
        let Some(last) = group.last() else {
            continue;
        };

        let old_start = first.old_range().start + 1;
        let old_lines = last.old_range().end.saturating_sub(first.old_range().start);
        let new_start = first.new_range().start + 1;
        let new_lines = last.new_range().end.saturating_sub(first.new_range().start);
        let header = format!("@@ -{old_start},{old_lines} +{new_start},{new_lines} @@");

        let mut lines = Vec::new();
        for op in group {
            for change in diff.iter_changes(&op) {
                let text = change
                    .value()
                    .trim_end_matches('\n')
                    .trim_end_matches('\r')
                    .to_owned();
                let (kind, old_line, new_line) = match change.tag() {
                    similar::ChangeTag::Equal => (
                        "context",
                        change.old_index().map(|i| i + 1),
                        change.new_index().map(|i| i + 1),
                    ),
                    similar::ChangeTag::Delete => {
                        total_removed += 1;
                        ("del", change.old_index().map(|i| i + 1), None)
                    }
                    similar::ChangeTag::Insert => {
                        total_added += 1;
                        ("add", None, change.new_index().map(|i| i + 1))
                    }
                };
                lines.push(DiffLineDto {
                    kind: kind.to_owned(),
                    old_line,
                    new_line,
                    text,
                });
            }
        }

        hunks.push(DiffHunkDto {
            header,
            old_start,
            old_lines,
            new_start,
            new_lines,
            lines,
        });
    }

    (hunks, total_added, total_removed)
}

fn load_manifest(
    blobs: &BlobStore,
    snap_id: &str,
) -> Result<WorkspaceSnapshotManifest, AgentError> {
    let hash = snap_id
        .strip_prefix(SNAPSHOT_PREFIX)
        .ok_or_else(|| AgentError::Context(format!("invalid snapshot id '{snap_id}'")))?;
    let raw = blobs.get_bytes(hash)?;
    serde_json::from_slice(&raw)
        .map_err(|err| AgentError::Context(format!("corrupt snapshot '{snap_id}': {err}")))
}

fn scan_workspace_manifest(
    workspace_root: &Path,
    blobs: &BlobStore,
    persist_blobs: bool,
) -> Result<WorkspaceSnapshotManifest, AgentError> {
    let mut files = BTreeMap::new();
    let mut builder = WalkBuilder::new(workspace_root);
    builder
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            !matches!(
                name.as_ref(),
                ".git" | ".axvel" | "target" | "node_modules" | ".svelte-kit" | "dist"
            )
        });

    for entry in builder.build().flatten() {
        if files.len() >= MAX_TRACKED_FILES {
            break;
        }
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() > MAX_TRACKED_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        if is_probably_binary(&bytes) {
            continue;
        }
        let Ok(rel) = path.strip_prefix(workspace_root) else {
            continue;
        };
        let norm = normalize_rel(rel);
        if norm.is_empty() {
            continue;
        }
        let hash = if persist_blobs {
            blobs.put_bytes(&bytes, "text/plain")?.hash
        } else {
            blake3::hash(&bytes).to_hex().to_string()
        };
        files.insert(norm, hash);
    }

    Ok(WorkspaceSnapshotManifest { files })
}

fn is_probably_binary(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(4096)];
    sample.contains(&0)
}

fn normalize_rel(rel: &Path) -> String {
    rel.to_string_lossy().replace('\\', "/")
}

fn safe_join_relative(root: &Path, rel: &str) -> Result<PathBuf, AgentError> {
    let rel_path = Path::new(rel);
    let mut out = root.to_path_buf();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(seg) => out.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AgentError::PolicyDenied(format!(
                    "unsafe snapshot path '{rel}'"
                )));
            }
        }
    }
    Ok(out)
}
