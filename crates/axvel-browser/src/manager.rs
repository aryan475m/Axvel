//! Session-scoped headless CDP browser lifecycle, DOM snapshots, actions,
//! screenshots, and console/network event telemetry.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use axvel_core::config::BrowserConfig;
use axvel_core::{BlobStore, EventBus, Store};
use axvel_exec::{ProcessGuard, ProcessGuardConfig};
use axvel_protocol::events::{
    BrowserConsoleEntryData, BrowserNetworkEntryData, BrowserUpdatedData, EventTopic,
};
use axvel_protocol::ids::SessionId;
use axvel_protocol::methods::{
    BrowserActionKind, BrowserActionParams, BrowserActionResult, BrowserConsoleEntryDto,
    BrowserNetworkEntryDto, BrowserPageInfoDto, BrowserScreenshotResult, BrowserSnapshotResult,
    BrowserStatusResult, BrowserViewportDto,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use chromiumoxide::browser::{Browser, BrowserConfig as CdpBrowserConfig};
use chromiumoxide::cdp::browser_protocol::network::{
    EnableParams as NetworkEnableParams, EventLoadingFailed, EventRequestWillBeSent,
    EventResponseReceived, SetUserAgentOverrideParams,
};
use chromiumoxide::cdp::browser_protocol::page::{
    CaptureScreenshotFormat, GetNavigationHistoryParams, NavigateToHistoryEntryParams,
};
use chromiumoxide::cdp::js_protocol::runtime::{
    ConsoleApiCalledType, EventConsoleApiCalled, EventExceptionThrown, RemoteObject,
};
use chromiumoxide::handler::viewport::Viewport;
use chromiumoxide::page::{Page, ScreenshotParams};
use chrono::Utc;
use futures_util::StreamExt;
use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::discovery::discover_browser;
use crate::error::BrowserError;
use crate::policy::{normalize_url, validate_allowed_scheme};
use crate::snapshot::{DOM_SNAPSHOT_JS, parse_png_dimensions};
use crate::telemetry::PageTelemetry;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct HistoryNavState {
    can_go_back: bool,
    can_go_forward: bool,
    back_entry_id: Option<i64>,
    forward_entry_id: Option<i64>,
}

fn is_blank_history_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:blank")
}

/// Curated Chromium launch flags replacing `chromiumoxide`'s `DEFAULT_ARGS` so
/// `--enable-automation` is omitted and `--disable-blink-features=AutomationControlled`
/// is always passed. Keys MUST NOT include leading `--` because `ArgsBuilder` prepends it.
const CDP_SAFE_ARGS: &[(&str, &[&str])] = &[
    ("disable-background-networking", &[]),
    (
        "enable-features",
        &["NetworkService", "NetworkServiceInProcess"],
    ),
    ("disable-background-timer-throttling", &[]),
    ("disable-backgrounding-occluded-windows", &[]),
    ("disable-breakpad", &[]),
    ("disable-client-side-phishing-detection", &[]),
    ("disable-component-extensions-with-background-pages", &[]),
    ("disable-default-apps", &[]),
    ("disable-dev-shm-usage", &[]),
    ("disable-features", &["TranslateUI"]),
    ("disable-hang-monitor", &[]),
    ("disable-ipc-flooding-protection", &[]),
    ("disable-popup-blocking", &[]),
    ("disable-prompt-on-repost", &[]),
    ("disable-renderer-backgrounding", &[]),
    ("disable-sync", &[]),
    ("force-color-profile", &["srgb"]),
    ("metrics-recording-only", &[]),
    ("no-first-run", &[]),
    ("password-store", &["basic"]),
    ("use-mock-keychain", &[]),
    ("enable-blink-features", &["IdleDetection"]),
    ("disable-blink-features", &["AutomationControlled"]),
    ("lang", &["en_US"]),
];

/// Maximum time allowed for a browser process to launch and expose its CDP endpoint.
const MAX_BROWSER_LAUNCH_TIMEOUT: Duration = Duration::from_secs(20);

/// Additional Chromium flags required on Linux when unprivileged user namespaces
/// are restricted (e.g., Ubuntu 24.04 AppArmor, CI runners, or running as root).
/// Keys MUST NOT include leading `--` because `ArgsBuilder` prepends it.
#[cfg(any(target_os = "linux", test))]
const LINUX_NO_SANDBOX_ARGS: &[&str] = &[
    "no-sandbox",
    "disable-setuid-sandbox",
    "disable-dev-shm-usage",
    "disable-gpu",
];

#[cfg(any(target_os = "linux", test))]
fn parse_effective_uid_from_proc_status(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|rest| rest.split_whitespace().nth(1))
        .and_then(|uid| uid.parse::<u32>().ok())
}

#[cfg(any(target_os = "linux", test))]
fn needs_no_sandbox_from(
    ci_set: bool,
    env_override: Option<&str>,
    is_root: bool,
    apparmor_restrict_userns: Option<&str>,
) -> bool {
    ci_set
        || env_override == Some("1")
        || is_root
        || apparmor_restrict_userns.is_some_and(|v| v.trim() == "1")
}

#[cfg(target_os = "linux")]
fn needs_no_sandbox() -> bool {
    let ci_set = std::env::var("CI").is_ok();
    let env_override = std::env::var("AXVEL_BROWSER_NO_SANDBOX").ok();
    let is_root = fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| parse_effective_uid_from_proc_status(&status))
        == Some(0);
    let apparmor_restrict_userns =
        fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns").ok();

    needs_no_sandbox_from(
        ci_set,
        env_override.as_deref(),
        is_root,
        apparmor_restrict_userns.as_deref(),
    )
}

#[cfg(any(target_os = "linux", test))]
fn cdp_effective_launch_args_for(no_sandbox: bool) -> Vec<String> {
    let mut out = vec![
        "--headless=new".to_owned(),
        "--hide-scrollbars".to_owned(),
        "--mute-audio".to_owned(),
    ];
    for (key, values) in CDP_SAFE_ARGS {
        if values.is_empty() {
            out.push(format!("--{key}"));
        } else {
            out.push(format!("--{key}={}", values.join(",")));
        }
    }
    if no_sandbox {
        for flag in LINUX_NO_SANDBOX_ARGS {
            let cli_flag = format!("--{flag}");
            if !out.iter().any(|existing| existing == &cli_flag) {
                out.push(cli_flag);
            }
        }
    }
    out
}

