//! Git status, worktree lifecycle, and working-tree diff helpers for `axvel-daemon`.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

use axvel_agent::build_hunks;
use axvel_core::{AxvelPaths, normalize_workspace_path};
use axvel_protocol::methods::{
    FileDiffDto, GitStatusResult, GitWorktreeDto, SessionDiffResult, WorktreeItemDto,
};
use tokio::process::Command;
use tracing::warn;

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

/// Validate a Git branch name for worktree creation and reject unsafe characters or traversal.
pub fn validate_branch_name(raw: &str) -> Result<String, DaemonError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.starts_with('.')
        || trimmed.ends_with('.')
        || trimmed.ends_with(".lock")
        || trimmed.contains("..")
        || trimmed.contains("//")
        || trimmed.contains("@{")
        || trimmed.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
        })
    {
        return Err(DaemonError::Git(format!(
            "invalid worktree branch name '{trimmed}'"
        )));
    }
    Ok(trimmed.to_owned())
}

/// Validate an optional base ref/commit for `git worktree add`.
pub fn validate_base_ref(raw: &str) -> Result<String, DaemonError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.contains("..")
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(DaemonError::Git(format!(
            "invalid worktree base ref '{trimmed}'"
        )));
    }
    Ok(trimmed.to_owned())
}

/// Compute a safe managed worktree directory path under `<repo-parent>/.axvel-worktrees/<repo-name>/<branch-slug>`.
pub fn managed_worktree_dir(
    paths: &AxvelPaths,
    repo_root: &Path,
    branch_clean: &str,
) -> Result<PathBuf, DaemonError> {
    let norm_root = normalize_workspace_path(repo_root);
    let repo_name = norm_root
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| {
            s.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                        c
                    } else {
                        '-'
                    }
                })
                .collect::<String>()
        })
        .filter(|s| !s.is_empty() && s != "." && s != "..")
        .unwrap_or_else(|| "repo".to_owned());

    let slug: String = branch_clean
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_owned();

    if slug.is_empty() || slug == "." || slug == ".." {
        return Err(DaemonError::Git(format!(
            "invalid worktree branch slug for '{branch_clean}'"
        )));
    }

    let repo_worktrees_base = match norm_root.parent() {
        Some(parent) => parent.join(".axvel-worktrees").join(&repo_name),
        None => paths.worktrees_dir().join(&repo_name),
    };
    let wt_dir = repo_worktrees_base.join(&slug);
    if wt_dir.parent() != Some(repo_worktrees_base.as_path()) {
        return Err(DaemonError::Git(format!(
            "worktree path traversal rejected for '{branch_clean}'"
        )));
    }
    Ok(wt_dir)
}

/// List enriched worktrees (`WorktreeItemDto`) with active & dirty state, returning `is_git_repo: false`
/// with an empty vector for non-Git directories.
pub async fn git_worktree_list_enriched(
    workspace: &Path,
    active_workspace: Option<&Path>,
) -> Result<(bool, Option<PathBuf>, Vec<WorktreeItemDto>), DaemonError> {
    let status = git_status(workspace).await;
    if !status.is_repo {
        return Ok((false, None, Vec::new()));
    }
    let repo_root = status
        .repo_root
        .as_deref()
        .map(normalize_workspace_path)
        .unwrap_or_else(|| normalize_workspace_path(workspace));
    let raw_list = git_worktree_list(&repo_root).await?;

    let mut items = Vec::with_capacity(raw_list.len());
    for wt in raw_list {
        let norm_wt = normalize_workspace_path(&wt.path);
        let is_active = active_workspace.is_some_and(|act| paths_match(&norm_wt, act));
        let head_short = wt
            .head
            .as_deref()
            .map(|h| h.chars().take(7).collect::<String>())
            .filter(|s| !s.is_empty());

        let (dirty, dirty_count) = if !wt.is_bare && !wt.prunable && norm_wt.is_dir() {
            let wt_status = git_status(&norm_wt).await;
            let count =
                wt_status.staged_count + wt_status.modified_count + wt_status.untracked_count;
            (wt_status.dirty, count)
        } else {
            (false, 0)
        };

        items.push(WorktreeItemDto {
            path: norm_wt,
            branch: wt.branch,
            head_short,
            is_main: wt.is_main,
            is_active,
            dirty,
            dirty_count,
            prunable: wt.prunable,
        });
    }

    Ok((true, Some(repo_root), items))
}

