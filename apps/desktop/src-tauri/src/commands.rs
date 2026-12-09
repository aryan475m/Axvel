//! Tauri IPC commands exposed to the Svelte frontend.

use std::path::{Path, PathBuf};

use axvel_ipc::AuthToken;
use axvel_protocol::events::EventEnvelope;
use serde_json::Value;
use tauri::ipc::Channel;
use tauri::{AppHandle, State, Window};
use tracing::debug;

use crate::bridge::{ConnectionStatusDto, DaemonBridge, DaemonTestResult};
use crate::embedded_browser::{self, EmbeddedBrowserEventDto, EmbeddedBrowserState};
use crate::profiles::{RemoteDaemonProfileDto, RemoteDaemonProfileUpsert, RemoteProfileStore};

/// Return the current daemon connection status.
#[tauri::command]
pub async fn daemon_status(bridge: State<'_, DaemonBridge>) -> Result<ConnectionStatusDto, String> {
    Ok(bridge.status().await)
}

/// Reconnect (or attach/spawn) the daemon IPC bridge.
#[tauri::command]
pub async fn daemon_reconnect(
    bridge: State<'_, DaemonBridge>,
) -> Result<ConnectionStatusDto, String> {
    bridge.connect_or_reconnect().await
}

/// List saved remote daemon profiles (tokens remain in OS keyring and are never returned).
#[tauri::command]
pub fn daemon_profiles_list(
    profiles: State<'_, RemoteProfileStore>,
) -> Result<Vec<RemoteDaemonProfileDto>, String> {
    profiles.list()
}

/// Create or update a remote daemon profile, storing any bearer token in the OS keyring.
#[tauri::command]
pub fn daemon_profile_upsert(
    profiles: State<'_, RemoteProfileStore>,
    profile: RemoteDaemonProfileUpsert,
) -> Result<RemoteDaemonProfileDto, String> {
    profiles.upsert(profile)
}

/// Delete a remote daemon profile and remove its OS keyring token; switches back to local if active.
#[tauri::command]
pub async fn daemon_profile_delete(
    profiles: State<'_, RemoteProfileStore>,
    bridge: State<'_, DaemonBridge>,
    id: String,
) -> Result<bool, String> {
    let status = bridge.status().await;
    let deleted = profiles.delete(&id)?;
    if deleted && status.profile_id.as_deref() == Some(id.as_str()) {
        let _ = bridge.switch_to_local().await;
    }
    Ok(deleted)
}

/// Test a remote WebSocket daemon connection (handshake + `daemon.ping` within 5s).
#[tauri::command]
pub async fn daemon_test_connection(
    profiles: State<'_, RemoteProfileStore>,
    url: Option<String>,
    token: Option<String>,
    profile_id: Option<String>,
) -> Result<DaemonTestResult, String> {
    let (target_url, target_token) = if let Some(pid) = profile_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (prof, saved_tok) = profiles.load_for_connect(pid)?;
        let override_url = url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or(prof.url);
        let override_tok = match token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => AuthToken::from_raw(raw).map_err(|e| e.to_string())?,
            None => saved_tok,
        };
        (override_url, override_tok)
    } else {
        let raw_url = url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "WebSocket URL is required".to_owned())?
            .to_owned();
        let raw_tok = token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "bearer token is required".to_owned())?;
        let parsed_tok = AuthToken::from_raw(raw_tok).map_err(|e| e.to_string())?;
        (raw_url, parsed_tok)
    };

    Ok(DaemonBridge::test_connection(&target_url, &target_token).await)
}

/// Switch the desktop bridge to an authenticated saved remote daemon profile.
#[tauri::command]
pub async fn daemon_switch_remote(
    profiles: State<'_, RemoteProfileStore>,
    bridge: State<'_, DaemonBridge>,
    profile_id: String,
) -> Result<ConnectionStatusDto, String> {
    let (profile, token) = profiles.load_for_connect(&profile_id)?;
    let status = bridge
        .switch_to_remote(profile.id.clone(), profile.name, profile.url, token)
        .await?;
    let _ = profiles.touch_last_connected(&profile.id);
    Ok(status)
}

/// Switch the desktop bridge back to the local embedded/attached daemon.
#[tauri::command]
pub async fn daemon_switch_local(
    bridge: State<'_, DaemonBridge>,
) -> Result<ConnectionStatusDto, String> {
    bridge.switch_to_local().await
}

/// Forward a JSON-RPC 2.0 call to `axveld` over `axvel-ipc`.
#[tauri::command]
pub async fn rpc_call(
    bridge: State<'_, DaemonBridge>,
    method: String,
    params: Option<Value>,
) -> Result<Value, String> {
    bridge.call_raw(&method, params).await
}

/// Attach a Tauri [`Channel`] to stream live [`EventEnvelope`] notifications into the UI.
#[tauri::command]
pub async fn subscribe_events(
    bridge: State<'_, DaemonBridge>,
    on_event: Channel<EventEnvelope>,
) -> Result<(), String> {
    let mut rx = bridge.subscribe_events_rx();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(env) => {
                    if on_event.send(env).is_err() {
                        debug!("frontend event channel closed");
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    debug!("desktop event stream lagged by {skipped} events");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    Ok(())
}

/// Walk upward from `start` until a directory containing `.git` is found, or fall back to `start`.
fn resolve_git_root_or_cwd(start: &Path) -> PathBuf {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            return dir.to_path_buf();
        }
        cur = dir.parent();
    }
    start.to_path_buf()
}

