//! Native child `Webview` management for Axvel's embedded live browser tab.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Rect, Url, WebviewBuilder,
    WebviewUrl, Window,
};
use tokio::sync::Mutex as AsyncMutex;
use tracing::debug;

/// Fixed label for the child webview hosted inside the main Axvel window.
pub const EMBEDDED_BROWSER_LABEL: &str = "axvel-embedded-browser";

/// Tauri event emitted to the `"main"` webview whenever embedded browser state changes.
pub const EMBEDDED_BROWSER_EVENT: &str = "axvel://embedded-browser-state";

/// Snapshot of the native embedded browser state sent to the Svelte frontend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EmbeddedBrowserEventDto {
    /// Whether an embedded browser session is currently open.
    pub active: bool,
    /// Current page URL.
    pub url: String,
    /// Current document title.
    pub title: String,
    /// Whether a navigation/load is currently in progress.
    pub loading: bool,
    /// Whether backward history navigation is available.
    pub can_go_back: bool,
    /// Whether forward history navigation is available.
    pub can_go_forward: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingNav {
    OpenOrNavigate,
    Back,
    Forward,
    Reload,
}

#[derive(Debug, Default)]
struct EmbeddedNavInner {
    active: bool,
    entries: Vec<String>,
    index: Option<usize>,
    title: String,
    loading: bool,
    visible: bool,
    pending_nav: Option<PendingNav>,
}

impl EmbeddedNavInner {
    fn snapshot(&self) -> EmbeddedBrowserEventDto {
        let url = self
            .index
            .and_then(|i| self.entries.get(i))
            .cloned()
            .unwrap_or_default();
        let can_go_back = self.index.is_some_and(|i| i > 0);
        let can_go_forward = self.index.is_some_and(|i| i + 1 < self.entries.len());

        EmbeddedBrowserEventDto {
            active: self.active,
            url,
            title: self.title.clone(),
            loading: self.loading,
            can_go_back,
            can_go_forward,
        }
    }

    fn record_initial_open(&mut self, url: &str) {
        self.active = true;
        self.entries.clear();
        self.entries.push(url.to_owned());
        self.index = Some(0);
        self.title.clear();
        self.loading = true;
        self.visible = true;
        self.pending_nav = Some(PendingNav::OpenOrNavigate);
    }

    fn record_explicit_navigate(&mut self, url: &str) {
        self.active = true;
        self.loading = true;
        self.visible = true;
        self.pending_nav = Some(PendingNav::OpenOrNavigate);
        self.push_or_replace_for_navigate(url);
    }

    fn push_or_replace_for_navigate(&mut self, url: &str) {
        if let Some(idx) = self.index {
            if self.entries.get(idx).is_some_and(|cur| cur == url) {
                return;
            }
            self.entries.truncate(idx + 1);
        } else {
            self.entries.clear();
        }
        self.entries.push(url.to_owned());
        self.index = Some(self.entries.len().saturating_sub(1));
    }

    fn on_page_load_started(&mut self, url: &str) {
        if !is_trackable_url(url) {
            return;
        }
        let was_loading = self.loading;
        self.active = true;
        self.loading = true;
        match self.pending_nav.take() {
            Some(PendingNav::OpenOrNavigate | PendingNav::Reload) => {
                if let Some(idx) = self.index
                    && let Some(slot) = self.entries.get_mut(idx)
                {
                    *slot = url.to_owned();
                } else {
                    self.entries.push(url.to_owned());
                    self.index = Some(self.entries.len().saturating_sub(1));
                }
            }
            Some(PendingNav::Back) => {
                if let Some(idx) = self.index
                    && idx > 0
                {
                    let prev = idx - 1;
                    self.index = Some(prev);
                    if let Some(slot) = self.entries.get_mut(prev) {
                        *slot = url.to_owned();
                    }
                }
            }
            Some(PendingNav::Forward) => {
                if let Some(idx) = self.index
                    && idx + 1 < self.entries.len()
                {
                    let next = idx + 1;
                    self.index = Some(next);
                    if let Some(slot) = self.entries.get_mut(next) {
                        *slot = url.to_owned();
                    }
                }
            }
            None => {
                if was_loading
                    && let Some(idx) = self.index
                    && let Some(slot) = self.entries.get_mut(idx)
                {
                    // In-flight HTTP 301/302 redirect updates the active entry in place
                    // rather than pushing a spurious Back history entry.
                    *slot = url.to_owned();
                } else {
                    self.push_or_replace_for_navigate(url);
                }
            }
        }
    }

