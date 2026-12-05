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

/// Initialize global `tracing` subscriber according to `LoggingConfig`.
///
/// Safe to call in tests or embedded setups where a subscriber may already be registered
/// (uses `try_init`).
pub fn init_logging(logs_dir: &Path, cfg: &LoggingConfig) -> Result<LogGuard, CoreError> {
    let filter = EnvFilter::try_from_default_env()
        .or_else(|_| EnvFilter::try_new(&cfg.level))
        .map_err(|err| CoreError::Logging(err.to_string()))?;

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
