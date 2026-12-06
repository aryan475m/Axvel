//! Scratch git worktree isolation and sequential merge coordination for parallel Coder nodes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use axvel_core::AxvelPaths;
use tokio::process::Command;
use tokio::sync::Mutex;
use tracing::warn;

use crate::error::OrchestratorError;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Active scratch worktree lease owned by an isolated `Coder` node.
#[derive(Debug, Clone)]
pub struct WorktreeLease {
    /// Repository root containing the main checkout.
    pub repo_root: PathBuf,
    /// Scratch branch created for this node (`axvel/orch/...`).
    pub branch: String,
    /// Isolated worktree directory path.
    pub worktree_path: PathBuf,
}

/// Outcome of committing and sequentially merging a scratch worktree branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Scratch worktree had no file changes; worktree and branch were cleaned up.
    NoChanges,
    /// Scratch branch was committed and cleanly merged into the target workspace.
    Merged {
        /// Branch name that was merged and deleted.
        branch: String,
    },
}

/// Coordinates per-repository sequential merges across concurrent worktree-isolated nodes.
#[derive(Default)]
pub struct WorktreeCoordinator {
    repo_locks: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
}

impl WorktreeCoordinator {
    /// Create a new coordinator.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    async fn repo_lock(&self, repo_root: &Path) -> Arc<Mutex<()>> {
        let key = repo_root
            .canonicalize()
            .unwrap_or_else(|_| repo_root.to_path_buf());
        let mut guard = self.repo_locks.lock().await;
        Arc::clone(guard.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
    }

    /// Return `true` if `workspace` is inside a Git repository with at least one commit (`HEAD`).
    pub async fn is_git_repo_with_head(workspace: &Path) -> bool {
        let Ok(in_tree) = run_git_ok(workspace, &["rev-parse", "--is-inside-work-tree"]).await
        else {
            return false;
        };
        if in_tree.trim() != "true" {
            return false;
        }
        run_git_ok(workspace, &["rev-parse", "--verify", "HEAD"])
            .await
            .is_ok()
    }

    /// Create an isolated scratch worktree and branch under `paths.worktrees_dir()/orch/<run_id>/<node>`.
    pub async fn create_scratch_worktree(
        &self,
        paths: &AxvelPaths,
        workspace: &Path,
        run_id: &str,
        node_id: &str,
    ) -> Result<WorktreeLease, OrchestratorError> {
        let top_raw = run_git_ok(workspace, &["rev-parse", "--show-toplevel"]).await?;
        let repo_root = PathBuf::from(top_raw.trim());

        let short_run: String = run_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(16)
            .collect();
        let node_slug: String = node_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let suffix = ulid_short();
        let branch = format!("axvel/orch/{short_run}/{node_slug}-{suffix}");
        let wt_dir = paths
            .worktrees_dir()
            .join("orch")
            .join(&short_run)
            .join(format!("{node_slug}-{suffix}"));

        if let Some(parent) = wt_dir.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        if wt_dir.exists() {
            let _ = tokio::fs::remove_dir_all(&wt_dir).await;
        }
        let _ = run_git_ok(&repo_root, &["worktree", "prune"]).await;

        let wt_str = wt_dir.to_string_lossy().into_owned();
        run_git_ok(&repo_root, &["worktree", "add", "-b", &branch, &wt_str]).await?;

        Ok(WorktreeLease {
            repo_root,
            branch,
            worktree_path: wt_dir,
        })
    }