/// Create a new Git worktree under `<repo-parent>/.axvel-worktrees/<repo-name>/<branch-slug>`,
/// returning the created [`GitWorktreeDto`] and the canonical main repository root.
pub async fn git_worktree_create_managed(
    paths: &AxvelPaths,
    workspace: &Path,
    branch: &str,
    base_ref: Option<&str>,
) -> Result<(GitWorktreeDto, PathBuf), DaemonError> {
    let branch_clean = validate_branch_name(branch)?;
    let validated_base = match base_ref.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(validate_base_ref(raw)?),
        None => None,
    };

    let status = git_status(workspace).await;
    if !status.is_repo {
        return Err(DaemonError::Git(format!(
            "'{}' is not inside a Git repository",
            workspace.display()
        )));
    }
    let repo_root = status
        .repo_root
        .as_deref()
        .map(normalize_workspace_path)
        .unwrap_or_else(|| normalize_workspace_path(workspace));
    let wt_dir = managed_worktree_dir(paths, &repo_root, &branch_clean)?;
    if let Some(parent) = wt_dir.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let branch_exists = status.branches.iter().any(|b| b == &branch_clean);
    let wt_str = wt_dir.to_string_lossy().into_owned();
    if branch_exists {
        run_git_ok(&repo_root, &["worktree", "add", &wt_str, &branch_clean]).await?;
    } else if let Some(ref base) = validated_base {
        run_git_ok(
            &repo_root,
            &["worktree", "add", "-b", &branch_clean, &wt_str, base],
        )
        .await?;
    } else {
        run_git_ok(
            &repo_root,
            &["worktree", "add", "-b", &branch_clean, &wt_str],
        )
        .await?;
    }

    let list = git_worktree_list(&repo_root).await?;
    let target_canon = normalize_workspace_path(&wt_dir);
    let mut created = list
        .into_iter()
        .find(|w| paths_match(&w.path, &target_canon))
        .ok_or_else(|| {
            DaemonError::Git("created worktree not found in git worktree list".into())
        })?;
    created.path = normalize_workspace_path(&created.path);
    Ok((created, repo_root))
}

/// Create a new Git worktree under `<repo-parent>/.axvel-worktrees/<repo-name>/<branch-slug>`.
/// If `branch` already exists locally, attaches a worktree to it; otherwise creates a new branch.
pub async fn git_worktree_create(
    paths: &AxvelPaths,
    workspace: &Path,
    branch: &str,
    base_ref: Option<&str>,
) -> Result<GitWorktreeDto, DaemonError> {
    let (created, _) = git_worktree_create_managed(paths, workspace, branch, base_ref).await?;
    Ok(created)
}

/// Remove a linked Git worktree, prune administrative files, and optionally delete its scratch branch.
pub async fn git_worktree_remove(
    workspace: &Path,
    worktree_path: &Path,
    force: bool,
    delete_branch: bool,
) -> Result<(), DaemonError> {
    let status = git_status(workspace).await;
    if !status.is_repo {
        return Err(DaemonError::Git(format!(
            "'{}' is not inside a Git repository",
            workspace.display()
        )));
    }
    let repo_root = status
        .repo_root
        .as_deref()
        .map(normalize_workspace_path)
        .unwrap_or_else(|| normalize_workspace_path(workspace));

    let worktrees = git_worktree_list(&repo_root).await.unwrap_or_default();
    if worktrees
        .iter()
        .any(|w| w.is_main && paths_match(&w.path, worktree_path))
    {
        return Err(DaemonError::Git(
            "cannot remove the main repository worktree".into(),
        ));
    }

    let main_branch = worktrees
        .iter()
        .find(|w| w.is_main)
        .and_then(|w| w.branch.clone());
    let target_branch = worktrees
        .iter()
        .find(|w| !w.is_main && paths_match(&w.path, worktree_path))
        .and_then(|w| w.branch.clone());

    let wt_str = normalize_workspace_path(worktree_path)
        .to_string_lossy()
        .into_owned();
    if force {
        run_git_ok(&repo_root, &["worktree", "remove", "--force", &wt_str]).await?;
    } else {
        run_git_ok(&repo_root, &["worktree", "remove", &wt_str]).await?;
    }
    let _ = run_git_ok(&repo_root, &["worktree", "prune"]).await;

    if delete_branch
        && let Some(branch) = target_branch
        && !is_protected_branch(&branch, main_branch.as_deref())
        && let Err(err) = run_git_ok(&repo_root, &["branch", "-D", &branch]).await
    {
        warn!(
            branch = %branch,
            worktree = %worktree_path.display(),
            error = %err,
            "removed worktree but failed to delete scratch branch"
        );
    }

    Ok(())
}

