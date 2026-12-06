//! Lazy per-`(workspace_root, language_id)` LSP client pool and status reporting.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axvel_core::config::LspConfig;
use axvel_protocol::events::DiagnosticItem;
use axvel_protocol::methods::{LspServerStatusDto, LspStatusResult};
use tokio::sync::Mutex;
use tracing::{debug, warn};

use crate::client::{
    DefinitionLocation, LspClient, count_diagnostics, normalize_display_path, resolve_abs_path,
    strip_windows_verbatim,
};
use crate::error::LspError;
use crate::registry::LspRegistry;

/// Outcome of notifying the LSP pool about a modified file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiagnosticsReport {
    /// Workspace-relative (or normalized) path of the file.
    pub path: String,
    /// Whether an LSP server was available and running for this file.
    pub server_available: bool,
    /// Language identifier matched for this file, if any.
    pub language_id: Option<String>,
    /// Diagnostics currently cached for this file.
    pub diagnostics: Vec<DiagnosticItem>,
    /// Total error count across the workspace.
    pub total_errors: usize,
    /// Total warning count across the workspace.
    pub total_warnings: usize,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct PoolKey {
    workspace: PathBuf,
    language_id: String,
}

#[derive(Clone)]
struct PoolEntry {
    command_display: String,
    resolved_path: Option<PathBuf>,
    state: String,
    client: Option<Arc<LspClient>>,
    last_error: Option<String>,
}

/// Manages lazily-started language servers keyed by `(workspace_root, language_id)`.
pub struct LspPool {
    config: LspConfig,
    registry: LspRegistry,
    entries: Mutex<HashMap<PoolKey, PoolEntry>>,
}

impl Default for LspPool {
    fn default() -> Self {
        Self::new(LspConfig::default())
    }
}

