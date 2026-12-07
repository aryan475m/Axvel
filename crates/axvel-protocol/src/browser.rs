//! Browser automation DTOs and typed JSON-RPC 2.0 method contracts.

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::SessionId;
use crate::jsonrpc::RpcMethod;

/// Browser viewport dimensions in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserViewportDto {
    /// Viewport width in pixels.
    pub width: u32,
    /// Viewport height in pixels.
    pub height: u32,
}

impl Default for BrowserViewportDto {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 800,
        }
    }
}

/// Summary metadata for an active session-scoped browser page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserPageInfoDto {
    /// Owning Axvel session identifier.
    pub session_id: SessionId,
    /// Current page URL.
    pub url: String,
    /// Current document title.
    pub title: String,
    /// Active viewport dimensions.
    pub viewport: BrowserViewportDto,
    /// Whether a non-blank previous history entry is available.
    #[serde(default)]
    pub can_go_back: bool,
    /// Whether a non-blank forward history entry is available.
    #[serde(default)]
    pub can_go_forward: bool,
}

/// Compact representation of an interactive DOM element in a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserElementDto {
    /// 1-based display index in the snapshot summary.
    pub index: usize,
    /// Lowercase HTML tag name (e.g. `"a"`, `"button"`, `"input"`).
    pub tag: String,
    /// Optional ARIA role attribute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// CSS selector that uniquely targets this element when possible.
    pub selector: String,
    /// Compact visible label, inner text, or placeholder.
    pub text: String,
    /// Optional `href` target for anchor elements.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    /// Optional `type` attribute for inputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_type: Option<String>,
    /// Optional sanitized input value (passwords are masked).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Whether the element is disabled.
    #[serde(default)]
    pub disabled: bool,
}

/// Captured browser runtime console message or uncaught exception.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserConsoleEntryDto {
    /// UTC timestamp when the entry was recorded.
    pub ts: DateTime<Utc>,
    /// Console severity level (`"log"`, `"info"`, `"warn"`, `"error"`, `"debug"`, `"exception"`).
    pub level: String,
    /// Formatted console message or exception text.
    pub text: String,
    /// Optional source script URL and line/column location.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Whether this entry represents an error or uncaught exception.
    pub is_error: bool,
}

/// Captured browser network request outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserNetworkEntryDto {
    /// UTC timestamp when the response or failure was recorded.
    pub ts: DateTime<Utc>,
    /// CDP request identifier.
    pub request_id: String,
    /// HTTP method (e.g. `"GET"`, `"POST"`).
    pub method: String,
    /// Target request URL.
    pub url: String,
    /// HTTP status code, if a response was received.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// HTTP status text, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_text: Option<String>,
    /// CDP resource type (e.g. `"Document"`, `"XHR"`, `"Fetch"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_type: Option<String>,
    /// Whether the request failed (`status >= 400` or network loading failure).
    pub failed: bool,
    /// Transport error description when the request failed to load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_text: Option<String>,
}

/// Action kind dispatched by `browser.action`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BrowserActionKind {
    /// Click an element matching `selector`.
    Click,
    /// Focus and type `text` into an element matching `selector`.
    Type,
    /// Evaluate JavaScript `script` in the active page.
    Eval,
    /// Reload the active page.
    Reload,
    /// Navigate backward in history.
    Back,
    /// Navigate forward in history.
    Forward,
}

// ---------------------------------------------------------------------------
// browser.*
// ---------------------------------------------------------------------------

/// `browser.open` RPC method.
pub struct BrowserOpen;

/// Parameters for `browser.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserOpenParams {
    /// Target session identifier.
    pub session_id: SessionId,
    /// Optional initial URL to open (defaults to `"about:blank"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional viewport dimensions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<BrowserViewportDto>,
    /// Whether this navigation was directly initiated by a human user in the desktop UI.
    /// Allows `http://` / `https://` external URLs while still blocking dangerous schemes;
    /// defaults to `false` for agent/programmatic calls.
    #[serde(default)]
    pub user_initiated: bool,
}

/// Result returned by `browser.open` and `browser.navigate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserPageResult {
    /// Active browser page state.
    pub page: BrowserPageInfoDto,
}

impl RpcMethod for BrowserOpen {
    const METHOD: &'static str = "browser.open";
    type Params = BrowserOpenParams;
    type Result = BrowserPageResult;
}

/// `browser.navigate` RPC method.
pub struct BrowserNavigate;

/// Parameters for `browser.navigate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserNavigateParams {
    /// Target session identifier.
    pub session_id: SessionId,
    /// Target URL to navigate to.
    pub url: String,
    /// Whether this navigation was directly initiated by a human user in the desktop UI.
    /// Allows `http://` / `https://` external URLs while still blocking dangerous schemes;
    /// defaults to `false` for agent/programmatic calls.
    #[serde(default)]
    pub user_initiated: bool,
}

impl RpcMethod for BrowserNavigate {
    const METHOD: &'static str = "browser.navigate";
    type Params = BrowserNavigateParams;
    type Result = BrowserPageResult;
}

