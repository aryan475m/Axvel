//! Headless CDP browser automation tools wired to [`axvel_browser::BrowserManager`].

use std::path::Path;

use async_trait::async_trait;
use axvel_browser::{
    BrowserError, BrowserManager, UrlClassification, classify_url, format_snapshot_for_agent,
};
use axvel_inference::providers::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::ToolError;
use crate::policy::Effects;
use crate::tools::{Tool, ToolCtx, ToolOutput, spill_if_needed};

fn require_browser<'a>(ctx: &'a ToolCtx<'_>) -> Result<&'a BrowserManager, ToolError> {
    ctx.browser.ok_or_else(|| {
        ToolError::Execution("browser subsystem is not configured in this runtime".to_owned())
    })
}

fn map_browser_err(err: BrowserError) -> ToolError {
    match err {
        BrowserError::InvalidInput(msg) => ToolError::InvalidArgs(msg),
        BrowserError::SessionNotFound(sid) => {
            ToolError::NotFound(format!("active browser session for {sid}"))
        }
        other => ToolError::Execution(other.to_string()),
    }
}

// ---------------------------------------------------------------------------
// 1. browser_navigate
// ---------------------------------------------------------------------------

/// Navigate the session's headless browser to a URL (auto-opening the browser if inactive).
pub struct BrowserNavigateTool {
    spec: ToolSpec,
    allow_file_urls: bool,
}

impl BrowserNavigateTool {
    /// Construct tool metadata with configurable `file://` URL policy.
    #[must_use]
    pub fn new(allow_file_urls: bool) -> Self {
        Self {
            spec: ToolSpec {
                name: "browser_navigate".to_owned(),
                description: "Open or navigate the session browser to a URL.".to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "url": { "type": "string" },
                        "wait_until": { "type": "string", "enum": ["load", "domcontentloaded"] }
                    },
                    "required": ["url"],
                    "additionalProperties": false
                }),
            },
            allow_file_urls,
        }
    }
}

impl Default for BrowserNavigateTool {
    fn default() -> Self {
        Self::new(false)
    }
}

#[derive(Deserialize)]
struct NavigateArgs {
    url: String,
    #[serde(default)]
    wait_until: Option<String>,
}

#[async_trait]
impl Tool for BrowserNavigateTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, _workspace_root: &Path, args: &Value) -> Effects {
        let url = args.get("url").and_then(Value::as_str).unwrap_or("");
        match classify_url(url, self.allow_file_urls) {
            UrlClassification::Local { .. } => Effects::None,
            UrlClassification::External { host, .. } => Effects::Net(host),
            UrlClassification::Blocked { .. } => Effects::Net(format!("blocked:{url}")),
        }
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: NavigateArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let browser = require_browser(ctx)?;
        let info = browser
            .open_or_navigate(ctx.session_id, &parsed.url, parsed.wait_until.as_deref())
            .await
            .map_err(map_browser_err)?;
        let content = format!("Navigated to {} (title: {:?})", info.url, info.title);
        Ok(ToolOutput::success(
            content,
            format!("navigated to {}", info.url),
        ))
    }
}

// ---------------------------------------------------------------------------
// 2. browser_snapshot
// ---------------------------------------------------------------------------

/// Capture a compact interactive DOM summary, visible text, and console error count.
pub struct BrowserSnapshotTool {
    spec: ToolSpec,
}

