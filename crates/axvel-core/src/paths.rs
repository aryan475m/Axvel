//! Standard filesystem layout under `~/.axvel` (or `$AXVEL_HOME`).

use std::path::{Path, PathBuf};

use directories::BaseDirs;

use crate::error::CoreError;

/// Resolved filesystem paths for Axvel daemon state, caches, and workspace overrides.
#[derive(Debug, Clone)]
pub struct AxvelPaths {
    root: PathBuf,
}

impl AxvelPaths {
    /// Resolve Axvel's home directory from `AXVEL_HOME` or `~/.axvel`.
    pub fn resolve() -> Result<Self, CoreError> {
        if let Some(env_home) = std::env::var_os("AXVEL_HOME").filter(|v| !v.is_empty()) {
            return Ok(Self {
                root: PathBuf::from(env_home),
            });
        }
        let base = BaseDirs::new()
            .ok_or_else(|| CoreError::Config("unable to resolve user home directory".into()))?;
        Ok(Self {
            root: base.home_dir().join(".axvel"),
        })
    }

    /// Construct paths rooted at an explicit directory (useful for tests and `--ephemeral`).
    #[must_use]
    pub fn from_root(root: PathBuf) -> Self {
        Self { root }
    }

    /// Root Axvel state directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Global TOML config file (`~/.axvel/config.toml`).
    #[must_use]
    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    /// SQLite database path (`~/.axvel/axvel.db`).
    #[must_use]
    pub fn db_file(&self) -> PathBuf {
        self.root.join("axvel.db")
    }

    /// Content-addressed blob root (`~/.axvel/blobs`).
    #[must_use]
    pub fn blobs_dir(&self) -> PathBuf {
        self.root.join("blobs")
    }

    /// Rolling JSON logs directory (`~/.axvel/logs`).
    #[must_use]
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// Runtime directory (`~/.axvel/run`) containing IPC socket and auth token.
    #[must_use]
    pub fn run_dir(&self) -> PathBuf {
        self.root.join("run")
    }

    /// Auth token file (`~/.axvel/run/auth`).
    #[must_use]
    pub fn auth_token_file(&self) -> PathBuf {
        self.run_dir().join("auth")
    }

    /// Downloaded models directory (`~/.axvel/models`).
    #[must_use]
    pub fn models_dir(&self) -> PathBuf {
        self.root.join("models")
    }

    /// Managed inference runtime binaries (`~/.axvel/runtimes`).
    #[must_use]
    pub fn runtimes_dir(&self) -> PathBuf {
        self.root.join("runtimes")
    }

    /// Shadow checkpoint git repositories (`~/.axvel/checkpoints`).
    #[must_use]
    pub fn checkpoints_dir(&self) -> PathBuf {
        self.root.join("checkpoints")
    }

    /// Managed isolated Git worktrees (`~/.axvel/worktrees`).
    #[must_use]
    pub fn worktrees_dir(&self) -> PathBuf {
        self.root.join("worktrees")
    }

    /// Workspace-local config override path (`<workspace>/.axvel/config.toml`).
    #[must_use]
    pub fn workspace_config_file(workspace_root: &Path) -> PathBuf {
        workspace_root.join(".axvel").join("config.toml")
    }

    /// Global user skills directory (`~/.axvel/skills`).
    #[must_use]
    pub fn skills_dir(&self) -> PathBuf {
        self.root.join("skills")
    }

    /// Workspace-local skills directory (`<workspace>/.axvel/skills`).
    #[must_use]
    pub fn workspace_skills_dir(workspace_root: &Path) -> PathBuf {
        workspace_root.join(".axvel").join("skills")
    }

    /// Create all core Axvel directories if they do not yet exist.
    pub fn ensure_dirs(&self) -> Result<(), CoreError> {
        for dir in [
            self.root(),
            &self.blobs_dir(),
            &self.logs_dir(),
            &self.run_dir(),
            &self.models_dir(),
            &self.runtimes_dir(),
            &self.checkpoints_dir(),
            &self.worktrees_dir(),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}