fn paths_match(a: &Path, b: &Path) -> bool {
    normalize_path_cmp(&canonical_or_raw(a)) == normalize_path_cmp(&canonical_or_raw(b))
}

fn normalize_path_cmp(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let trimmed = raw.trim_end_matches('/');
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

fn is_protected_branch(branch: &str, main_branch: Option<&str>) -> bool {
    let trimmed = branch.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return true;
    }
    if matches!(trimmed, "main" | "master" | "HEAD") {
        return true;
    }
    main_branch.is_some_and(|m| m.trim() == trimmed)
}

#[derive(Debug, Clone, Copy)]
struct PorcelainFlags {
    staged: bool,
    unstaged: bool,
    badge: &'static str,
}

fn validate_git_rel_path(raw: &str) -> Result<String, DaemonError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return Err(DaemonError::Git(format!("invalid repository path '{raw}'")));
    }
    let normalized = trimmed.replace('\\', "/");
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(DaemonError::Git(format!(
                    "path traversal or absolute path rejected: '{raw}'"
                )));
            }
        }
    }
    Ok(normalized)
}

async fn has_git_head(workspace: &Path) -> bool {
    run_git(workspace, &["rev-parse", "--verify", "HEAD"])
        .await
        .is_ok_and(|o| o.status.success())
}

fn unquote_git_path(raw: &str) -> String {
    let target = raw.split(" -> ").last().unwrap_or(raw).trim();
    target.trim_matches('"').replace('\\', "/")
}

fn classify_porcelain_xy(x: char, y: char) -> PorcelainFlags {
    if x == '?' && y == '?' {
        return PorcelainFlags {
            staged: false,
            unstaged: true,
            badge: "?",
        };
    }
    let staged = x != ' ' && x != '?';
    let unstaged = y != ' ';
    let badge = if x == 'R' || y == 'R' {
        "R"
    } else if x == 'A' || y == 'A' {
        "A"
    } else if x == 'D' || y == 'D' {
        "D"
    } else {
        "M"
    };
    PorcelainFlags {
        staged,
        unstaged,
        badge,
    }
}

/// Compute unified diffs of the current Git working tree relative to `HEAD` (with per-file
/// staged/unstaged flags and status badges).
pub async fn git_working_tree_diff(workspace: &Path) -> Result<SessionDiffResult, DaemonError> {
    let status = git_status(workspace).await;
    if !status.is_repo || !status.dirty {
        return Ok(SessionDiffResult::default());
    }

    let raw = run_git_ok(workspace, &["status", "--porcelain=v1", "-uall"]).await?;
    let mut entries: BTreeMap<String, PorcelainFlags> = BTreeMap::new();
    for line in raw.lines() {
        if line.len() < 4 {
            continue;
        }
        let mut chars = line.chars();
        let x = chars.next().unwrap_or(' ');
        let y = chars.next().unwrap_or(' ');
        let path_part = &line[3..];
        let target = unquote_git_path(path_part);
        if target.is_empty() {
            continue;
        }
        let flags = classify_porcelain_xy(x, y);
        entries
            .entry(target)
            .and_modify(|prev| {
                prev.staged = prev.staged || flags.staged;
                prev.unstaged = prev.unstaged || flags.unstaged;
            })
            .or_insert(flags);
    }

    let mut files = Vec::new();
    let mut total_added = 0_usize;
    let mut total_removed = 0_usize;

    for (rel, flags) in entries.into_iter().take(64) {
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
        if added == 0 && removed == 0 && status_label == "modified" {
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
            staged: flags.staged,
            unstaged: flags.unstaged,
            git_status: Some(flags.badge.to_owned()),
        });
    }

    Ok(SessionDiffResult {
        files,
        total_added,
        total_removed,
    })
}

