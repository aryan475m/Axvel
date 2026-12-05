//! Git status, worktree lifecycle, and working-tree diff helpers for `axvel-daemon`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use axvel_agent::build_hunks;
use axvel_core::AxvelPaths;
use axvel_protocol::methods::{FileDiffDto, GitStatusResult, GitWorktreeDto, SessionDiffResult};
use tokio::process::Command;

use crate::error::DaemonError;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

async fn run_git(cwd: &Path, args: &[&str]) -> Result<std::process::Output, DaemonError> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd.output()
        .await
        .map_err(|e| DaemonError::Git(format!("failed to invoke git: {e}")))
}

async fn run_git_ok(cwd: &Path, args: &[&str]) -> Result<String, DaemonError> {
    let out = run_git(cwd, args).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(DaemonError::Git(if detail.is_empty() {
            format!("git {} failed with {}", args.join(" "), out.status)
        } else {
            detail
        }));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Inspect Git repository state, active branch, dirty counters, and local branches for `workspace`.
pub async fn git_status(workspace: &Path) -> GitStatusResult {
    let Ok(top_raw) = run_git_ok(workspace, &["rev-parse", "--show-toplevel"]).await else {
        return GitStatusResult::default();
    };
    let top_path = PathBuf::from(top_raw.trim());

    let common_dir = run_git_ok(workspace, &["rev-parse", "--git-common-dir"])
        .await
        .ok()
        .map(|s| resolve_rel_path(workspace, s.trim()));
    let git_dir = run_git_ok(workspace, &["rev-parse", "--git-dir"])
        .await
        .ok()
        .map(|s| resolve_rel_path(workspace, s.trim()));

    let is_worktree = match (&common_dir, &git_dir) {
        (Some(common), Some(dir)) => canonical_or_raw(common) != canonical_or_raw(dir),
        _ => false,
    };

    let repo_root = common_dir
        .as_deref()
        .and_then(|d| d.parent().map(Path::to_path_buf))
        .unwrap_or(top_path);

    let porcelain = run_git_ok(workspace, &["status", "--porcelain=v2", "--branch"])
        .await
        .unwrap_or_default();

    let mut branch: Option<String> = None;
    let mut is_detached = false;
    let mut ahead = 0_u32;
    let mut behind = 0_u32;
    let mut staged_count = 0_usize;
    let mut modified_count = 0_usize;
    let mut untracked_count = 0_usize;

    for line in porcelain.lines() {
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            let trimmed = rest.trim();
            if trimmed == "(detached)" {
                is_detached = true;
            } else if !trimmed.is_empty() {
                branch = Some(trimmed.to_owned());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.oid ") {
            if is_detached && branch.is_none() {
                let oid = rest.trim();
                if oid != "(initial)" && oid.len() >= 7 {
                    branch = Some(oid[..7].to_owned());
                }
            }
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            for tok in rest.split_whitespace() {
                if let Some(a) = tok.strip_prefix('+') {
                    ahead = a.parse().unwrap_or(0);
                } else if let Some(b) = tok.strip_prefix('-') {
                    behind = b.parse().unwrap_or(0);
                }
            }
        } else if line.starts_with("? ") {
            untracked_count += 1;
        } else if line.starts_with("1 ") || line.starts_with("2 ") || line.starts_with("u ") {
            let xy = line.split_whitespace().nth(1).unwrap_or("..");
            let bytes = xy.as_bytes();
            if bytes.first().is_some_and(|b| *b != b'.') {
                staged_count += 1;
            }
            if bytes.get(1).is_some_and(|b| *b != b'.') {
                modified_count += 1;
            }
        }
    }

    if branch.is_none()
        && let Ok(head_sym) = run_git_ok(workspace, &["rev-parse", "--abbrev-ref", "HEAD"]).await
    {
        let t = head_sym.trim();
        if t == "HEAD" {
            is_detached = true;
            if let Ok(short) = run_git_ok(workspace, &["rev-parse", "--short", "HEAD"]).await {
                branch = Some(short.trim().to_owned());
            }
        } else if !t.is_empty() {
            branch = Some(t.to_owned());
        }
    }

    let branches_raw = run_git_ok(
        workspace,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )
    .await
    .unwrap_or_default();
    let branches: Vec<String> = branches_raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();

    let dirty = staged_count > 0 || modified_count > 0 || untracked_count > 0;

    GitStatusResult {
        is_repo: true,
        repo_root: Some(repo_root),
        branch,
        is_detached,
        is_worktree,
        dirty,
        staged_count,
        modified_count,
        untracked_count,
        ahead,
        behind,
        branches,
    }
}

/// List all worktrees attached to the repository containing `workspace`.
pub async fn git_worktree_list(workspace: &Path) -> Result<Vec<GitWorktreeDto>, DaemonError> {
    let raw = run_git_ok(workspace, &["worktree", "list", "--porcelain"]).await?;
    let mut out = Vec::new();

    let mut cur_path: Option<PathBuf> = None;
    let mut cur_head: Option<String> = None;
    let mut cur_branch: Option<String> = None;
    let mut cur_bare = false;
    let mut cur_prunable = false;

    let flush = |out: &mut Vec<GitWorktreeDto>,
                 path: &mut Option<PathBuf>,
                 head: &mut Option<String>,
                 branch: &mut Option<String>,
                 bare: &mut bool,
                 prunable: &mut bool| {
        if let Some(p) = path.take() {
            let is_main = out.is_empty();
            out.push(GitWorktreeDto {
                path: p,
                head: head.take(),
                branch: branch.take(),
                is_main,
                is_bare: *bare,
                prunable: *prunable,
            });
            *bare = false;
            *prunable = false;
        }
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(
                &mut out,
                &mut cur_path,
                &mut cur_head,
                &mut cur_branch,
                &mut cur_bare,
                &mut cur_prunable,
            );
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("worktree ") {
            flush(
                &mut out,
                &mut cur_path,
                &mut cur_head,
                &mut cur_branch,
                &mut cur_bare,
                &mut cur_prunable,
            );
            cur_path = Some(PathBuf::from(rest.trim()));
        } else if let Some(rest) = trimmed.strip_prefix("HEAD ") {
            cur_head = Some(rest.trim().to_owned());
        } else if let Some(rest) = trimmed.strip_prefix("branch ") {
            let b = rest
                .trim()
                .strip_prefix("refs/heads/")
                .unwrap_or(rest.trim())
                .to_owned();
            cur_branch = Some(b);
        } else if trimmed == "bare" {
            cur_bare = true;
        } else if trimmed == "prunable" || trimmed.starts_with("prunable ") {
            cur_prunable = true;
        }
    }
    flush(
        &mut out,
        &mut cur_path,
        &mut cur_head,
        &mut cur_branch,
        &mut cur_bare,
        &mut cur_prunable,
    );

    Ok(out)
}

/// Create a new Git worktree under `~/.axvel/worktrees/<ws-hash>/<branch-slug>`.
/// If `branch` already exists locally, attaches a worktree to it; otherwise creates a new branch.
pub async fn git_worktree_create(
    paths: &AxvelPaths,
    workspace: &Path,
    branch: &str,
    base_ref: Option<&str>,
) -> Result<GitWorktreeDto, DaemonError> {
    let branch_clean = branch.trim();
    if branch_clean.is_empty()
        || branch_clean.contains("..")
        || branch_clean.starts_with('-')
        || branch_clean.contains(' ')
    {
        return Err(DaemonError::Git(format!(
            "invalid worktree branch name '{branch_clean}'"
        )));
    }

    let status = git_status(workspace).await;
    if !status.is_repo {
        return Err(DaemonError::Git(format!(
            "'{}' is not inside a Git repository",
            workspace.display()
        )));
    }
    let repo_root = status.repo_root.unwrap_or_else(|| workspace.to_path_buf());
    let ws_hash = blake3::hash(repo_root.to_string_lossy().as_bytes())
        .to_hex()
        .to_string();
    let short_hash = &ws_hash[..12];
    let slug: String = branch_clean
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let wt_dir = paths.worktrees_dir().join(short_hash).join(&slug);
    if let Some(parent) = wt_dir.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let branch_exists = status.branches.iter().any(|b| b == branch_clean);
    let wt_str = wt_dir.to_string_lossy().into_owned();
    if branch_exists {
        run_git_ok(&repo_root, &["worktree", "add", &wt_str, branch_clean]).await?;
    } else if let Some(base) = base_ref.map(str::trim).filter(|s| !s.is_empty()) {
        run_git_ok(
            &repo_root,
            &["worktree", "add", "-b", branch_clean, &wt_str, base],
        )
        .await?;
    } else {
        run_git_ok(
            &repo_root,
            &["worktree", "add", "-b", branch_clean, &wt_str],
        )
        .await?;
    }

    let list = git_worktree_list(&repo_root).await?;
    let target_canon = canonical_or_raw(&wt_dir);
    list.into_iter()
        .find(|w| canonical_or_raw(&w.path) == target_canon)
        .ok_or_else(|| DaemonError::Git("created worktree not found in git worktree list".into()))
}

/// Remove a linked Git worktree and prune stale worktree administrative files.
pub async fn git_worktree_remove(
    workspace: &Path,
    worktree_path: &Path,
    force: bool,
) -> Result<(), DaemonError> {
    let wt_str = worktree_path.to_string_lossy().into_owned();
    if force {
        run_git_ok(workspace, &["worktree", "remove", "--force", &wt_str]).await?;
    } else {
        run_git_ok(workspace, &["worktree", "remove", &wt_str]).await?;
    }
    let _ = run_git_ok(workspace, &["worktree", "prune"]).await;
    Ok(())
}

/// Compute unified diffs of the current Git working tree relative to `HEAD` (used as fallback when
/// a session has no checkpoint snapshots yet).
pub async fn git_working_tree_diff(workspace: &Path) -> Result<SessionDiffResult, DaemonError> {
    let status = git_status(workspace).await;
    if !status.is_repo || !status.dirty {
        return Ok(SessionDiffResult::default());
    }

    let raw = run_git_ok(workspace, &["status", "--porcelain"]).await?;
    let mut paths = BTreeSet::new();
    for line in raw.lines() {
        if line.len() < 4 {
            continue;
        }
        let path_part = line[3..].trim();
        let target = path_part
            .split(" -> ")
            .last()
            .unwrap_or(path_part)
            .trim_matches('"');
        if !target.is_empty() {
            paths.insert(target.to_owned());
        }
    }

    let mut files = Vec::new();
    let mut total_added = 0_usize;
    let mut total_removed = 0_usize;

    for rel in paths.into_iter().take(64) {
        let head_spec = format!("HEAD:{rel}");
        let old_out = run_git(workspace, &["show", &head_spec]).await.ok();
        let old_text = old_out
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());

        let disk_path = workspace.join(&rel);
        let new_text = if disk_path.is_file() {
            tokio::fs::read(&disk_path)
                .await
                .ok()
                .filter(|b| !b[..b.len().min(4096)].contains(&0))
                .map(|b| String::from_utf8_lossy(&b).into_owned())
        } else {
            None
        };

        let (old_s, new_s, status_label) = match (old_text, new_text) {
            (None, Some(n)) => (String::new(), n, "added"),
            (Some(o), None) => (o, String::new(), "deleted"),
            (Some(o), Some(n)) => (o, n, "modified"),
            (None, None) => continue,
        };

        let (hunks, added, removed) = build_hunks(&old_s, &new_s);
        if added == 0 && removed == 0 {
            continue;
        }
        total_added += added;
        total_removed += removed;
        files.push(FileDiffDto {
            path: rel,
            status: status_label.to_owned(),
            added,
            removed,
            hunks,
        });
    }

    Ok(SessionDiffResult {
        files,
        total_added,
        total_removed,
    })
}

fn resolve_rel_path(base: &Path, raw: &str) -> PathBuf {
    let p = PathBuf::from(raw);
    if p.is_absolute() { p } else { base.join(p) }
}

fn canonical_or_raw(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}