    fn on_page_load_finished(&mut self, url: &str) {
        if !is_trackable_url(url) {
            return;
        }
        self.active = true;
        self.loading = false;
        match self.pending_nav.take() {
            Some(PendingNav::Back) => {
                if let Some(idx) = self.index
                    && idx > 0
                {
                    let prev = idx - 1;
                    self.index = Some(prev);
                    if let Some(slot) = self.entries.get_mut(prev) {
                        *slot = url.to_owned();
                    }
                }
            }
            Some(PendingNav::Forward) => {
                if let Some(idx) = self.index
                    && idx + 1 < self.entries.len()
                {
                    let next = idx + 1;
                    self.index = Some(next);
                    if let Some(slot) = self.entries.get_mut(next) {
                        *slot = url.to_owned();
                    }
                }
            }
            Some(PendingNav::OpenOrNavigate | PendingNav::Reload) | None => {
                if let Some(idx) = self.index
                    && let Some(slot) = self.entries.get_mut(idx)
                {
                    *slot = url.to_owned();
                } else {
                    self.entries.push(url.to_owned());
                    self.index = Some(self.entries.len().saturating_sub(1));
                }
            }
        }
    }

    fn on_title_changed(&mut self, title: String, current_url: Option<&str>) {
        self.title = title;
        if let Some(url) = current_url
            && is_trackable_url(url)
            && !self.loading
        {
            match self.pending_nav.take() {
                Some(PendingNav::Back) => {
                    if let Some(idx) = self.index
                        && idx > 0
                    {
                        self.index = Some(idx - 1);
                    }
                }
                Some(PendingNav::Forward) => {
                    if let Some(idx) = self.index
                        && idx + 1 < self.entries.len()
                    {
                        self.index = Some(idx + 1);
                    }
                }
                Some(PendingNav::OpenOrNavigate | PendingNav::Reload) | None => {
                    if let Some(idx) = self.index
                        && self.entries.get(idx).is_some_and(|cur| cur != url)
                    {
                        self.push_or_replace_for_navigate(url);
                    }
                }
            }
        }
    }

    fn prepare_back(&mut self) -> bool {
        if self.index.is_some_and(|i| i > 0) {
            self.pending_nav = Some(PendingNav::Back);
            self.loading = true;
            true
        } else {
            false
        }
    }

    fn prepare_forward(&mut self) -> bool {
        if self.index.is_some_and(|i| i + 1 < self.entries.len()) {
            self.pending_nav = Some(PendingNav::Forward);
            self.loading = true;
            true
        } else {
            false
        }
    }

    fn prepare_reload(&mut self) {
        self.pending_nav = Some(PendingNav::Reload);
        self.loading = true;
    }

    fn clear_loading(&mut self) {
        self.loading = false;
        self.pending_nav = None;
    }

    fn reset(&mut self) {
        self.active = false;
        self.entries.clear();
        self.index = None;
        self.title.clear();
        self.loading = false;
        self.visible = false;
        self.pending_nav = None;
    }
}

/// Shared Tauri-managed state for the embedded child webview.
#[derive(Clone, Default)]
pub struct EmbeddedBrowserState {
    inner: Arc<Mutex<EmbeddedNavInner>>,
    lifecycle_lock: Arc<AsyncMutex<()>>,
}

impl EmbeddedBrowserState {
    /// Create a fresh [`EmbeddedBrowserState`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Return a snapshot of the current embedded browser state.
    #[must_use]
    pub fn snapshot(&self) -> EmbeddedBrowserEventDto {
        self.inner
            .lock()
            .map(|g| g.snapshot())
            .unwrap_or_else(|_| EmbeddedBrowserEventDto {
                active: false,
                url: String::new(),
                title: String::new(),
                loading: false,
                can_go_back: false,
                can_go_forward: false,
            })
    }