/// Return the effective CLI launch arguments used for headless CDP sessions.
#[must_use]
pub fn cdp_effective_launch_args() -> Vec<String> {
    #[cfg(target_os = "linux")]
    {
        cdp_effective_launch_args_for(needs_no_sandbox())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut out = vec![
            "--headless=new".to_owned(),
            "--hide-scrollbars".to_owned(),
            "--mute-audio".to_owned(),
        ];
        for (key, values) in CDP_SAFE_ARGS {
            if values.is_empty() {
                out.push(format!("--{key}"));
            } else {
                out.push(format!("--{key}={}", values.join(",")));
            }
        }
        out
    }
}

/// Strip `HeadlessChrome` / `HeadlessEdg` markers from a User-Agent string if present.
#[must_use]
pub fn sanitize_headless_user_agent(ua: &str) -> Option<String> {
    if ua.contains("HeadlessChrome") || ua.contains("HeadlessEdg") {
        Some(
            ua.replace("HeadlessChrome", "Chrome")
                .replace("HeadlessEdg", "Edg"),
        )
    } else {
        None
    }
}

fn compute_history_nav(current_index: i64, entries: &[(i64, &str)]) -> HistoryNavState {
    let Ok(cur) = usize::try_from(current_index) else {
        return HistoryNavState::default();
    };
    if cur >= entries.len() {
        return HistoryNavState::default();
    }

    let back_entry_id = entries[..cur]
        .iter()
        .rev()
        .find(|(_, url)| !is_blank_history_url(url))
        .map(|(id, _)| *id);
    let forward_entry_id = entries
        .get(cur + 1..)
        .into_iter()
        .flatten()
        .find(|(_, url)| !is_blank_history_url(url))
        .map(|(id, _)| *id);

    HistoryNavState {
        can_go_back: back_entry_id.is_some(),
        can_go_forward: forward_entry_id.is_some(),
        back_entry_id,
        forward_entry_id,
    }
}

/// Manages isolated headless Chromium/Edge sessions keyed by Axvel [`SessionId`].
pub struct BrowserManager {
    config: BrowserConfig,
    blobs: BlobStore,
    store: Option<Store>,
    event_bus: Option<EventBus>,
    sessions: Arc<AsyncMutex<HashMap<SessionId, Arc<BrowserSession>>>>,
}

struct BrowserSession {
    session_id: SessionId,
    browser: AsyncMutex<Option<Browser>>,
    page: Page,
    viewport: StdMutex<BrowserViewportDto>,
    telemetry: Arc<StdMutex<PageTelemetry>>,
    tasks: StdMutex<Vec<JoinHandle<()>>>,
    process_guard: StdMutex<Option<ProcessGuard>>,
    profile_dir: StdMutex<Option<PathBuf>>,
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        if let Ok(mut tasks) = self.tasks.lock() {
            for handle in tasks.drain(..) {
                handle.abort();
            }
        }
        if let Ok(mut guard) = self.process_guard.lock()
            && let Some(mut pg) = guard.take()
        {
            pg.terminate();
        }
        if let Ok(mut dir) = self.profile_dir.lock()
            && let Some(path) = dir.take()
        {
            remove_dir_best_effort(&path);
        }
    }
}

impl BrowserManager {
    /// Construct a new [`BrowserManager`] backed by `config` and `blobs`.
    #[must_use]
    pub fn new(
        config: BrowserConfig,
        blobs: BlobStore,
        store: Option<Store>,
        event_bus: Option<EventBus>,
    ) -> Self {
        Self {
            config,
            blobs,
            store,
            event_bus,
            sessions: Arc::new(AsyncMutex::new(HashMap::new())),
        }
    }

    /// Borrow active browser configuration.
    #[must_use]
    pub fn config(&self) -> &BrowserConfig {
        &self.config
    }

    /// Number of currently active browser sessions.
    pub async fn active_session_count(&self) -> usize {
        self.sessions.lock().await.len()
    }

