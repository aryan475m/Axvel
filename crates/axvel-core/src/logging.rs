//! Structured tracing initialization (JSON daily rolling files + optional stderr).

use std::path::Path;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::config::LoggingConfig;
use crate::error::CoreError;

/// Guard keeping the non-blocking rolling file writer alive until dropped.
pub struct LogGuard {
    _file_guard: Option<WorkerGuard>,
}

/// Default directive appended to silence noisy unrecognized CDP message warnings.
const CHROMIUMOXIDE_SILENCE_DIRECTIVE: &str = "chromiumoxide::handler=error";

/// Build a [`tracing_subscriber::EnvFilter`] from `default_level` and an optional `RUST_LOG`
/// override string, appending `chromiumoxide::handler=error` unless `chromiumoxide` is already
/// configured.
pub fn build_env_filter_from_spec(
    default_level: &str,
    rust_log: Option<&str>,
) -> Result<EnvFilter, CoreError> {
    let fallback_base = if default_level.trim().is_empty() {
        "info"
    } else {
        default_level.trim()
    };

    let format_with_silence = |base: &str| -> String {
        if base.to_ascii_lowercase().contains("chromiumoxide") {
            base.to_owned()
        } else {
            format!("{base},{CHROMIUMOXIDE_SILENCE_DIRECTIVE}")
        }
    };

    if let Some(raw) = rust_log.map(str::trim).filter(|s| !s.is_empty()) {
        let spec = format_with_silence(raw);
        if let Ok(filter) = EnvFilter::try_new(&spec) {
            return Ok(filter);
        }
    }

    let fallback_spec = format_with_silence(fallback_base);
    EnvFilter::try_new(&fallback_spec).map_err(|err| CoreError::Logging(err.to_string()))
}

/// Build a [`tracing_subscriber::EnvFilter`] reading `RUST_LOG` from the environment while
/// defaulting to `default_level` and silencing `chromiumoxide::handler` warning spam.
pub fn build_env_filter(default_level: &str) -> Result<EnvFilter, CoreError> {
    let rust_log = std::env::var("RUST_LOG").ok();
    build_env_filter_from_spec(default_level, rust_log.as_deref())
}

/// Initialize global `tracing` subscriber according to `LoggingConfig`.
///
/// Safe to call in tests or embedded setups where a subscriber may already be registered
/// (uses `try_init`).
pub fn init_logging(logs_dir: &Path, cfg: &LoggingConfig) -> Result<LogGuard, CoreError> {
    let filter = build_env_filter(&cfg.level)?;

    let mut file_guard = None;
    let file_layer = if cfg.json_file {
        std::fs::create_dir_all(logs_dir)?;
        let appender = tracing_appender::rolling::daily(logs_dir, "axvel.log");
        let (non_blocking, guard) = tracing_appender::non_blocking(appender);
        file_guard = Some(guard);
        Some(
            tracing_subscriber::fmt::layer()
                .json()
                .with_writer(non_blocking),
        )
    } else {
        None
    };

    let stderr_layer = if cfg.stderr {
        Some(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .compact(),
        )
    } else {
        None
    };

    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(stderr_layer)
        .try_init();

    Ok(LogGuard {
        _file_guard: file_guard,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_filter_silences_chromiumoxide_handler_and_respects_overrides() {
        let default_filter = build_env_filter_from_spec("info", None).expect("default filter");
        let default_str = default_filter.to_string();
        assert!(default_str.contains("info"));
        assert!(default_str.contains("chromiumoxide::handler=error"));

        let rust_log_debug =
            build_env_filter_from_spec("info", Some("debug")).expect("debug rust_log");
        let debug_str = rust_log_debug.to_string();
        assert!(debug_str.contains("debug"));
        assert!(debug_str.contains("chromiumoxide::handler=error"));

        let explicit_handler =
            build_env_filter_from_spec("info", Some("info,chromiumoxide::handler=warn"))
                .expect("explicit handler override");
        let explicit_handler_str = explicit_handler.to_string();
        assert!(explicit_handler_str.contains("chromiumoxide::handler=warn"));
        assert!(!explicit_handler_str.contains("chromiumoxide::handler=error"));

        let explicit_crate = build_env_filter_from_spec("info", Some("chromiumoxide=debug"))
            .expect("crate override");
        let explicit_crate_str = explicit_crate.to_string();
        assert!(explicit_crate_str.contains("chromiumoxide=debug"));
        assert!(!explicit_crate_str.contains("chromiumoxide::handler=error"));
    }
}