impl BrowserSnapshotTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "browser_snapshot".to_owned(),
                description:
                    "Return current URL, title, interactive DOM summary, and error counts."
                        .to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for BrowserSnapshotTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for BrowserSnapshotTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, _workspace_root: &Path, _args: &Value) -> Effects {
        Effects::None
    }

    async fn call(&self, ctx: &ToolCtx<'_>, _args: Value) -> Result<ToolOutput, ToolError> {
        let browser = require_browser(ctx)?;
        let snap = browser
            .dom_snapshot(ctx.session_id)
            .await
            .map_err(map_browser_err)?;
        let status = browser
            .status(ctx.session_id)
            .await
            .map_err(map_browser_err)?;
        let formatted =
            format_snapshot_for_agent(&snap, status.console_errors, status.network_errors);
        let summary = format!(
            "snapshot {} ({} interactive element(s), {} console err(s))",
            snap.url,
            snap.elements.len(),
            status.console_errors
        );
        let (content, output_blob) =
            spill_if_needed(formatted, ctx.spill_threshold_bytes, ctx.blobs, ctx.store).await?;

        Ok(ToolOutput {
            content,
            ok: true,
            summary,
            output_blob,
            mutated_paths: Vec::new(),
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 3. browser_click
// ---------------------------------------------------------------------------

/// Click an element matching a CSS selector in the active browser page.
pub struct BrowserClickTool {
    spec: ToolSpec,
}

impl BrowserClickTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "browser_click".to_owned(),
                description: "Click a page element matching a CSS selector.".to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "selector": { "type": "string" }
                    },
                    "required": ["selector"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for BrowserClickTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct ClickArgs {
    selector: String,
}

#[async_trait]
impl Tool for BrowserClickTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, _workspace_root: &Path, _args: &Value) -> Effects {
        Effects::None
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: ClickArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let browser = require_browser(ctx)?;
        let info = browser
            .click(ctx.session_id, &parsed.selector)
            .await
            .map_err(map_browser_err)?;
        Ok(ToolOutput::success(
            format!(
                "Clicked `{}` (current URL: {}, title: {:?})",
                parsed.selector, info.url, info.title
            ),
            format!("clicked {}", parsed.selector),
        ))
    }
}

// ---------------------------------------------------------------------------
// 4. browser_type
// ---------------------------------------------------------------------------

/// Type text into an input/textarea matching a CSS selector, optionally pressing Enter.
pub struct BrowserTypeTool {
    spec: ToolSpec,
}

impl BrowserTypeTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "browser_type".to_owned(),
                description: "Type text into an element matching a CSS selector.".to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "selector": { "type": "string" },
                        "text": { "type": "string" },
                        "submit": { "type": "boolean" }
                    },
                    "required": ["selector", "text"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for BrowserTypeTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct TypeArgs {
    selector: String,
    text: String,
    #[serde(default)]
    submit: bool,
}

#[async_trait]
impl Tool for BrowserTypeTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, _workspace_root: &Path, _args: &Value) -> Effects {
        Effects::None
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: TypeArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let browser = require_browser(ctx)?;
        let info = browser
            .type_text(
                ctx.session_id,
                &parsed.selector,
                &parsed.text,
                parsed.submit,
            )
            .await
            .map_err(map_browser_err)?;
        Ok(ToolOutput::success(
            format!(
                "Typed into `{}`{} (URL: {})",
                parsed.selector,
                if parsed.submit { " and submitted" } else { "" },
                info.url
            ),
            format!("typed into {}", parsed.selector),
        ))
    }
}

// ---------------------------------------------------------------------------
// 5. browser_console
// ---------------------------------------------------------------------------

/// Inspect recent browser console logs, exceptions, and failed network requests.
pub struct BrowserConsoleTool {
    spec: ToolSpec,
}

impl BrowserConsoleTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "browser_console".to_owned(),
                description: "Return recent browser console logs and failed network requests."
                    .to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                    },
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for BrowserConsoleTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize, Default)]
struct ConsoleArgs {
    #[serde(default)]
    limit: Option<usize>,
}

#[async_trait]
impl Tool for BrowserConsoleTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, _workspace_root: &Path, _args: &Value) -> Effects {
        Effects::None
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: ConsoleArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let browser = require_browser(ctx)?;
        let limit = parsed.limit.or(Some(50));
        let console_entries = browser
            .console(ctx.session_id, limit)
            .await
            .map_err(map_browser_err)?;
        let failed_network = browser
            .network(ctx.session_id, true, limit)
            .await
            .map_err(map_browser_err)?;

        let mut out = String::new();
        out.push_str(&format!("Console entries ({}):\n", console_entries.len()));
        if console_entries.is_empty() {
            out.push_str("  (none)\n");
        } else {
            for e in &console_entries {
                let src = e
                    .source
                    .as_deref()
                    .map(|s| format!(" ({s})"))
                    .unwrap_or_default();
                out.push_str(&format!("  [{}]{src} {}\n", e.level, e.text));
            }
        }