/// Resolve the active git branch name (or short commit hash) for `start`, if inside a git repo.
fn read_git_branch_from(start: &Path) -> Option<String> {
    let root = resolve_git_root_or_cwd(start);
    let dot_git = root.join(".git");
    if !dot_git.exists() {
        return None;
    }

    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        let content = std::fs::read_to_string(&dot_git).ok()?;
        let rel = content.trim().strip_prefix("gitdir:")?.trim();
        let candidate = PathBuf::from(rel);
        if candidate.is_absolute() {
            candidate
        } else {
            root.join(candidate)
        }
    };

    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let trimmed = head.trim();
    if let Some(rest) = trimmed.strip_prefix("ref:") {
        let ref_path = rest.trim();
        let branch = ref_path
            .strip_prefix("refs/heads/")
            .unwrap_or(ref_path)
            .to_owned();
        if branch.is_empty() {
            None
        } else {
            Some(branch)
        }
    } else if trimmed.len() >= 7 {
        Some(trimmed[..7].to_owned())
    } else if !trimmed.is_empty() {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

/// Return a sensible default workspace directory (git root if available, else current directory).
#[tauri::command]
pub fn default_workspace_dir() -> String {
    std::env::current_dir()
        .ok()
        .map(|cwd| resolve_git_root_or_cwd(&cwd))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Return the active git branch or short HEAD hash for `path`, if inside a git repository.
#[tauri::command]
pub fn workspace_git_branch(path: String) -> Option<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    read_git_branch_from(Path::new(trimmed))
}

/// Toggle WebView developer tools (debug builds only; always disabled in release builds).
#[tauri::command]
pub fn toggle_devtools(window: tauri::WebviewWindow) -> bool {
    #[cfg(debug_assertions)]
    {
        if window.is_devtools_open() {
            window.close_devtools();
            false
        } else {
            window.open_devtools();
            true
        }
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = window;
        false
    }
}

/// Create or navigate the native embedded child webview at the given logical bounds.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn embedded_browser_open(
    app: AppHandle,
    window: Window,
    state: State<'_, EmbeddedBrowserState>,
    url: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<EmbeddedBrowserEventDto, String> {
    embedded_browser::open_or_navigate(app, window, state.inner(), url, x, y, width, height).await
}

/// Update the logical position and dimensions of the embedded child webview.
#[tauri::command]
pub fn embedded_browser_set_bounds(
    app: AppHandle,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    embedded_browser::set_bounds(&app, x, y, width, height)
}

/// Show or hide the embedded child webview so UI overlays are never occluded.
#[tauri::command]
pub fn embedded_browser_set_visible(
    app: AppHandle,
    state: State<'_, EmbeddedBrowserState>,
    visible: bool,
) -> Result<(), String> {
    embedded_browser::set_visible(&app, state.inner(), visible)
}

/// Trigger `"back"`, `"forward"`, or `"reload"` on the embedded child webview.
#[tauri::command]
pub fn embedded_browser_nav(
    app: AppHandle,
    state: State<'_, EmbeddedBrowserState>,
    action: String,
) -> Result<(), String> {
    embedded_browser::navigate_action(&app, state.inner(), &action)
}

/// Close and destroy the embedded child webview.
#[tauri::command]
pub fn embedded_browser_close(
    app: AppHandle,
    state: State<'_, EmbeddedBrowserState>,
) -> Result<(), String> {
    embedded_browser::close(&app, state.inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_git_root_walks_ancestors_and_falls_back_to_start() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let repo = tmp.path().join("repo");
        let nested = repo.join("apps").join("desktop").join("src-tauri");
        std::fs::create_dir_all(&nested).expect("mkdir nested");
        std::fs::create_dir_all(repo.join(".git")).expect("mkdir .git");

        assert_eq!(resolve_git_root_or_cwd(&nested), repo);

        let outside = tmp.path().join("plain");
        std::fs::create_dir_all(&outside).expect("mkdir outside");
        assert_eq!(resolve_git_root_or_cwd(&outside), outside);
    }

    #[test]
    fn read_git_branch_parses_ref_detached_and_worktree_gitdir() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let repo = tmp.path().join("repo");
        let nested = repo.join("sub").join("dir");
        std::fs::create_dir_all(repo.join(".git")).expect("mkdir .git");
        std::fs::create_dir_all(&nested).expect("mkdir nested");

        std::fs::write(repo.join(".git").join("HEAD"), "ref: refs/heads/main\n")
            .expect("write HEAD");
        assert_eq!(read_git_branch_from(&nested).as_deref(), Some("main"));

        std::fs::write(
            repo.join(".git").join("HEAD"),
            "ref: refs/heads/feat/obsidian-ui\n",
        )
        .expect("write branch");
        assert_eq!(
            read_git_branch_from(&repo).as_deref(),
            Some("feat/obsidian-ui")
        );

        std::fs::write(
            repo.join(".git").join("HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .expect("write detached");
        assert_eq!(read_git_branch_from(&repo).as_deref(), Some("0123456"));

        let wt = tmp.path().join("worktree");
        let actual_gitdir = tmp.path().join("wt_gitdir");
        std::fs::create_dir_all(&wt).expect("mkdir wt");
        std::fs::create_dir_all(&actual_gitdir).expect("mkdir wt_gitdir");
        std::fs::write(
            actual_gitdir.join("HEAD"),
            "ref: refs/heads/batch-b-worktree\n",
        )
        .expect("write wt HEAD");
        std::fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", actual_gitdir.display()),
        )
        .expect("write .git file");
        assert_eq!(
            read_git_branch_from(&wt).as_deref(),
            Some("batch-b-worktree")
        );
    }
}