    fn record_initial_open(&self, url: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.record_initial_open(url);
        }
    }

    fn record_explicit_navigate(&self, url: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.record_explicit_navigate(url);
        }
    }

    fn on_page_load_started(&self, url: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.on_page_load_started(url);
        }
    }

    fn on_page_load_finished(&self, url: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.on_page_load_finished(url);
        }
    }

    fn on_title_changed(&self, title: String, current_url: Option<&str>) {
        if let Ok(mut g) = self.inner.lock() {
            g.on_title_changed(title, current_url);
        }
    }

    fn prepare_back(&self) -> bool {
        self.inner
            .lock()
            .map(|mut g| g.prepare_back())
            .unwrap_or(false)
    }

    fn prepare_forward(&self) -> bool {
        self.inner
            .lock()
            .map(|mut g| g.prepare_forward())
            .unwrap_or(false)
    }

    fn prepare_reload(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.prepare_reload();
        }
    }

    fn set_visible_flag(&self, visible: bool) {
        if let Ok(mut g) = self.inner.lock() {
            g.visible = visible;
        }
    }

    fn clear_loading(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.clear_loading();
        }
    }

    fn reset(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.reset();
        }
    }
}

fn is_trackable_url(url: &str) -> bool {
    let trimmed = url.trim();
    !trimmed.is_empty()
        && !trimmed.eq_ignore_ascii_case("about:blank")
        && (trimmed.starts_with("http://") || trimmed.starts_with("https://"))
}

pub(crate) fn is_allowed_embedded_navigation(target: &Url) -> bool {
    matches!(target.scheme(), "http" | "https")
        || target.as_str().eq_ignore_ascii_case("about:blank")
        || target.as_str().eq_ignore_ascii_case("about:srcdoc")
}

/// Normalize a user-entered URL or bare domain for the native embedded webview and enforce
/// `http://` / `https://` schemes.
pub fn normalize_embedded_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty".to_owned());
    }

    let candidate = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        let lower = trimmed.to_ascii_lowercase();
        for scheme in [
            "javascript:",
            "data:",
            "about:",
            "vbscript:",
            "mailto:",
            "blob:",
            "view-source:",
        ] {
            if lower.starts_with(scheme) {
                return Err(format!(
                    "scheme '{scheme}' is not supported in embedded browser"
                ));
            }
        }

        if trimmed.chars().any(char::is_whitespace) {
            return Err("URL cannot contain whitespace".to_owned());
        }

        let authority = trimmed.split(['/', '?', '#']).next().unwrap_or(trimmed);
        if authority.starts_with('[') {
            let lower_auth = authority.to_ascii_lowercase();
            let is_ipv6_loopback = lower_auth == "[::1]"
                || lower_auth.strip_prefix("[::1]:").is_some_and(|port| {
                    !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
                });
            if is_ipv6_loopback {
                format!("http://{trimmed}")
            } else {
                return Err(format!("invalid URL host '{authority}'"));
            }
        } else {
            let (host, maybe_port) = match authority.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (authority, None),
            };
            if let Some(port) = maybe_port
                && (port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()))
            {
                return Err(format!("invalid URL or unsupported scheme: '{trimmed}'"));
            }

            let host_lower = host.to_ascii_lowercase();
            if host_lower == "localhost"
                || host_lower.ends_with(".localhost")
                || host_lower == "127.0.0.1"
                || host_lower == "0.0.0.0"
            {
                format!("http://{trimmed}")
            } else if !host.is_empty()
                && host.contains('.')
                && !host.starts_with('.')
                && !host.ends_with('.')
            {
                format!("https://{trimmed}")
            } else {
                return Err(format!("invalid URL '{trimmed}'"));
            }
        }
    };

    let parsed =
        Url::parse(&candidate).map_err(|err| format!("invalid URL '{candidate}': {err}"))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed),
        other => Err(format!(
            "scheme '{other}:' is not allowed in the embedded browser"
        )),
    }
}

fn clamp_rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    let lx = if x.is_finite() { x.max(0.0) } else { 0.0 };
    let ly = if y.is_finite() { y.max(0.0) } else { 0.0 };
    let lw = if width.is_finite() {
        width.max(1.0)
    } else {
        1.0
    };
    let lh = if height.is_finite() {
        height.max(1.0)
    } else {
        1.0
    };
    Rect {
        position: LogicalPosition::new(lx, ly).into(),
        size: LogicalSize::new(lw, lh).into(),
    }
}

fn browser_profile_dir_from_base(base: &Path) -> PathBuf {
    base.join("browser-profile")
}