impl LspPool {
    /// Create a new LSP pool configured by `config`.
    #[must_use]
    pub fn new(config: LspConfig) -> Self {
        let registry = LspRegistry::from_config(&config);
        Self {
            config,
            registry,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Borrow the underlying server registry.
    #[must_use]
    pub fn registry(&self) -> &LspRegistry {
        &self.registry
    }

    /// Pre-register an already started [`LspClient`] for `(workspace, language_id)` (useful in tests).
    pub async fn register_client(
        &self,
        workspace: &Path,
        language_id: impl Into<String>,
        command_display: impl Into<String>,
        client: Arc<LspClient>,
    ) {
        let key = PoolKey {
            workspace: canonical_ws(workspace),
            language_id: language_id.into(),
        };
        let entry = PoolEntry {
            command_display: command_display.into(),
            resolved_path: None,
            state: "running".to_owned(),
            client: Some(client),
            last_error: None,
        };
        let mut guard = self.entries.lock().await;
        guard.insert(key, entry);
    }

    /// Notify the appropriate language server that `path` changed on disk and wait up to
    /// `timeout_override` (or `config.diagnostics_timeout_ms`) for fresh diagnostics.
    ///
    /// Never errors when no language server binary is installed; instead returns
    /// `server_available: false` so the agent loop continues uninterrupted.
    pub async fn notify_file_changed_and_wait(
        &self,
        workspace: &Path,
        path: &Path,
        timeout_override: Option<Duration>,
    ) -> FileDiagnosticsReport {
        let abs = resolve_abs_path(workspace, path);
        let display_path = normalize_display_path(workspace, &abs);

        if !self.config.enabled {
            return FileDiagnosticsReport {
                path: display_path,
                server_available: false,
                language_id: None,
                diagnostics: Vec::new(),
                total_errors: 0,
                total_warnings: 0,
            };
        }

        let Some(resolved) = self.registry.resolve_for_path(&abs) else {
            return FileDiagnosticsReport {
                path: display_path,
                server_available: false,
                language_id: None,
                diagnostics: Vec::new(),
                total_errors: 0,
                total_warnings: 0,
            };
        };

        let ws = canonical_ws(workspace);
        let key = PoolKey {
            workspace: ws.clone(),
            language_id: resolved.language_id.clone(),
        };

        let client = match self.get_or_spawn_client(&key, &resolved).await {
            Some(c) => c,
            None => {
                let (total_errors, total_warnings) = self.workspace_counts(&ws).await;
                return FileDiagnosticsReport {
                    path: display_path,
                    server_available: false,
                    language_id: Some(resolved.language_id),
                    diagnostics: Vec::new(),
                    total_errors,
                    total_warnings,
                };
            }
        };

        let timeout = timeout_override
            .unwrap_or_else(|| Duration::from_millis(self.config.diagnostics_timeout_ms.max(100)));

        let diags = match client.notify_file_changed_and_wait(&abs, timeout).await {
            Ok(items) => items,
            Err(err) => {
                warn!(
                    language_id = %resolved.language_id,
                    path = %display_path,
                    "LSP post-edit check failed: {err}"
                );
                let mut guard = self.entries.lock().await;
                if let Some(entry) = guard.get_mut(&key) {
                    entry.last_error = Some(err.to_string());
                    if !client.is_alive() {
                        entry.state = "error".to_owned();
                        entry.client = None;
                    }
                }
                Vec::new()
            }
        };

        let (total_errors, total_warnings) = self.workspace_counts(&ws).await;
        FileDiagnosticsReport {
            path: display_path,
            server_available: true,
            language_id: Some(resolved.language_id),
            diagnostics: diags,
            total_errors,
            total_warnings,
        }
    }

    /// Return all cached diagnostics for `workspace` (optionally filtered to `path`).
    pub async fn diagnostics(&self, workspace: &Path, path: Option<&Path>) -> Vec<DiagnosticItem> {
        let ws = canonical_ws(workspace);
        let clients: Vec<Arc<LspClient>> = {
            let guard = self.entries.lock().await;
            guard
                .iter()
                .filter(|(k, _)| k.workspace == ws)
                .filter_map(|(_, e)| e.client.clone())
                .collect()
        };

        let mut all = Vec::new();
        for client in clients {
            all.extend(client.diagnostics(path));
        }
        all.sort_by(|a, b| {
            a.severity
                .cmp(&b.severity)
                .then_with(|| a.file.cmp(&b.file))
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.col.cmp(&b.col))
        });
        all
    }

    /// Query `textDocument/definition` for `(workspace, path, 1-based line, 1-based col)`.
    pub async fn definition(
        &self,
        workspace: &Path,
        path: &Path,
        line: u32,
        col: u32,
    ) -> Result<Vec<DefinitionLocation>, LspError> {
        if !self.config.enabled {
            return Err(LspError::Unavailable {
                language_id: "unknown".to_owned(),
                command: "disabled".to_owned(),
            });
        }
        let abs = resolve_abs_path(workspace, path);
        let resolved =
            self.registry
                .resolve_for_path(&abs)
                .ok_or_else(|| LspError::Unavailable {
                    language_id: "unknown".to_owned(),
                    command: "none".to_owned(),
                })?;

        let ws = canonical_ws(workspace);
        let key = PoolKey {
            workspace: ws,
            language_id: resolved.language_id.clone(),
        };

        let client =
            self.get_or_spawn_client(&key, &resolved)
                .await
                .ok_or(LspError::Unavailable {
                    language_id: resolved.language_id,
                    command: resolved.command,
                })?;

        client.definition(&abs, line, col).await
    }

    /// Report active and detected language servers plus diagnostic counts.
    pub async fn status(&self, workspace_filter: Option<&Path>) -> LspStatusResult {
        let filter_ws = workspace_filter.map(canonical_ws);
        let probed = self.registry.probe_all();
        let guard = self.entries.lock().await;

        let mut servers = Vec::new();
        let mut covered_langs = std::collections::HashSet::new();
        let mut total_errors = 0_usize;
        let mut total_warnings = 0_usize;

        for (key, entry) in guard.iter() {
            if let Some(ref fws) = filter_ws
                && &key.workspace != fws
            {
                continue;
            }
            covered_langs.insert(key.language_id.clone());
            let (err_cnt, warn_cnt) = entry
                .client
                .as_ref()
                .map(|c| c.diagnostic_counts())
                .unwrap_or((0, 0));
            total_errors += err_cnt;
            total_warnings += warn_cnt;

            let installed = entry.resolved_path.is_some() || entry.client.is_some();
            let state = match &entry.client {
                Some(c) if c.is_alive() => "running".to_owned(),
                Some(_) => "stopped".to_owned(),
                None => entry.state.clone(),
            };
            let last_error = entry
                .client
                .as_ref()
                .and_then(|c| c.last_error())
                .or_else(|| entry.last_error.clone());

            servers.push(LspServerStatusDto {
                language_id: key.language_id.clone(),
                command: entry.command_display.clone(),
                workspace: Some(key.workspace.clone()),
                state,
                installed,
                resolved_path: entry.resolved_path.clone(),
                error_count: err_cnt,
                warning_count: warn_cnt,
                last_error,
            });
        }

        for probe in probed {
            if covered_langs.contains(&probe.language_id) {
                continue;
            }
            let state = if !self.config.enabled || !probe.enabled {
                "disabled"
            } else if probe.installed {
                "available"
            } else {
                "unavailable"
            };
            servers.push(LspServerStatusDto {
                language_id: probe.language_id,
                command: probe.command_display,
                workspace: None,
                state: state.to_owned(),
                installed: probe.installed,
                resolved_path: probe.resolved_path,
                error_count: 0,
                warning_count: 0,
                last_error: None,
            });
        }

        servers.sort_by(|a, b| a.language_id.cmp(&b.language_id));

        LspStatusResult {
            servers,
            total_errors,
            total_warnings,
        }
    }

    /// Gracefully shut down every managed LSP server process.
    pub async fn shutdown_all(&self) {
        let clients: Vec<Arc<LspClient>> = {
            let mut guard = self.entries.lock().await;
            guard
                .drain()
                .filter_map(|(_, entry)| entry.client)
                .collect()
        };
        for client in clients {
            client.shutdown().await;
        }
    }

    async fn workspace_counts(&self, ws: &Path) -> (usize, usize) {
        let clients: Vec<Arc<LspClient>> = {
            let guard = self.entries.lock().await;
            guard
                .iter()
                .filter(|(k, _)| k.workspace == ws)
                .filter_map(|(_, e)| e.client.clone())
                .collect()
        };
        let mut all = Vec::new();
        for c in clients {
            all.extend(c.diagnostics(None));
        }
        count_diagnostics(all.iter())
    }

    async fn get_or_spawn_client(
        &self,
        key: &PoolKey,
        resolved: &crate::registry::ResolvedServer,
    ) -> Option<Arc<LspClient>> {
        {
            let guard = self.entries.lock().await;
            if let Some(existing) = guard.get(key) {
                if let Some(ref c) = existing.client
                    && c.is_alive()
                {
                    return Some(Arc::clone(c));
                }
                if existing.state == "unavailable" {
                    return None;
                }
            }
        }

        let mut cmd_parts = vec![resolved.command.clone()];
        cmd_parts.extend(resolved.args.clone());
        let command_display = cmd_parts.join(" ");

        let Some(ref binary_path) = resolved.resolved_path else {
            debug!(
                language_id = %resolved.language_id,
                command = %command_display,
                "LSP binary not installed; marking unavailable"
            );
            let mut guard = self.entries.lock().await;
            guard.insert(
                key.clone(),
                PoolEntry {
                    command_display,
                    resolved_path: None,
                    state: "unavailable".to_owned(),
                    client: None,
                    last_error: None,
                },
            );
            return None;
        };

        match LspClient::spawn(
            key.workspace.clone(),
            resolved.language_id.clone(),
            binary_path,
            &resolved.args,
        )
        .await
        {
            Ok(client) => {
                let arc = Arc::new(client);
                let mut guard = self.entries.lock().await;
                guard.insert(
                    key.clone(),
                    PoolEntry {
                        command_display,
                        resolved_path: Some(binary_path.clone()),
                        state: "running".to_owned(),
                        client: Some(Arc::clone(&arc)),
                        last_error: None,
                    },
                );
                Some(arc)
            }
            Err(err) => {
                warn!(
                    language_id = %resolved.language_id,
                    command = %command_display,
                    "failed to start LSP server: {err}"
                );
                let mut guard = self.entries.lock().await;
                guard.insert(
                    key.clone(),
                    PoolEntry {
                        command_display,
                        resolved_path: Some(binary_path.clone()),
                        state: "error".to_owned(),
                        client: None,
                        last_error: Some(err.to_string()),
                    },
                );
                None
            }
        }
    }
}

fn canonical_ws(workspace: &Path) -> PathBuf {
    strip_windows_verbatim(&fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf()))
}