    /// Open a browser session for `session_id` (or reuse an existing active one)
    /// and optionally navigate to `url`.
    pub async fn open(
        &self,
        session_id: &SessionId,
        url: Option<&str>,
        viewport: Option<BrowserViewportDto>,
    ) -> Result<BrowserPageInfoDto, BrowserError> {
        let normalized_url = url.map(normalize_url);
        if let Some(ref target_url) = normalized_url {
            validate_allowed_scheme(target_url, self.config.allow_file_urls)?;
        }

        if let Some(existing) = self.sessions.lock().await.get(session_id).cloned() {
            if let Some(ref target_url) = normalized_url {
                self.navigate_session(&existing, target_url, None).await?;
            }
            let info = self.page_info(&existing).await?;
            self.emit_updated(session_id, &existing, Some(&info)).await;
            return Ok(info);
        }

        let discovered = discover_browser(self.config.executable_path.as_deref())?;
        let vp = viewport.unwrap_or(BrowserViewportDto {
            width: self.config.default_viewport_width.max(320),
            height: self.config.default_viewport_height.max(240),
        });

        let temp_dir = tempfile::Builder::new()
            .prefix("axvel-browser-")
            .tempdir()?;
        let profile_dir = temp_dir.keep();

        let timeout = Duration::from_millis(self.config.timeout_ms.max(5_000));
        let launch_timeout = timeout.min(MAX_BROWSER_LAUNCH_TIMEOUT);
        let mut cdp_builder = CdpBrowserConfig::builder()
            .disable_default_args()
            .chrome_executable(&discovered.path)
            .user_data_dir(&profile_dir)
            .new_headless_mode()
            .window_size(vp.width, vp.height)
            .viewport(Some(Viewport {
                width: vp.width,
                height: vp.height,
                device_scale_factor: None,
                emulating_mobile: false,
                is_landscape: false,
                has_touch: false,
            }))
            .port(0)
            .launch_timeout(Duration::from_secs(20))
            .request_timeout(timeout);
        for (key, values) in CDP_SAFE_ARGS {
            if values.is_empty() {
                cdp_builder = cdp_builder.arg(*key);
            } else {
                cdp_builder = cdp_builder.arg((*key, *values));
            }
        }
        #[cfg(target_os = "linux")]
        if needs_no_sandbox() {
            cdp_builder = cdp_builder.no_sandbox();
            for flag in LINUX_NO_SANDBOX_ARGS {
                if *flag != "no-sandbox" && !CDP_SAFE_ARGS.iter().any(|(k, _)| *k == *flag) {
                    cdp_builder = cdp_builder.arg(*flag);
                }
            }
        }
        let cdp_cfg = cdp_builder.build().map_err(|err| {
            remove_dir_best_effort(&profile_dir);
            BrowserError::LaunchFailed(err)
        })?;

        let launch_res = tokio::time::timeout(launch_timeout, Browser::launch(cdp_cfg)).await;
        let (mut browser, mut handler) = match launch_res {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => {
                remove_dir_best_effort(&profile_dir);
                return Err(BrowserError::LaunchFailed(err.to_string()));
            }
            Err(_) => {
                remove_dir_best_effort(&profile_dir);
                return Err(BrowserError::Timeout(format!(
                    "launching headless browser timed out after {}s (browser failed to expose CDP)",
                    launch_timeout.as_secs()
                )));
            }
        };

        let process_guard = browser.get_mut_child().and_then(|child| {
            let pid = child.as_mut_inner().id()?;
            match ProcessGuard::attach_pid(pid, ProcessGuardConfig::default()) {
                Ok(pg) => Some(pg),
                Err(err) => {
                    warn!("failed to attach ProcessGuard to browser pid {pid}: {err}");
                    None
                }
            }
        });

        let handler_task = tokio::spawn(async move {
            while let Some(ev) = handler.next().await {
                if let Err(err) = ev {
                    debug!("cdp handler event error: {err}");
                }
            }
        });

        let page_res = tokio::time::timeout(timeout, browser.new_page("about:blank")).await;
        let page = match page_res {
            Ok(Ok(p)) => p,
            Ok(Err(err)) => {
                handler_task.abort();
                cleanup_failed_launch(&mut browser, process_guard, &profile_dir).await;
                return Err(BrowserError::Cdp(format!("create initial page: {err}")));
            }
            Err(_) => {
                handler_task.abort();
                cleanup_failed_launch(&mut browser, process_guard, &profile_dir).await;
                return Err(BrowserError::Timeout(
                    "creating initial browser page".to_owned(),
                ));
            }
        };

        if let Ok(ua) = browser.user_agent().await
            && let Some(clean_ua) = sanitize_headless_user_agent(&ua)
        {
            let _ = page
                .set_user_agent(SetUserAgentOverrideParams::new(clean_ua))
                .await;
        }
        if let Err(err) = page.enable_runtime().await {
            debug!("failed to enable CDP Runtime domain: {err}");
        }
        if let Err(err) = page.execute(NetworkEnableParams::default()).await {
            debug!("failed to enable CDP Network domain: {err}");
        }

        let telemetry = Arc::new(StdMutex::new(PageTelemetry::new(
            self.config.max_console_entries,
            self.config.max_network_entries,
        )));

        let mut tasks = vec![handler_task];
        self.spawn_telemetry_listeners(session_id, &page, &telemetry, &mut tasks)
            .await;

        let session = Arc::new(BrowserSession {
            session_id: session_id.clone(),
            browser: AsyncMutex::new(Some(browser)),
            page,
            viewport: StdMutex::new(vp),
            telemetry,
            tasks: StdMutex::new(tasks),
            process_guard: StdMutex::new(process_guard),
            profile_dir: StdMutex::new(Some(profile_dir)),
        });

        if let Some(ref target_url) = normalized_url
            && !target_url.eq_ignore_ascii_case("about:blank")
            && let Err(err) = self.navigate_session(&session, target_url, None).await
        {
            session.teardown().await;
            return Err(err);
        }

        {
            let mut guard = self.sessions.lock().await;
            guard.insert(session_id.clone(), Arc::clone(&session));
        }

        let info = self.page_info(&session).await?;
        self.emit_updated(session_id, &session, Some(&info)).await;
        Ok(info)
    }

    /// Open a browser session if inactive, or navigate the existing session to `url`.
    pub async fn open_or_navigate(
        &self,
        session_id: &SessionId,
        url: &str,
        wait_until: Option<&str>,
    ) -> Result<BrowserPageInfoDto, BrowserError> {
        let normalized = normalize_url(url);
        validate_allowed_scheme(&normalized, self.config.allow_file_urls)?;
        if let Some(session) = self.sessions.lock().await.get(session_id).cloned() {
            self.navigate_session(&session, &normalized, wait_until)
                .await?;
            let info = self.page_info(&session).await?;
            self.emit_updated(session_id, &session, Some(&info)).await;
            Ok(info)
        } else {
            let info = self.open(session_id, Some(&normalized), None).await?;
            if let Some(wait) = wait_until
                && let Some(session) = self.sessions.lock().await.get(session_id).cloned()
            {
                wait_for_ready_state(&session.page, wait, self.timeout()).await;
            }
            Ok(info)
        }
    }

    /// Navigate an already-open session to `url`.
    pub async fn navigate(
        &self,
        session_id: &SessionId,
        url: &str,
        wait_until: Option<&str>,
    ) -> Result<BrowserPageInfoDto, BrowserError> {
        let normalized = normalize_url(url);
        validate_allowed_scheme(&normalized, self.config.allow_file_urls)?;
        let session = self.require_session(session_id).await?;
        self.navigate_session(&session, &normalized, wait_until)
            .await?;
        let info = self.page_info(&session).await?;
        self.emit_updated(session_id, &session, Some(&info)).await;
        Ok(info)
    }

    /// Reload the active page in `session_id`.
    pub async fn reload(&self, session_id: &SessionId) -> Result<BrowserPageInfoDto, BrowserError> {
        let session = self.require_session(session_id).await?;
        self.with_timeout("reload page", session.page.reload())
            .await?
            .map_err(|e| BrowserError::Cdp(format!("reload failed: {e}")))?;
        wait_for_ready_state(&session.page, "load", self.timeout()).await;
        let info = self.page_info(&session).await?;
        self.emit_updated(session_id, &session, Some(&info)).await;
        Ok(info)
    }