fn resolve_browser_profile_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let base_dir = app.path().app_local_data_dir().map_err(|err| {
        format!("failed to resolve app_local_data_dir for embedded browser: {err}")
    })?;
    let profile_dir = browser_profile_dir_from_base(&base_dir);
    std::fs::create_dir_all(&profile_dir).map_err(|err| {
        format!(
            "failed to create embedded browser profile directory '{}': {err}",
            profile_dir.display()
        )
    })?;
    Ok(profile_dir)
}

fn emit_state(app: &AppHandle, state: &EmbeddedBrowserState) {
    let snapshot = state.snapshot();
    if let Err(err) = app.emit_to("main", EMBEDDED_BROWSER_EVENT, snapshot) {
        debug!("failed to emit embedded browser state: {err}");
    }
}

/// Create or navigate the native child `Webview` inside `window` at the specified logical bounds.
#[allow(clippy::too_many_arguments)]
pub async fn open_or_navigate(
    app: AppHandle,
    window: Window,
    state: &EmbeddedBrowserState,
    url: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<EmbeddedBrowserEventDto, String> {
    let parsed_url = normalize_embedded_url(&url)?;
    let _guard = state.lifecycle_lock.lock().await;
    let rect = clamp_rect(x, y, width, height);

    if let Some(webview) = app.get_webview(EMBEDDED_BROWSER_LABEL) {
        webview
            .set_bounds(rect)
            .map_err(|err| format!("failed to position embedded browser: {err}"))?;
        webview
            .show()
            .map_err(|err| format!("failed to show embedded browser: {err}"))?;
        state.record_explicit_navigate(parsed_url.as_str());
        emit_state(&app, state);
        if let Err(err) = webview.navigate(parsed_url) {
            state.clear_loading();
            emit_state(&app, state);
            return Err(format!("failed to navigate embedded browser: {err}"));
        }
        return Ok(state.snapshot());
    }

    let profile_dir = resolve_browser_profile_dir(&app)?;
    let load_app = app.clone();
    let load_state = state.clone();
    let title_app = app.clone();
    let title_state = state.clone();
    let new_win_app = app.clone();
    let new_win_state = state.clone();

    // Keep zero custom initialization_scripts and zero user_agent overrides on the child webview
    // so WebView2 sends its native Edge/Chromium User-Agent and Sec-CH-UA client hints untouched.
    let builder = WebviewBuilder::new(
        EMBEDDED_BROWSER_LABEL,
        WebviewUrl::External(parsed_url.clone()),
    )
    .data_directory(profile_dir)
    .incognito(false)
    .on_navigation(is_allowed_embedded_navigation)
    .on_page_load(move |_webview, payload| {
        let loaded_url = payload.url().as_str();
        match payload.event() {
            PageLoadEvent::Started => load_state.on_page_load_started(loaded_url),
            PageLoadEvent::Finished => load_state.on_page_load_finished(loaded_url),
        }
        emit_state(&load_app, &load_state);
    })
    .on_document_title_changed(move |webview, title| {
        let cur_url = webview.url().ok().map(|u| u.to_string());
        title_state.on_title_changed(title, cur_url.as_deref());
        emit_state(&title_app, &title_state);
    })
    .on_new_window(move |target_url, _features| {
        if matches!(target_url.scheme(), "http" | "https") {
            let app_handle = new_win_app.clone();
            let state_handle = new_win_state.clone();
            tauri::async_runtime::spawn(async move {
                if let Some(wv) = app_handle.get_webview(EMBEDDED_BROWSER_LABEL) {
                    state_handle.record_explicit_navigate(target_url.as_str());
                    emit_state(&app_handle, &state_handle);
                    let _ = wv.navigate(target_url);
                }
            });
        }
        NewWindowResponse::Deny
    });

    let lx = if x.is_finite() { x.max(0.0) } else { 0.0 };
    let ly = if y.is_finite() { y.max(0.0) } else { 0.0 };
    let lw = if width.is_finite() {
        width.max(1.0)
    } else {
        1.0
    };
    let lh = if height.is_finite() {
        height.max(1.0)
    } else {
        1.0
    };

    state.record_initial_open(parsed_url.as_str());

    let add_res = tauri::async_runtime::spawn_blocking(move || {
        window.add_child(
            builder,
            LogicalPosition::new(lx, ly),
            LogicalSize::new(lw, lh),
        )
    })
    .await
    .map_err(|err| format!("failed to join child webview task: {err}"))?;

    if let Err(err) = add_res {
        state.reset();
        emit_state(&app, state);
        return Err(format!("failed to create embedded browser webview: {err}"));
    }

    emit_state(&app, state);
    Ok(state.snapshot())
}

/// Update the logical position and size of the embedded child webview.
pub fn set_bounds(app: &AppHandle, x: f64, y: f64, width: f64, height: f64) -> Result<(), String> {
    let Some(webview) = app.get_webview(EMBEDDED_BROWSER_LABEL) else {
        return Ok(());
    };
    webview
        .set_bounds(clamp_rect(x, y, width, height))
        .map_err(|err| format!("failed to update embedded browser bounds: {err}"))
}

/// Show or hide the embedded child webview.
pub fn set_visible(
    app: &AppHandle,
    state: &EmbeddedBrowserState,
    visible: bool,
) -> Result<(), String> {
    state.set_visible_flag(visible);
    let Some(webview) = app.get_webview(EMBEDDED_BROWSER_LABEL) else {
        return Ok(());
    };
    if visible {
        webview
            .show()
            .map_err(|err| format!("failed to show embedded browser: {err}"))
    } else {
        webview
            .hide()
            .map_err(|err| format!("failed to hide embedded browser: {err}"))
    }
}

/// Perform `"back"`, `"forward"`, or `"reload"` navigation on the embedded child webview.
pub fn navigate_action(
    app: &AppHandle,
    state: &EmbeddedBrowserState,
    action: &str,
) -> Result<(), String> {
    let Some(webview) = app.get_webview(EMBEDDED_BROWSER_LABEL) else {
        return Ok(());
    };
    match action {
        "back" => {
            if state.prepare_back() {
                emit_state(app, state);
                webview
                    .eval("window.history.back()")
                    .map_err(|err| format!("failed to navigate back: {err}"))?;
            }
            Ok(())
        }
        "forward" => {
            if state.prepare_forward() {
                emit_state(app, state);
                webview
                    .eval("window.history.forward()")
                    .map_err(|err| format!("failed to navigate forward: {err}"))?;
            }
            Ok(())
        }
        "reload" => {
            state.prepare_reload();
            emit_state(app, state);
            webview
                .reload()
                .map_err(|err| format!("failed to reload embedded browser: {err}"))
        }
        other => Err(format!("unsupported embedded browser nav action '{other}'")),
    }
}

/// Close and destroy the embedded child webview if it exists.
pub fn close(app: &AppHandle, state: &EmbeddedBrowserState) -> Result<(), String> {
    state.reset();
    if let Some(webview) = app.get_webview(EMBEDDED_BROWSER_LABEL) {
        webview
            .close()
            .map_err(|err| format!("failed to close embedded browser: {err}"))?;
    }
    emit_state(app, state);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_embedded_urls_and_blocks_unsafe_schemes() {
        assert_eq!(
            normalize_embedded_url("google.com")
                .expect("google.com")
                .as_str(),
            "https://google.com/"
        );
        assert_eq!(
            normalize_embedded_url("localhost:5173")
                .expect("localhost")
                .as_str(),
            "http://localhost:5173/"
        );
        assert_eq!(
            normalize_embedded_url("127.0.0.1:8080/api")
                .expect("127.0.0.1")
                .as_str(),
            "http://127.0.0.1:8080/api"
        );
        assert_eq!(
            normalize_embedded_url("[::1]:5173")
                .expect("ipv6 loopback")
                .as_str(),
            "http://[::1]:5173/"
        );
        assert!(normalize_embedded_url("javascript:alert(1)").is_err());
        assert!(normalize_embedded_url("file:///etc/passwd").is_err());
        assert!(normalize_embedded_url("about:blank").is_err());
        assert!(normalize_embedded_url("").is_err());
    }

    #[test]
    fn nav_history_tracks_redirects_links_and_back_forward_without_blank() {
        let mut hist = EmbeddedNavInner::default();
        hist.record_initial_open("https://google.com/");
        hist.on_page_load_started("https://google.com/");
        hist.on_page_load_finished("https://www.google.com/");

        let snap1 = hist.snapshot();
        assert!(snap1.active);
        assert!(!snap1.loading);
        assert_eq!(snap1.url, "https://www.google.com/");
        assert!(!snap1.can_go_back);
        assert!(!snap1.can_go_forward);

        // User clicks a link on the page
        hist.on_page_load_started("https://www.google.com/search?q=axvel");
        hist.on_page_load_finished("https://www.google.com/search?q=axvel");
        let snap2 = hist.snapshot();
        assert!(snap2.can_go_back);
        assert!(!snap2.can_go_forward);

        // Navigate back
        assert!(hist.prepare_back());
        hist.on_page_load_started("https://www.google.com/");
        hist.on_page_load_finished("https://www.google.com/");
        let snap3 = hist.snapshot();
        assert!(!snap3.can_go_back);
        assert!(snap3.can_go_forward);
        assert!(!hist.prepare_back());

        // Navigate forward
        assert!(hist.prepare_forward());
        hist.on_page_load_started("https://www.google.com/search?q=axvel");
        hist.on_page_load_finished("https://www.google.com/search?q=axvel");
        let snap4 = hist.snapshot();
        assert!(snap4.can_go_back);
        assert!(!snap4.can_go_forward);

        hist.reset();
        let snap5 = hist.snapshot();
        assert!(!snap5.active);
        assert_eq!(snap5.url, "");
    }

    #[test]
    fn browser_profile_dir_appends_browser_profile_subdir() {
        assert_eq!(
            browser_profile_dir_from_base(Path::new("axvel-data")),
            PathBuf::from("axvel-data").join("browser-profile")
        );
    }

    #[test]
    fn on_navigation_allows_http_https_and_blocks_dangerous_schemes() {
        for allowed in [
            "https://www.google.com/sorry/index?continue=https://www.google.com/",
            "http://localhost:3000/",
            "about:blank",
            "about:srcdoc",
        ] {
            let url = Url::parse(allowed).expect("valid url");
            assert!(
                is_allowed_embedded_navigation(&url),
                "expected allowed: {allowed}"
            );
        }

        for blocked in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "chrome://settings",
            "data:text/html,hi",
        ] {
            let url = Url::parse(blocked).expect("valid url");
            assert!(
                !is_allowed_embedded_navigation(&url),
                "expected blocked: {blocked}"
            );
        }
    }

    #[test]
    fn nav_history_replaces_in_flight_redirects_without_corrupting_back_stack() {
        let mut hist = EmbeddedNavInner::default();
        hist.record_initial_open("https://google.com/");
        hist.on_page_load_started("https://google.com/");
        hist.on_page_load_started("https://www.google.com/");
        hist.on_page_load_finished("https://www.google.com/");

        let snap = hist.snapshot();
        assert!(snap.active);
        assert!(!snap.loading);
        assert_eq!(snap.url, "https://www.google.com/");
        assert!(!snap.can_go_back);
        assert!(!snap.can_go_forward);
    }

    #[test]
    fn capabilities_do_not_grant_ipc_to_embedded_browser() {
        let cap_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
        let entries = std::fs::read_dir(&cap_dir).expect("read capabilities directory");
        let mut saw_main = false;
        let mut json_count = 0_usize;

        for entry in entries {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            json_count += 1;
            let raw = std::fs::read_to_string(&path).expect("read capability json");
            let doc: serde_json::Value = serde_json::from_str(&raw).expect("parse capability json");

            let windows = doc
                .get("windows")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            assert!(
                windows.is_empty(),
                "capability {} must use `webviews` instead of `windows` so child webviews do not inherit IPC",
                path.display()
            );

            let webviews = doc
                .get("webviews")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for wv in &webviews {
                let label = wv.as_str().unwrap_or("");
                assert_ne!(
                    label,
                    "*",
                    "capability {} must not grant IPC to `*`",
                    path.display()
                );
                assert_ne!(
                    label,
                    EMBEDDED_BROWSER_LABEL,
                    "capability {} must not grant IPC to {EMBEDDED_BROWSER_LABEL}",
                    path.display()
                );
                if label == "main" {
                    saw_main = true;
                }
            }
        }

        assert!(json_count > 0, "expected at least one capability JSON file");
        assert!(
            saw_main,
            "expected at least one capability targeting `main` webview"
        );
    }
}
