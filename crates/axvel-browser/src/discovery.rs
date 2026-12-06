//! System Chromium-based browser discovery with zero bundled binaries.

use std::env;
use std::path::{Path, PathBuf};

use crate::error::BrowserError;

/// Environment variable overriding the browser binary path.
pub const BROWSER_PATH_ENV: &str = "AXVEL_BROWSER_PATH";

/// Source from which a browser executable was resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoverySource {
    /// Resolved from `AXVEL_BROWSER_PATH`.
    EnvOverride,
    /// Resolved from `[browser] executable_path` in `config.toml`.
    ConfigOverride,
    /// Auto-detected from standard OS installation paths or `PATH`.
    SystemPath,
}

/// Discovered Chromium-based browser executable metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredBrowser {
    /// Absolute or resolved path to the browser binary.
    pub path: PathBuf,
    /// Binary filename (e.g. `"msedge.exe"`, `"chrome.exe"`, `"google-chrome"`).
    pub name: String,
    /// Where this executable was resolved from.
    pub source: DiscoverySource,
}

/// Discover a compatible Chromium-based browser on the host.
///
/// Precedence:
/// 1. `AXVEL_BROWSER_PATH` environment variable
/// 2. `config_override` (`[browser] executable_path` in `config.toml`)
/// 3. OS-specific standard install directories and `PATH`
pub fn discover_browser(config_override: Option<&Path>) -> Result<DiscoveredBrowser, BrowserError> {
    let env_path = env::var_os(BROWSER_PATH_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let candidates = system_browser_candidates();
    discover_browser_with(env_path.as_deref(), config_override, &candidates)
}

/// Deterministic discovery core accepting explicit override and candidate lists (for unit testing).
pub fn discover_browser_with(
    env_override: Option<&Path>,
    config_override: Option<&Path>,
    candidates: &[PathBuf],
) -> Result<DiscoveredBrowser, BrowserError> {
    if let Some(path) = env_override {
        return validate_explicit_override(path, DiscoverySource::EnvOverride);
    }

    if let Some(path) = config_override {
        return validate_explicit_override(path, DiscoverySource::ConfigOverride);
    }

    for candidate in candidates {
        if candidate.is_file() {
            return Ok(DiscoveredBrowser {
                name: binary_display_name(candidate),
                path: candidate.clone(),
                source: DiscoverySource::SystemPath,
            });
        }
    }

    Err(BrowserError::NoBrowserFound(
        "no compatible Chromium-based browser found (searched Microsoft Edge, Google Chrome, Chromium, Brave); install one or set AXVEL_BROWSER_PATH / [browser].executable_path in config.toml".to_owned(),
    ))
}

fn validate_explicit_override(
    path: &Path,
    source: DiscoverySource,
) -> Result<DiscoveredBrowser, BrowserError> {
    if !path.is_file() {
        return Err(BrowserError::ExecutableNotFound(path.to_path_buf()));
    }
    Ok(DiscoveredBrowser {
        name: binary_display_name(path),
        path: path.to_path_buf(),
        source,
    })
}

fn binary_display_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Build the ordered list of candidate Chromium browser executables for the current OS.
#[must_use]
pub fn system_browser_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();

    #[cfg(target_os = "windows")]
    {
        let mut bases = Vec::new();
        if let Some(pf) = env::var_os("ProgramFiles") {
            bases.push(PathBuf::from(pf));
        }
        if let Some(pf86) = env::var_os("ProgramFiles(x86)") {
            bases.push(PathBuf::from(pf86));
        }
        if let Some(local) = env::var_os("LocalAppData") {
            bases.push(PathBuf::from(local));
        }

        let relative_paths = [
            "Microsoft\\Edge\\Application\\msedge.exe",
            "Google\\Chrome\\Application\\chrome.exe",
            "Chromium\\Application\\chromium.exe",
            "BraveSoftware\\Brave-Browser\\Application\\brave.exe",
        ];

        for rel in relative_paths {
            for base in &bases {
                out.push(base.join(rel));
            }
        }

        let names = ["msedge.exe", "chrome.exe", "chromium.exe", "brave.exe"];
        push_from_path(&mut out, &names);
    }

    #[cfg(target_os = "macos")]
    {
        let mac_paths = [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        ];
        for p in mac_paths {
            out.push(PathBuf::from(p));
        }

        let names = [
            "google-chrome",
            "microsoft-edge",
            "chromium",
            "brave-browser",
        ];
        push_from_path(&mut out, &names);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let names = [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "microsoft-edge-stable",
            "brave-browser",
        ];
        push_from_path(&mut out, &names);

        let fixed_dirs = ["/usr/bin", "/usr/local/bin", "/snap/bin"];
        for dir in fixed_dirs {
            for name in names {
                out.push(PathBuf::from(dir).join(name));
            }
        }
    }

    out
}

fn push_from_path(out: &mut Vec<PathBuf>, names: &[&str]) {
    let Some(path_var) = env::var_os("PATH") else {
        return;
    };
    for dir in env::split_paths(&path_var) {
        for name in names {
            out.push(dir.join(name));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn discovery_prioritizes_overrides_then_candidates_then_actionable_error() {
        let tmp = TempDir::new().expect("tempdir");
        let env_bin = tmp.path().join("env-edge.exe");
        let cfg_bin = tmp.path().join("cfg-chrome.exe");
        let sys_bin = tmp.path().join("sys-brave.exe");
        fs::write(&env_bin, b"bin").expect("write env");
        fs::write(&cfg_bin, b"bin").expect("write cfg");
        fs::write(&sys_bin, b"bin").expect("write sys");

        let candidates = vec![tmp.path().join("missing.exe"), sys_bin.clone()];

        let from_env = discover_browser_with(Some(&env_bin), Some(&cfg_bin), &candidates)
            .expect("env override");
        assert_eq!(from_env.path, env_bin);
        assert_eq!(from_env.source, DiscoverySource::EnvOverride);

        let from_cfg =
            discover_browser_with(None, Some(&cfg_bin), &candidates).expect("config override");
        assert_eq!(from_cfg.path, cfg_bin);
        assert_eq!(from_cfg.source, DiscoverySource::ConfigOverride);

        let from_sys = discover_browser_with(None, None, &candidates).expect("system fallback");
        assert_eq!(from_sys.path, sys_bin);
        assert_eq!(from_sys.source, DiscoverySource::SystemPath);

        let missing_override = tmp.path().join("does-not-exist.exe");
        let err = discover_browser_with(Some(&missing_override), None, &candidates)
            .expect_err("missing override should error");
        assert!(matches!(err, BrowserError::ExecutableNotFound(_)));

        let none_err = discover_browser_with(None, None, &[tmp.path().join("absent.exe")])
            .expect_err("no browser found should return actionable error");
        assert!(
            matches!(none_err, BrowserError::NoBrowserFound(ref msg) if msg.contains("AXVEL_BROWSER_PATH"))
        );
    }
}