    /// Navigate backward in the session's browser history.
    pub async fn back(&self, session_id: &SessionId) -> Result<BrowserPageInfoDto, BrowserError> {
        self.navigate_history_offset(session_id, -1).await
    }

    /// Navigate forward in the session's browser history.
    pub async fn forward(
        &self,
        session_id: &SessionId,
    ) -> Result<BrowserPageInfoDto, BrowserError> {
        self.navigate_history_offset(session_id, 1).await
    }

    async fn navigate_history_offset(
        &self,
        session_id: &SessionId,
        delta: isize,
    ) -> Result<BrowserPageInfoDto, BrowserError> {
        let session = self.require_session(session_id).await?;
        let history = self
            .with_timeout(
                "get navigation history",
                session.page.execute(GetNavigationHistoryParams::default()),
            )
            .await?
            .map_err(|e| BrowserError::Cdp(format!("navigation history failed: {e}")))?;

        let pairs: Vec<(i64, &str)> = history
            .result
            .entries
            .iter()
            .map(|e| (e.id, e.url.as_str()))
            .collect();
        let nav = compute_history_nav(history.result.current_index, &pairs);
        let target_id = if delta < 0 {
            nav.back_entry_id
        } else if delta > 0 {
            nav.forward_entry_id
        } else {
            None
        };

        if let Some(entry_id) = target_id {
            self.with_timeout(
                "navigate history entry",
                session
                    .page
                    .execute(NavigateToHistoryEntryParams::new(entry_id)),
            )
            .await?
            .map_err(|e| BrowserError::Cdp(format!("history navigation failed: {e}")))?;
            wait_for_ready_state(&session.page, "load", self.timeout()).await;
        }

        let info = self.page_info(&session).await?;
        self.emit_updated(session_id, &session, Some(&info)).await;
        Ok(info)
    }

    /// Click an element matching CSS `selector`.
    pub async fn click(
        &self,
        session_id: &SessionId,
        selector: &str,
    ) -> Result<BrowserPageInfoDto, BrowserError> {
        let trimmed = selector.trim();
        if trimmed.is_empty() {
            return Err(BrowserError::InvalidInput(
                "selector cannot be empty".to_owned(),
            ));
        }
        let session = self.require_session(session_id).await?;
        let element = self
            .with_timeout(
                &format!("find element '{trimmed}'"),
                session.page.find_element(trimmed),
            )
            .await?
            .map_err(|e| BrowserError::Cdp(format!("element '{trimmed}' not found: {e}")))?;

        let _ = element.scroll_into_view().await;
        self.with_timeout(&format!("click '{trimmed}'"), element.click())
            .await?
            .map_err(|e| BrowserError::Cdp(format!("click '{trimmed}' failed: {e}")))?;

        tokio::time::sleep(Duration::from_millis(50)).await;
        let info = self.page_info(&session).await?;
        self.emit_updated(session_id, &session, Some(&info)).await;
        Ok(info)
    }

    /// Focus an element matching `selector`, type `text`, and optionally press Enter.
    pub async fn type_text(
        &self,
        session_id: &SessionId,
        selector: &str,
        text: &str,
        submit: bool,
    ) -> Result<BrowserPageInfoDto, BrowserError> {
        let trimmed = selector.trim();
        if trimmed.is_empty() {
            return Err(BrowserError::InvalidInput(
                "selector cannot be empty".to_owned(),
            ));
        }
        let session = self.require_session(session_id).await?;
        let element = self
            .with_timeout(
                &format!("find element '{trimmed}'"),
                session.page.find_element(trimmed),
            )
            .await?
            .map_err(|e| BrowserError::Cdp(format!("element '{trimmed}' not found: {e}")))?;

        let _ = element.scroll_into_view().await;
        self.with_timeout(&format!("focus/click '{trimmed}'"), element.click())
            .await?
            .map_err(|e| BrowserError::Cdp(format!("click '{trimmed}' failed: {e}")))?;

        self.with_timeout(&format!("type into '{trimmed}'"), element.type_str(text))
            .await?
            .map_err(|e| BrowserError::Cdp(format!("type into '{trimmed}' failed: {e}")))?;

        if submit {
            self.with_timeout("press Enter", element.press_key("Enter"))
                .await?
                .map_err(|e| BrowserError::Cdp(format!("press Enter failed: {e}")))?;
        }

        tokio::time::sleep(Duration::from_millis(50)).await;
        let info = self.page_info(&session).await?;
        self.emit_updated(session_id, &session, Some(&info)).await;
        Ok(info)
    }

    /// Evaluate a JavaScript expression or function in the active page.
    pub async fn evaluate_js(
        &self,
        session_id: &SessionId,
        script: &str,
    ) -> Result<Value, BrowserError> {
        let trimmed = script.trim();
        if trimmed.is_empty() {
            return Err(BrowserError::InvalidInput(
                "script cannot be empty".to_owned(),
            ));
        }
        let session = self.require_session(session_id).await?;
        let eval_res = self
            .with_timeout("evaluate JavaScript", session.page.evaluate(trimmed))
            .await?
            .map_err(|e| BrowserError::Cdp(format!("evaluate_js failed: {e}")))?;

        if let Some(val) = eval_res.value() {
            Ok(val.clone())
        } else if let Some(ref desc) = eval_res.object().description {
            Ok(Value::String(desc.clone()))
        } else {
            Ok(Value::Null)
        }
    }