    /// Commit any worktree changes, acquire the repository merge lock, verify the main checkout
    /// is clean (never clobbering uncommitted main-branch changes), and merge sequentially.
    pub async fn commit_and_merge(
        &self,
        workspace: &Path,
        lease: &WorktreeLease,
        commit_message: &str,
    ) -> Result<MergeOutcome, OrchestratorError> {
        let wt_status = run_git_ok(&lease.worktree_path, &["status", "--porcelain"]).await?;
        if wt_status.trim().is_empty() {
            self.cleanup_worktree_inner(
                &lease.repo_root,
                &lease.worktree_path,
                Some(&lease.branch),
            )
            .await;
            return Ok(MergeOutcome::NoChanges);
        }

        run_git_ok(&lease.worktree_path, &["add", "-A"]).await?;
        run_git_ok(
            &lease.worktree_path,
            &[
                "-c",
                "user.name=Axvel Orchestrator",
                "-c",
                "user.email=axvel@local",
                "commit",
                "-m",
                commit_message,
            ],
        )
        .await?;

        let lock = self.repo_lock(&lease.repo_root).await;
        let _guard = lock.lock().await;

        let main_porcelain = run_git_ok(workspace, &["status", "--porcelain"]).await?;
        if !main_porcelain.trim().is_empty() {
            let dirty_files = parse_porcelain_paths(&main_porcelain);
            self.cleanup_worktree_inner(&lease.repo_root, &lease.worktree_path, None)
                .await;
            return Err(OrchestratorError::MergeConflict {
                branch: lease.branch.clone(),
                files: dirty_files,
                detail: format!(
                    "target workspace has uncommitted changes; preserved scratch branch '{}' without clobbering main checkout",
                    lease.branch
                ),
            });
        }

        let merge_out = run_git(
            workspace,
            &[
                "-c",
                "user.name=Axvel Orchestrator",
                "-c",
                "user.email=axvel@local",
                "merge",
                "--no-ff",
                "--no-edit",
                &lease.branch,
            ],
        )
        .await?;

        if !merge_out.status.success() {
            let conflicts_raw = run_git_ok(workspace, &["diff", "--name-only", "--diff-filter=U"])
                .await
                .unwrap_or_default();
            let files: Vec<String> = conflicts_raw
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let _ = run_git_ok(workspace, &["merge", "--abort"]).await;
            self.cleanup_worktree_inner(&lease.repo_root, &lease.worktree_path, None)
                .await;

            let stderr = String::from_utf8_lossy(&merge_out.stderr).trim().to_owned();
            let stdout = String::from_utf8_lossy(&merge_out.stdout).trim().to_owned();
            let raw_detail = if stderr.is_empty() { stdout } else { stderr };
            let detail = if files.is_empty() {
                raw_detail
            } else {
                format!("merge conflict in: {}", files.join(", "))
            };
            return Err(OrchestratorError::MergeConflict {
                branch: lease.branch.clone(),
                files,
                detail,
            });
        }

        self.cleanup_worktree_inner(&lease.repo_root, &lease.worktree_path, Some(&lease.branch))
            .await;

        Ok(MergeOutcome::Merged {
            branch: lease.branch.clone(),
        })
    }

    /// Remove a scratch worktree (and optionally delete its branch) on cancellation or failure.
    pub async fn cleanup_worktree(&self, lease: &WorktreeLease, delete_branch: bool) {
        let branch = delete_branch.then_some(lease.branch.as_str());
        self.cleanup_worktree_inner(&lease.repo_root, &lease.worktree_path, branch)
            .await;
    }

    async fn cleanup_worktree_inner(
        &self,
        repo_root: &Path,
        worktree_path: &Path,
        delete_branch: Option<&str>,
    ) {
        let wt_str = worktree_path.to_string_lossy().into_owned();
        if let Err(err) = run_git_ok(repo_root, &["worktree", "remove", "--force", &wt_str]).await {
            warn!(worktree = %worktree_path.display(), error = %err, "failed to remove scratch worktree");
            if worktree_path.exists() {
                let _ = tokio::fs::remove_dir_all(worktree_path).await;
            }
        }
        let _ = run_git_ok(repo_root, &["worktree", "prune"]).await;
        if let Some(branch) = delete_branch {
            let _ = run_git_ok(repo_root, &["branch", "-D", branch]).await;
        }
    }
}

fn parse_porcelain_paths(porcelain: &str) -> Vec<String> {
    porcelain
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim_end();
            if trimmed.len() <= 3 {
                return None;
            }
            Some(trimmed[3..].trim().to_owned())
        })
        .collect()
}

fn ulid_short() -> String {
    let u = ulid::Ulid::generate().to_string();
    u.chars().rev().take(6).collect()
}

async fn run_git(cwd: &Path, args: &[&str]) -> Result<std::process::Output, OrchestratorError> {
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
        .map_err(|e| OrchestratorError::Git(format!("failed to invoke git: {e}")))
}

async fn run_git_ok(cwd: &Path, args: &[&str]) -> Result<String, OrchestratorError> {
    let out = run_git(cwd, args).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(OrchestratorError::Git(if detail.is_empty() {
            format!("git {} failed with {}", args.join(" "), out.status)
        } else {
            detail
        }));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