/// Stage or unstage specific files (or all changes) in the Git repository at `workspace`.
pub async fn git_stage(
    workspace: &Path,
    paths: &[String],
    unstage: bool,
    all: bool,
) -> Result<GitStatusResult, DaemonError> {
    let status = git_status(workspace).await;
    if !status.is_repo {
        return Err(DaemonError::Git(format!(
            "'{}' is not inside a Git repository",
            workspace.display()
        )));
    }

    let validated: Vec<String> = paths
        .iter()
        .map(|p| validate_git_rel_path(p))
        .collect::<Result<Vec<_>, _>>()?;

    let head_exists = has_git_head(workspace).await;

    if unstage {
        if all || validated.is_empty() {
            if head_exists {
                run_git_ok(workspace, &["reset", "--quiet", "HEAD", "--"]).await?;
            } else {
                let _ = run_git(workspace, &["rm", "--cached", "-r", "--quiet", "--", "."]).await?;
            }
        } else if head_exists {
            let mut args = vec!["reset", "--quiet", "HEAD", "--"];
            for p in &validated {
                args.push(p.as_str());
            }
            run_git_ok(workspace, &args).await?;
        } else {
            let mut args = vec!["rm", "--cached", "--quiet", "--"];
            for p in &validated {
                args.push(p.as_str());
            }
            run_git_ok(workspace, &args).await?;
        }
    } else if all || validated.is_empty() {
        run_git_ok(workspace, &["add", "-A"]).await?;
    } else {
        let mut args = vec!["add", "--"];
        for p in &validated {
            args.push(p.as_str());
        }
        run_git_ok(workspace, &args).await?;
    }

    Ok(git_status(workspace).await)
}

/// Revert working-tree and index changes for `paths` back to `HEAD` (or delete untracked files).
pub async fn git_revert(
    workspace: &Path,
    paths: &[String],
) -> Result<GitStatusResult, DaemonError> {
    let status = git_status(workspace).await;
    if !status.is_repo {
        return Err(DaemonError::Git(format!(
            "'{}' is not inside a Git repository",
            workspace.display()
        )));
    }
    if paths.is_empty() {
        return Err(DaemonError::Git(
            "git.revert requires at least one relative path".into(),
        ));
    }

    let validated: Vec<String> = paths
        .iter()
        .map(|p| validate_git_rel_path(p))
        .collect::<Result<Vec<_>, _>>()?;

    let head_exists = has_git_head(workspace).await;
    for rel in &validated {
        let tracked = run_git(workspace, &["ls-files", "--error-unmatch", "--", rel])
            .await
            .is_ok_and(|o| o.status.success());

        if tracked {
            if head_exists {
                let co = run_git(workspace, &["checkout", "HEAD", "--", rel]).await?;
                if !co.status.success() {
                    run_git_ok(workspace, &["rm", "-f", "--", rel]).await?;
                }
            } else {
                run_git_ok(workspace, &["rm", "-f", "--", rel]).await?;
            }
        } else {
            let contained = axvel_code::resolve_contained_path(workspace, Path::new(rel))?;
            if contained.is_file() {
                tokio::fs::remove_file(&contained).await?;
            }
        }
    }

    Ok(git_status(workspace).await)
}

/// Create a Git commit in `workspace`, optionally staging all changes first.
pub async fn git_commit(
    workspace: &Path,
    message: &str,
    stage_all: bool,
) -> Result<(String, String, GitStatusResult), DaemonError> {
    let status = git_status(workspace).await;
    if !status.is_repo {
        return Err(DaemonError::Git(format!(
            "'{}' is not inside a Git repository",
            workspace.display()
        )));
    }

    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err(DaemonError::Git("commit message must not be empty".into()));
    }

    if stage_all {
        run_git_ok(workspace, &["add", "-A"]).await?;
    }

    run_git_ok(workspace, &["commit", "-m", trimmed]).await?;
    let oid = run_git_ok(workspace, &["rev-parse", "--short", "HEAD"])
        .await?
        .trim()
        .to_owned();
    let summary = trimmed.lines().next().unwrap_or(trimmed).to_owned();
    Ok((oid, summary, git_status(workspace).await))
}

fn resolve_rel_path(base: &Path, raw: &str) -> PathBuf {
    let p = PathBuf::from(raw);
    if p.is_absolute() { p } else { base.join(p) }
}