    /// Execute a `browser.action` RPC payload against `session_id`.
    pub async fn execute_action(
        &self,
        params: &BrowserActionParams,
    ) -> Result<BrowserActionResult, BrowserError> {
        match params.action {
            BrowserActionKind::Click => {
                let selector = params.selector.as_deref().ok_or_else(|| {
                    BrowserError::InvalidInput(
                        "`selector` is required for `click` action".to_owned(),
                    )
                })?;
                let page = self.click(&params.session_id, selector).await?;
                Ok(BrowserActionResult { page, result: None })
            }
            BrowserActionKind::Type => {
                let selector = params.selector.as_deref().ok_or_else(|| {
                    BrowserError::InvalidInput(
                        "`selector` is required for `type` action".to_owned(),
                    )
                })?;
                let text = params.text.as_deref().ok_or_else(|| {
                    BrowserError::InvalidInput("`text` is required for `type` action".to_owned())
                })?;
                let page = self
                    .type_text(
                        &params.session_id,
                        selector,
                        text,
                        params.submit.unwrap_or(false),
                    )
                    .await?;
                Ok(BrowserActionResult { page, result: None })
            }
            BrowserActionKind::Eval => {
                let script = params.script.as_deref().ok_or_else(|| {
                    BrowserError::InvalidInput("`script` is required for `eval` action".to_owned())
                })?;
                let val = self.evaluate_js(&params.session_id, script).await?;
                let session = self.require_session(&params.session_id).await?;
                let page = self.page_info(&session).await?;
                Ok(BrowserActionResult {
                    page,
                    result: Some(val),
                })
            }
            BrowserActionKind::Reload => {
                let page = self.reload(&params.session_id).await?;
                Ok(BrowserActionResult { page, result: None })
            }
            BrowserActionKind::Back => {
                let page = self.back(&params.session_id).await?;
                Ok(BrowserActionResult { page, result: None })
            }
            BrowserActionKind::Forward => {
                let page = self.forward(&params.session_id).await?;
                Ok(BrowserActionResult { page, result: None })
            }
        }
    }

    /// Capture a compact, token-efficient structural DOM snapshot of the active page.
    pub async fn dom_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<BrowserSnapshotResult, BrowserError> {
        let session = self.require_session(session_id).await?;
        let eval_res = self
            .with_timeout("DOM snapshot", session.page.evaluate(DOM_SNAPSHOT_JS))
            .await?
            .map_err(|e| BrowserError::Cdp(format!("dom_snapshot failed: {e}")))?;

        let snapshot: BrowserSnapshotResult = eval_res
            .into_value()
            .map_err(|e| BrowserError::Cdp(format!("invalid dom_snapshot payload: {e}")))?;
        Ok(snapshot)
    }

    /// Capture a PNG screenshot, persist it to `axvel-core`'s [`BlobStore`], and return
    /// blob metadata + base64 preview.
    pub async fn screenshot(
        &self,
        session_id: &SessionId,
        full_page: bool,
    ) -> Result<BrowserScreenshotResult, BrowserError> {
        let session = self.require_session(session_id).await?;
        let params = ScreenshotParams::builder()
            .format(CaptureScreenshotFormat::Png)
            .full_page(full_page)
            .build();
        let bytes = self
            .with_timeout("capture screenshot", session.page.screenshot(params))
            .await?
            .map_err(|e| BrowserError::Cdp(format!("screenshot failed: {e}")))?;

        let entry = self.blobs.put_bytes(&bytes, "image/png")?;
        if let Some(ref store) = self.store {
            store
                .record_blob(&entry.hash, entry.bytes, &entry.mime)
                .await?;
        }

        let vp = session.viewport.lock().map(|g| *g).unwrap_or_default();
        let (width, height) = parse_png_dimensions(&bytes).unwrap_or((vp.width, vp.height));
        let data_base64 = BASE64_STANDARD.encode(&bytes);

        Ok(BrowserScreenshotResult {
            blob_hash: entry.hash,
            mime: "image/png".to_owned(),
            width,
            height,
            data_base64,
        })
    }

    /// Return recent console log / exception entries for `session_id`.
    pub async fn console(
        &self,
        session_id: &SessionId,
        limit: Option<usize>,
    ) -> Result<Vec<BrowserConsoleEntryDto>, BrowserError> {
        let session = self.require_session(session_id).await?;
        let entries = session
            .telemetry
            .lock()
            .map(|t| t.console_entries(limit))
            .unwrap_or_default();
        Ok(entries)
    }

    /// Return recent network request entries for `session_id`.
    pub async fn network(
        &self,
        session_id: &SessionId,
        errors_only: bool,
        limit: Option<usize>,
    ) -> Result<Vec<BrowserNetworkEntryDto>, BrowserError> {
        let session = self.require_session(session_id).await?;
        let entries = session
            .telemetry
            .lock()
            .map(|t| t.network_entries(errors_only, limit))
            .unwrap_or_default();
        Ok(entries)
    }

    /// Return current active status, URL, title, and error counts for `session_id`.
    pub async fn status(
        &self,
        session_id: &SessionId,
    ) -> Result<BrowserStatusResult, BrowserError> {
        let maybe_session = self.sessions.lock().await.get(session_id).cloned();
        let Some(session) = maybe_session else {
            return Ok(BrowserStatusResult {
                active: false,
                url: None,
                title: None,
                console_errors: 0,
                network_errors: 0,
                can_go_back: false,
                can_go_forward: false,
            });
        };

        let info = self.page_info(&session).await.ok();
        let (console_errors, network_errors) = session
            .telemetry
            .lock()
            .map(|t| (t.console_error_count(), t.network_error_count()))
            .unwrap_or((0, 0));

        Ok(BrowserStatusResult {
            active: true,
            url: info.as_ref().map(|i| i.url.clone()),
            title: info.as_ref().map(|i| i.title.clone()),
            console_errors,
            network_errors,
            can_go_back: info.as_ref().is_some_and(|i| i.can_go_back),
            can_go_forward: info.as_ref().is_some_and(|i| i.can_go_forward),
        })
    }

    /// Close the browser session for `session_id`, terminating its child process tree
    /// and cleaning up its temporary user-data directory.
    pub async fn close(&self, session_id: &SessionId) -> Result<bool, BrowserError> {
        let removed = self.sessions.lock().await.remove(session_id);
        let Some(session) = removed else {
            return Ok(false);
        };

        session.teardown().await;

        if let Some(ref bus) = self.event_bus
            && let Ok(payload) = serde_json::to_value(BrowserUpdatedData {
                session_id: session_id.clone(),
                active: false,
                url: None,
                title: None,
                console_errors: 0,
                network_errors: 0,
                can_go_back: false,
                can_go_forward: false,
            })
        {
            let _ = bus
                .publish(
                    Some(session_id.clone()),
                    EventTopic::BrowserUpdated,
                    payload,
                )
                .await;
        }

        Ok(true)
    }