/// `browser.action` RPC method.
pub struct BrowserAction;

/// Parameters for `browser.action`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserActionParams {
    /// Target session identifier.
    pub session_id: SessionId,
    /// Action to perform on the active page.
    pub action: BrowserActionKind,
    /// CSS selector for `click` and `type` actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    /// Text input for `type` actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Whether to press `Enter` after typing (for `type` actions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit: Option<bool>,
    /// JavaScript expression/body for `eval` actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
}

/// Result returned by `browser.action`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserActionResult {
    /// Updated active browser page state.
    pub page: BrowserPageInfoDto,
    /// Evaluation return value (for `eval` actions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
}

impl RpcMethod for BrowserAction {
    const METHOD: &'static str = "browser.action";
    type Params = BrowserActionParams;
    type Result = BrowserActionResult;
}

/// `browser.snapshot` RPC method.
pub struct BrowserSnapshot;

/// Parameters for `browser.snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserSnapshotParams {
    /// Target session identifier.
    pub session_id: SessionId,
}

/// Result returned by `browser.snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserSnapshotResult {
    /// Current page URL.
    pub url: String,
    /// Current document title.
    pub title: String,
    /// Bounded visible text extracted from the page body.
    pub text: String,
    /// Interactive elements discovered on the page.
    pub elements: Vec<BrowserElementDto>,
}

impl RpcMethod for BrowserSnapshot {
    const METHOD: &'static str = "browser.snapshot";
    type Params = BrowserSnapshotParams;
    type Result = BrowserSnapshotResult;
}

/// `browser.screenshot` RPC method.
pub struct BrowserScreenshot;

/// Parameters for `browser.screenshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserScreenshotParams {
    /// Target session identifier.
    pub session_id: SessionId,
    /// Whether to capture the full scrollable page rather than the viewport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_page: Option<bool>,
}

/// Result returned by `browser.screenshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserScreenshotResult {
    /// BLAKE3 hex hash of the PNG stored in `BlobStore`.
    pub blob_hash: String,
    /// Image MIME type (`"image/png"`).
    pub mime: String,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Base64-encoded PNG bytes for immediate preview.
    pub data_base64: String,
}

impl RpcMethod for BrowserScreenshot {
    const METHOD: &'static str = "browser.screenshot";
    type Params = BrowserScreenshotParams;
    type Result = BrowserScreenshotResult;
}

/// `browser.console` RPC method.
pub struct BrowserConsole;

/// Parameters for `browser.console`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserConsoleParams {
    /// Target session identifier.
    pub session_id: SessionId,
    /// Optional maximum number of recent entries to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Result returned by `browser.console`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserConsoleResult {
    /// Recent console entries in chronological order.
    pub entries: Vec<BrowserConsoleEntryDto>,
}

impl RpcMethod for BrowserConsole {
    const METHOD: &'static str = "browser.console";
    type Params = BrowserConsoleParams;
    type Result = BrowserConsoleResult;
}

/// `browser.network` RPC method.
pub struct BrowserNetwork;

/// Parameters for `browser.network`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserNetworkParams {
    /// Target session identifier.
    pub session_id: SessionId,
    /// Return only failed requests / HTTP >= 400 responses when `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errors_only: Option<bool>,
    /// Optional maximum number of recent entries to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Result returned by `browser.network`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserNetworkResult {
    /// Recent network entries in chronological order.
    pub entries: Vec<BrowserNetworkEntryDto>,
}

impl RpcMethod for BrowserNetwork {
    const METHOD: &'static str = "browser.network";
    type Params = BrowserNetworkParams;
    type Result = BrowserNetworkResult;
}

/// `browser.status` RPC method.
pub struct BrowserStatus;

/// Parameters for `browser.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserStatusParams {
    /// Target session identifier.
    pub session_id: SessionId,
}

/// Result returned by `browser.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserStatusResult {
    /// Whether a browser session is currently active for `session_id`.
    pub active: bool,
    /// Current page URL if active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Current document title if active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Number of captured console error/exception entries in the session ring buffer.
    pub console_errors: usize,
    /// Number of captured failed/HTTP>=400 network entries in the session ring buffer.
    pub network_errors: usize,
    /// Whether a non-blank previous history entry is available.
    #[serde(default)]
    pub can_go_back: bool,
    /// Whether a non-blank forward history entry is available.
    #[serde(default)]
    pub can_go_forward: bool,
}

impl RpcMethod for BrowserStatus {
    const METHOD: &'static str = "browser.status";
    type Params = BrowserStatusParams;
    type Result = BrowserStatusResult;
}

/// `browser.close` RPC method.
pub struct BrowserClose;

/// Parameters for `browser.close`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserCloseParams {
    /// Target session identifier.
    pub session_id: SessionId,
}

/// Result returned by `browser.close`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrowserCloseResult {
    /// Whether an active browser session was found and closed.
    pub closed: bool,
}

impl RpcMethod for BrowserClose {
    const METHOD: &'static str = "browser.close";
    type Params = BrowserCloseParams;
    type Result = BrowserCloseResult;
}
