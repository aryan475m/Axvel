//! Headless Chromium DevTools Protocol (`chromiumoxide`) browser automation,
//! system browser discovery, URL safety policy, and console/network telemetry for Axvel.

pub mod discovery;
pub mod error;
pub mod manager;
pub mod policy;
pub mod snapshot;
pub mod telemetry;

pub use discovery::{
    BROWSER_PATH_ENV, DiscoveredBrowser, DiscoverySource, discover_browser, discover_browser_with,
    system_browser_candidates,
};
pub use error::BrowserError;
pub use manager::{BrowserManager, cdp_effective_launch_args, sanitize_headless_user_agent};
pub use policy::{UrlClassification, classify_url, normalize_url, validate_allowed_scheme};
pub use snapshot::{DOM_SNAPSHOT_JS, format_snapshot_for_agent, parse_png_dimensions};
pub use telemetry::{BoundedRing, PageTelemetry};