    /// Close every active browser session cleanly (called on daemon shutdown).
    pub async fn close_all(&self) {
        let drained: Vec<(SessionId, Arc<BrowserSession>)> = {
            let mut guard = self.sessions.lock().await;
            guard.drain().collect()
        };

        for (session_id, session) in drained {
            session.teardown().await;
            if let Some(ref bus) = self.event_bus
                && let Ok(payload) = serde_json::to_value(BrowserUpdatedData {
                    session_id: session_id.clone(),
                    active: false,
                    url: None,
                    title: None,
                    console_errors: 0,
                    network_errors: 0,
                    can_go_back: false,
                    can_go_forward: false,
                })
            {
                bus.publish_ephemeral(Some(session_id), EventTopic::BrowserUpdated, payload);
            }
        }
    }

    fn timeout(&self) -> Duration {
        Duration::from_millis(self.config.timeout_ms.max(1_000))
    }

    async fn with_timeout<F, T>(&self, label: &str, fut: F) -> Result<T, BrowserError>
    where
        F: std::future::Future<Output = T>,
    {
        tokio::time::timeout(self.timeout(), fut)
            .await
            .map_err(|_| BrowserError::Timeout(label.to_owned()))
    }

    async fn require_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Arc<BrowserSession>, BrowserError> {
        self.sessions
            .lock()
            .await
            .get(session_id)
            .cloned()
            .ok_or_else(|| BrowserError::SessionNotFound(session_id.clone()))
    }

    async fn navigate_session(
        &self,
        session: &BrowserSession,
        url: &str,
        wait_until: Option<&str>,
    ) -> Result<(), BrowserError> {
        self.with_timeout(&format!("navigate to {url}"), session.page.goto(url))
            .await?
            .map_err(|e| BrowserError::Cdp(format!("navigation to '{url}' failed: {e}")))?;

        let wait_mode = wait_until.unwrap_or("load");
        wait_for_ready_state(&session.page, wait_mode, self.timeout()).await;
        Ok(())
    }

    async fn history_nav_state(&self, session: &BrowserSession) -> HistoryNavState {
        let Ok(Ok(history)) = self
            .with_timeout(
                "read navigation history",
                session.page.execute(GetNavigationHistoryParams::default()),
            )
            .await
        else {
            return HistoryNavState::default();
        };
        let pairs: Vec<(i64, &str)> = history
            .result
            .entries
            .iter()
            .map(|e| (e.id, e.url.as_str()))
            .collect();
        compute_history_nav(history.result.current_index, &pairs)
    }

    async fn page_info(
        &self,
        session: &BrowserSession,
    ) -> Result<BrowserPageInfoDto, BrowserError> {
        let url = self
            .with_timeout("read page url", session.page.url())
            .await?
            .map_err(|e| BrowserError::Cdp(format!("read url failed: {e}")))?
            .unwrap_or_else(|| "about:blank".to_owned());
        let title = self
            .with_timeout("read page title", session.page.get_title())
            .await?
            .map_err(|e| BrowserError::Cdp(format!("read title failed: {e}")))?
            .unwrap_or_default();
        let viewport = session.viewport.lock().map(|g| *g).unwrap_or_default();
        let nav = self.history_nav_state(session).await;

        Ok(BrowserPageInfoDto {
            session_id: session.session_id.clone(),
            url,
            title,
            viewport,
            can_go_back: nav.can_go_back,
            can_go_forward: nav.can_go_forward,
        })
    }

    async fn emit_updated(
        &self,
        session_id: &SessionId,
        session: &BrowserSession,
        info: Option<&BrowserPageInfoDto>,
    ) {
        let Some(ref bus) = self.event_bus else {
            return;
        };
        let (console_errors, network_errors) = session
            .telemetry
            .lock()
            .map(|t| (t.console_error_count(), t.network_error_count()))
            .unwrap_or((0, 0));
        if let Ok(payload) = serde_json::to_value(BrowserUpdatedData {
            session_id: session_id.clone(),
            active: true,
            url: info.map(|i| i.url.clone()),
            title: info.map(|i| i.title.clone()),
            console_errors,
            network_errors,
            can_go_back: info.is_some_and(|i| i.can_go_back),
            can_go_forward: info.is_some_and(|i| i.can_go_forward),
        }) {
            let _ = bus
                .publish(
                    Some(session_id.clone()),
                    EventTopic::BrowserUpdated,
                    payload,
                )
                .await;
        }
    }