        out.push_str(&format!(
            "\nFailed network requests ({}):\n",
            failed_network.len()
        ));
        if failed_network.is_empty() {
            out.push_str("  (none)\n");
        } else {
            for n in &failed_network {
                let status_str = n
                    .status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| n.error_text.clone().unwrap_or_else(|| "failed".to_owned()));
                out.push_str(&format!("  {} {} -> {}\n", n.method, n.url, status_str));
            }
        }

        let summary = format!(
            "{} console entries, {} failed network request(s)",
            console_entries.len(),
            failed_network.len()
        );
        let (content, output_blob) =
            spill_if_needed(out, ctx.spill_threshold_bytes, ctx.blobs, ctx.store).await?;

        Ok(ToolOutput {
            content,
            ok: true,
            summary,
            output_blob,
            mutated_paths: Vec::new(),
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 6. browser_screenshot
// ---------------------------------------------------------------------------

/// Capture a PNG screenshot and store it in the BLAKE3 blob store.
pub struct BrowserScreenshotTool {
    spec: ToolSpec,
}

impl BrowserScreenshotTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "browser_screenshot".to_owned(),
                description: "Capture a PNG screenshot and return its blob hash and dimensions."
                    .to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "full_page": { "type": "boolean" }
                    },
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for BrowserScreenshotTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize, Default)]
struct ScreenshotArgs {
    #[serde(default)]
    full_page: bool,
}

#[async_trait]
impl Tool for BrowserScreenshotTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, _workspace_root: &Path, _args: &Value) -> Effects {
        Effects::None
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: ScreenshotArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let browser = require_browser(ctx)?;
        let shot = browser
            .screenshot(ctx.session_id, parsed.full_page)
            .await
            .map_err(map_browser_err)?;
        let content = format!(
            "Captured PNG screenshot ({}x{}, mime={}, blob_hash={})",
            shot.width, shot.height, shot.mime, shot.blob_hash
        );
        Ok(ToolOutput {
            content,
            ok: true,
            summary: format!(
                "screenshot {}x{} ({})",
                shot.width, shot.height, shot.blob_hash
            ),
            output_blob: Some(shot.blob_hash),
            mutated_paths: Vec::new(),
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}

// ---------------------------------------------------------------------------
// 7. browser_eval
// ---------------------------------------------------------------------------

/// Evaluate JavaScript in the active browser page (routed through approval policy).
pub struct BrowserEvalTool {
    spec: ToolSpec,
}

impl BrowserEvalTool {
    /// Construct tool metadata.
    #[must_use]
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: "browser_eval".to_owned(),
                description: "Evaluate a JavaScript expression in the active browser page."
                    .to_owned(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "script": { "type": "string" }
                    },
                    "required": ["script"],
                    "additionalProperties": false
                }),
            },
        }
    }
}

impl Default for BrowserEvalTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct EvalArgs {
    script: String,
}

#[async_trait]
impl Tool for BrowserEvalTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn effects(&self, _workspace_root: &Path, args: &Value) -> Effects {
        let script = args.get("script").and_then(Value::as_str).unwrap_or("");
        let preview: String = script.chars().take(60).collect();
        Effects::Exec {
            cmd: format!("browser_eval {preview}"),
            cwd: None,
        }
    }

    async fn call(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: EvalArgs =
            serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))?;
        let browser = require_browser(ctx)?;
        let val = browser
            .evaluate_js(ctx.session_id, &parsed.script)
            .await
            .map_err(map_browser_err)?;
        let raw = serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
        let (content, output_blob) =
            spill_if_needed(raw, ctx.spill_threshold_bytes, ctx.blobs, ctx.store).await?;

        Ok(ToolOutput {
            content,
            ok: true,
            summary: "evaluated browser JS".to_owned(),
            output_blob,
            mutated_paths: Vec::new(),
            accessed_paths: Vec::new(),
            disclosed_skills: Vec::new(),
            described_tools: Vec::new(),
        })
    }
}