fn canonical_or_raw(path: &Path) -> PathBuf {
    normalize_workspace_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn init_git_repo(dir: &Path) {
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .expect("git cmd");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init"]);
        run(&["config", "core.autocrlf", "false"]);
        run(&["config", "user.email", "test@axvel.local"]);
        run(&["config", "user.name", "Axvel Test"]);
        fs::write(dir.join("tracked.txt"), "line1\nline2\n").expect("write tracked");
        run(&["add", "tracked.txt"]);
        run(&["commit", "-m", "initial"]);
    }

    #[tokio::test]
    async fn git_stage_unstage_commit_and_diff_lifecycle() {
        let tmp = TempDir::new().expect("tempdir");
        let ws = tmp.path();
        init_git_repo(ws);

        fs::write(ws.join("tracked.txt"), "line1\nline2-edited\n").expect("modify");
        fs::write(ws.join("new_file.rs"), "pub fn hi() {}\n").expect("create untracked");

        // Reject unsafe path arguments
        assert!(
            git_stage(ws, &["../escape.txt".to_owned()], false, false)
                .await
                .is_err()
        );
        assert!(
            git_stage(ws, &["--all".to_owned()], false, false)
                .await
                .is_err()
        );

        let diff0 = git_working_tree_diff(ws).await.expect("diff0");
        assert_eq!(diff0.files.len(), 2);
        let tracked = diff0
            .files
            .iter()
            .find(|f| f.path == "tracked.txt")
            .expect("tracked diff");
        assert!(!tracked.staged);
        assert!(tracked.unstaged);
        assert_eq!(tracked.git_status.as_deref(), Some("M"));

        let untracked = diff0
            .files
            .iter()
            .find(|f| f.path == "new_file.rs")
            .expect("new_file diff");
        assert!(!untracked.staged);
        assert!(untracked.unstaged);
        assert_eq!(untracked.git_status.as_deref(), Some("?"));

        // Stage tracked.txt only
        let st1 = git_stage(ws, &["tracked.txt".to_owned()], false, false)
            .await
            .expect("stage tracked");
        assert_eq!(st1.staged_count, 1);
        assert_eq!(st1.untracked_count, 1);

        let diff1 = git_working_tree_diff(ws).await.expect("diff1");
        let tracked1 = diff1
            .files
            .iter()
            .find(|f| f.path == "tracked.txt")
            .expect("tracked1");
        assert!(tracked1.staged);
        assert!(!tracked1.unstaged);

        // Unstage tracked.txt
        let st2 = git_stage(ws, &["tracked.txt".to_owned()], true, false)
            .await
            .expect("unstage tracked");
        assert_eq!(st2.staged_count, 0);

        // Empty commit message rejected
        assert!(git_commit(ws, "   ", true).await.is_err());

        // Stage all & commit
        let (oid, summary, st3) = git_commit(ws, "feat: add new_file and update tracked", true)
            .await
            .expect("commit");
        assert!(!oid.is_empty());
        assert_eq!(summary, "feat: add new_file and update tracked");
        assert!(!st3.dirty);

        // Modify again and revert
        fs::write(ws.join("tracked.txt"), "reverted-check\n").expect("modify2");
        let st4 = git_revert(ws, &["tracked.txt".to_owned()])
            .await
            .expect("revert");
        assert!(!st4.dirty);
        assert_eq!(
            fs::read_to_string(ws.join("tracked.txt")).expect("read after revert"),
            "line1\nline2-edited\n"
        );
    }

    #[tokio::test]
    async fn dirty_worktree_rejects_non_force_and_allows_force_with_branch_cleanup() {
        let tmp = TempDir::new().expect("tempdir");
        let home = tmp.path().join("axvel-home");
        let ws = tmp.path().join("repo");
        fs::create_dir_all(&ws).expect("mkdir repo");
        init_git_repo(&ws);

        let paths = AxvelPaths::from_root(home);
        let wt = git_worktree_create(&paths, &ws, "feat/dirty-scratch", None)
            .await
            .expect("create worktree");
        assert_eq!(wt.branch.as_deref(), Some("feat/dirty-scratch"));
        assert!(wt.path.exists());

        // Dirty the linked worktree with both a modified tracked file and an untracked file.
        fs::write(wt.path.join("tracked.txt"), "dirty-mod\n").expect("modify in wt");
        fs::write(wt.path.join("untracked.tmp"), "scratch\n").expect("untracked in wt");

        // Non-force removal must fail and preserve the worktree & branch.
        let err = git_worktree_remove(&ws, &wt.path, false, false)
            .await
            .expect_err("dirty worktree should fail without force");
        assert!(!err.to_string().is_empty());
        assert!(wt.path.exists());

        // Force removal with delete_branch=true removes the worktree and deletes the scratch branch.
        git_worktree_remove(&ws, &wt.path, true, true)
            .await
            .expect("force remove dirty worktree");
        assert!(!wt.path.exists());

        let status = git_status(&ws).await;
        assert!(!status.branches.iter().any(|b| b == "feat/dirty-scratch"));
    }
}