    async fn spawn_telemetry_listeners(
        &self,
        session_id: &SessionId,
        page: &Page,
        telemetry: &Arc<StdMutex<PageTelemetry>>,
        tasks: &mut Vec<JoinHandle<()>>,
    ) {
        if let Ok(mut stream) = page.event_listener::<EventConsoleApiCalled>().await {
            let tel = Arc::clone(telemetry);
            let bus = self.event_bus.clone();
            let sid = session_id.clone();
            tasks.push(tokio::spawn(async move {
                while let Some(ev) = stream.next().await {
                    let level = format_console_type(&ev.r#type);
                    let is_error = matches!(
                        ev.r#type,
                        ConsoleApiCalledType::Error | ConsoleApiCalledType::Assert
                    );
                    let text = ev
                        .args
                        .iter()
                        .map(format_remote_object)
                        .collect::<Vec<_>>()
                        .join(" ");
                    let source = ev.stack_trace.as_ref().and_then(|st| {
                        st.call_frames.first().map(|f| {
                            format!("{}:{}:{}", f.url, f.line_number + 1, f.column_number + 1)
                        })
                    });

                    let entry = BrowserConsoleEntryDto {
                        ts: Utc::now(),
                        level,
                        text,
                        source,
                        is_error,
                    };
                    if let Ok(mut guard) = tel.lock() {
                        guard.push_console(entry.clone());
                    }
                    if let Some(ref bus) = bus
                        && let Ok(payload) = serde_json::to_value(BrowserConsoleEntryData {
                            session_id: sid.clone(),
                            entry,
                        })
                    {
                        bus.publish_ephemeral(
                            Some(sid.clone()),
                            EventTopic::BrowserConsoleEntry,
                            payload,
                        );
                    }
                }
            }));
        }

        if let Ok(mut stream) = page.event_listener::<EventExceptionThrown>().await {
            let tel = Arc::clone(telemetry);
            let bus = self.event_bus.clone();
            let sid = session_id.clone();
            tasks.push(tokio::spawn(async move {
                while let Some(ev) = stream.next().await {
                    let details = &ev.exception_details;
                    let text = details
                        .exception
                        .as_ref()
                        .and_then(|ex| {
                            ex.description
                                .clone()
                                .or_else(|| Some(format_remote_object(ex)))
                        })
                        .unwrap_or_else(|| details.text.clone());
                    let source = details.url.as_ref().map(|u| {
                        format!(
                            "{}:{}:{}",
                            u,
                            details.line_number + 1,
                            details.column_number + 1
                        )
                    });

                    let entry = BrowserConsoleEntryDto {
                        ts: Utc::now(),
                        level: "exception".to_owned(),
                        text,
                        source,
                        is_error: true,
                    };
                    if let Ok(mut guard) = tel.lock() {
                        guard.push_console(entry.clone());
                    }
                    if let Some(ref bus) = bus
                        && let Ok(payload) = serde_json::to_value(BrowserConsoleEntryData {
                            session_id: sid.clone(),
                            entry,
                        })
                    {
                        bus.publish_ephemeral(
                            Some(sid.clone()),
                            EventTopic::BrowserConsoleEntry,
                            payload,
                        );
                    }
                }
            }));
        }

        if let Ok(mut stream) = page.event_listener::<EventRequestWillBeSent>().await {
            let tel = Arc::clone(telemetry);
            tasks.push(tokio::spawn(async move {
                while let Some(ev) = stream.next().await {
                    let rtype = ev.r#type.as_ref().map(|t| format!("{t:?}"));
                    if let Ok(mut guard) = tel.lock() {
                        guard.record_request_sent(
                            ev.request_id.inner().clone(),
                            ev.request.method.clone(),
                            ev.request.url.clone(),
                            rtype,
                        );
                    }
                }
            }));
        }

        if let Ok(mut stream) = page.event_listener::<EventResponseReceived>().await {
            let tel = Arc::clone(telemetry);
            let bus = self.event_bus.clone();
            let sid = session_id.clone();
            tasks.push(tokio::spawn(async move {
                while let Some(ev) = stream.next().await {
                    let status = u16::try_from(ev.response.status).unwrap_or(0);
                    let status_text = if ev.response.status_text.is_empty() {
                        None
                    } else {
                        Some(ev.response.status_text.clone())
                    };
                    let rtype = Some(format!("{:?}", ev.r#type));
                    let entry = tel.lock().ok().map(|mut guard| {
                        guard.record_response_received(
                            ev.request_id.inner(),
                            ev.response.url.clone(),
                            status,
                            status_text,
                            rtype,
                        )
                    });
                    if let Some(entry) = entry
                        && let Some(ref bus) = bus
                        && let Ok(payload) = serde_json::to_value(BrowserNetworkEntryData {
                            session_id: sid.clone(),
                            entry,
                        })
                    {
                        bus.publish_ephemeral(
                            Some(sid.clone()),
                            EventTopic::BrowserNetworkEntry,
                            payload,
                        );
                    }
                }
            }));
        }

        if let Ok(mut stream) = page.event_listener::<EventLoadingFailed>().await {
            let tel = Arc::clone(telemetry);
            let bus = self.event_bus.clone();
            let sid = session_id.clone();
            tasks.push(tokio::spawn(async move {
                while let Some(ev) = stream.next().await {
                    let rtype = Some(format!("{:?}", ev.r#type));
                    let entry = tel.lock().ok().map(|mut guard| {
                        guard.record_loading_failed(
                            ev.request_id.inner(),
                            ev.error_text.clone(),
                            rtype,
                        )
                    });
                    if let Some(entry) = entry
                        && let Some(ref bus) = bus
                        && let Ok(payload) = serde_json::to_value(BrowserNetworkEntryData {
                            session_id: sid.clone(),
                            entry,
                        })
                    {
                        bus.publish_ephemeral(
                            Some(sid.clone()),
                            EventTopic::BrowserNetworkEntry,
                            payload,
                        );
                    }
                }
            }));
        }
    }
}

impl BrowserSession {
    async fn teardown(&self) {
        let maybe_browser = self.browser.lock().await.take();
        if let Some(mut browser) = maybe_browser {
            let _ = tokio::time::timeout(Duration::from_secs(2), browser.close()).await;

            if let Ok(mut tasks) = self.tasks.lock() {
                for handle in tasks.drain(..) {
                    handle.abort();
                }
            }

            let _ = tokio::time::timeout(Duration::from_secs(2), browser.kill()).await;
            let _ = tokio::time::timeout(Duration::from_secs(2), browser.wait()).await;
        } else if let Ok(mut tasks) = self.tasks.lock() {
            for handle in tasks.drain(..) {
                handle.abort();
            }
        }

        if let Ok(mut guard) = self.process_guard.lock()
            && let Some(mut pg) = guard.take()
        {
            pg.terminate();
        }

        let maybe_dir = self.profile_dir.lock().ok().and_then(|mut g| g.take());
        if let Some(path) = maybe_dir {
            remove_dir_with_retry(&path).await;
        }
    }
}

async fn cleanup_failed_launch(
    browser: &mut Browser,
    mut process_guard: Option<ProcessGuard>,
    profile_dir: &Path,
) {
    let _ = tokio::time::timeout(Duration::from_secs(2), browser.kill()).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), browser.wait()).await;
    if let Some(ref mut pg) = process_guard {
        pg.terminate();
    }
    remove_dir_with_retry(profile_dir).await;
}

async fn remove_dir_with_retry(path: &Path) {
    for _ in 0..10 {
        if !path.exists() {
            return;
        }
        if fs::remove_dir_all(path).is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = fs::remove_dir_all(path);
}

fn remove_dir_best_effort(path: &Path) {
    if path.exists() {
        let _ = fs::remove_dir_all(path);
    }
}

async fn wait_for_ready_state(page: &Page, wait_until: &str, max_wait: Duration) {
    let target_complete = !wait_until.eq_ignore_ascii_case("domcontentloaded");
    let deadline = tokio::time::Instant::now() + max_wait.min(Duration::from_secs(10));
    loop {
        if let Ok(eval) = page.evaluate("document.readyState").await
            && let Some(state) = eval.value().and_then(Value::as_str)
            && (state == "complete" || (!target_complete && state == "interactive"))
        {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

fn format_console_type(kind: &ConsoleApiCalledType) -> String {
    match kind {
        ConsoleApiCalledType::Log => "log",
        ConsoleApiCalledType::Debug => "debug",
        ConsoleApiCalledType::Info => "info",
        ConsoleApiCalledType::Error => "error",
        ConsoleApiCalledType::Warning => "warn",
        ConsoleApiCalledType::Dir => "dir",
        ConsoleApiCalledType::Dirxml => "dirxml",
        ConsoleApiCalledType::Table => "table",
        ConsoleApiCalledType::Trace => "trace",
        ConsoleApiCalledType::Clear => "clear",
        ConsoleApiCalledType::Assert => "assert",
        _ => "log",
    }
    .to_owned()
}

fn format_remote_object(obj: &RemoteObject) -> String {
    if let Some(ref val) = obj.value {
        match val {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        }
    } else if let Some(ref desc) = obj.description {
        desc.clone()
    } else if let Some(ref unserializable) = obj.unserializable_value {
        unserializable.clone().into()
    } else {
        format!("{:?}", obj.r#type)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_history_nav_skips_about_blank_entries() {
        assert_eq!(
            compute_history_nav(1, &[(1, "about:blank"), (2, "http://localhost:5173/")]),
            HistoryNavState {
                can_go_back: false,
                can_go_forward: false,
                back_entry_id: None,
                forward_entry_id: None,
            }
        );

        assert_eq!(
            compute_history_nav(
                2,
                &[
                    (1, "about:blank"),
                    (2, "http://localhost:5173/"),
                    (3, "http://localhost:5173/docs"),
                ]
            ),
            HistoryNavState {
                can_go_back: true,
                can_go_forward: false,
                back_entry_id: Some(2),
                forward_entry_id: None,
            }
        );

        assert_eq!(
            compute_history_nav(
                1,
                &[
                    (10, "http://localhost:5173/a"),
                    (11, "http://localhost:5173/b"),
                    (12, "about:blank"),
                    (13, "http://localhost:5173/c"),
                ]
            ),
            HistoryNavState {
                can_go_back: true,
                can_go_forward: true,
                back_entry_id: Some(10),
                forward_entry_id: Some(13),
            }
        );

        assert_eq!(
            compute_history_nav(-1, &[(1, "http://localhost:5173/")]),
            HistoryNavState::default()
        );
    }

    #[test]
    fn cdp_launch_args_use_new_headless_and_exclude_automation_flags() {
        let args = cdp_effective_launch_args();
        assert!(args.iter().any(|a| a == "--headless=new"));
        assert!(
            args.iter()
                .any(|a| a == "--disable-blink-features=AutomationControlled")
        );
        assert!(
            !args.iter().any(|a| a == "--headless"),
            "legacy --headless must never be passed"
        );
        assert!(
            !args.iter().any(|a| a == "--enable-automation"),
            "--enable-automation must not be passed"
        );
        assert!(
            !args.iter().any(|a| a.starts_with("---")),
            "keys must not double-prefix dashes: {args:?}"
        );
    }

    #[test]
    fn sanitize_headless_user_agent_removes_headless_tokens() {
        let dirty = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/132.0.0.0 Safari/537.36 Edg/132.0.0.0";
        let cleaned = sanitize_headless_user_agent(dirty).expect("sanitized");
        assert!(!cleaned.contains("HeadlessChrome"));
        assert!(cleaned.contains("Chrome/132.0.0.0"));

        let dirty_edge = "Mozilla/5.0 HeadlessEdg/132.0.0.0";
        let cleaned_edge = sanitize_headless_user_agent(dirty_edge).expect("sanitized edge");
        assert!(!cleaned_edge.contains("HeadlessEdg"));
        assert!(cleaned_edge.contains("Edg/132.0.0.0"));

        let clean = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/132.0.0.0";
        assert_eq!(sanitize_headless_user_agent(clean), None);
    }

    #[test]
    fn linux_no_sandbox_detection_matches_ci_env_root_and_apparmor() {
        assert!(!needs_no_sandbox_from(false, None, false, None));
        assert!(!needs_no_sandbox_from(false, Some("0"), false, Some("0\n")));

        assert!(needs_no_sandbox_from(true, None, false, None));
        assert!(needs_no_sandbox_from(false, Some("1"), false, None));
        assert!(needs_no_sandbox_from(false, None, true, None));
        assert!(needs_no_sandbox_from(false, None, false, Some("1\n")));
    }

    #[test]
    fn parse_effective_uid_reads_euid_from_proc_status() {
        assert_eq!(
            parse_effective_uid_from_proc_status("Name:\taxvel\nUid:\t0\t0\t0\t0\n"),
            Some(0)
        );
        assert_eq!(
            parse_effective_uid_from_proc_status("Name:\taxvel\nUid:\t1000\t0\t0\t0\n"),
            Some(0)
        );
        assert_eq!(
            parse_effective_uid_from_proc_status("Name:\taxvel\nUid:\t1000\t1000\t1000\t1000\n"),
            Some(1000)
        );
        assert_eq!(
            parse_effective_uid_from_proc_status("Name:\taxvel\nGid:\t0\t0\t0\t0\n"),
            None
        );
    }

    #[test]
    fn linux_sandbox_launch_args_only_added_when_needed_without_duplicates() {
        let unrestricted = cdp_effective_launch_args_for(false);
        assert!(!unrestricted.iter().any(|a| a == "--no-sandbox"));
        assert!(!unrestricted.iter().any(|a| a == "--disable-setuid-sandbox"));
        assert!(!unrestricted.iter().any(|a| a == "--disable-gpu"));
        assert_eq!(
            unrestricted
                .iter()
                .filter(|a| *a == "--disable-dev-shm-usage")
                .count(),
            1
        );

        let restricted = cdp_effective_launch_args_for(true);
        for required in [
            "--no-sandbox",
            "--disable-setuid-sandbox",
            "--disable-dev-shm-usage",
            "--disable-gpu",
        ] {
            assert_eq!(
                restricted.iter().filter(|a| *a == required).count(),
                1,
                "expected exactly one occurrence of {required} in {restricted:?}"
            );
        }
        assert!(!restricted.iter().any(|a| a.starts_with("---")));
    }
}
