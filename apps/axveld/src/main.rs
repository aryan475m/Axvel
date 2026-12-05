//! `axveld` — persistent Axvel daemon binary.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use axvel_agent::{ApprovePolicy, PolicyConfig};
use axvel_core::{AxvelConfig, AxvelPaths, init_logging};
use axvel_daemon::{DaemonOptions, DaemonService};
use axvel_inference::providers::{
    EndpointConfig, EndpointKind, OpenAiCompatConfig, OpenAiCompatProvider, ProviderCaps,
    ProviderRouter, RoutingPolicy,
};
use clap::{Parser, ValueEnum};
use tracing::{error, info};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ApproveModeArg {
    Strict,
    Ci,
    Auto,
}

impl From<ApproveModeArg> for ApprovePolicy {
    fn from(value: ApproveModeArg) -> Self {
        match value {
            ApproveModeArg::Strict => Self::Strict,
            ApproveModeArg::Ci => Self::Ci,
            ApproveModeArg::Auto => Self::Auto,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "axveld",
    about = "Axvel local agent & inference daemon",
    version
)]
struct Args {
    /// Override Axvel state root (defaults to AXVEL_HOME or ~/.axvel).
    #[arg(long, env = "AXVEL_HOME")]
    home: Option<PathBuf>,

    /// Override IPC socket/pipe name.
    #[arg(long)]
    socket_name: Option<String>,

    /// Emit logs to stderr in addition to daily rolling JSON logs.
    #[arg(long)]
    log_stderr: bool,

    /// Register an OpenAI-compatible endpoint URL on startup (e.g. http://127.0.0.1:8080/v1).
    #[arg(long, env = "AXVEL_OPENAI_BASE_URL")]
    openai_base_url: Option<String>,

    /// Default model ID for the OpenAI-compatible endpoint.
    #[arg(long, env = "AXVEL_MODEL")]
    openai_model: Option<String>,

    /// API key for the OpenAI-compatible endpoint.
    #[arg(long, env = "OPENAI_API_KEY")]
    openai_api_key: Option<String>,

    /// Default approval policy (`strict`, `ci`, or `auto`).
    #[arg(long, value_enum, default_value_t = ApproveModeArg::Strict)]
    approve_policy: ApproveModeArg,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let paths = match args.home {
        Some(root) => AxvelPaths::from_root(root),
        None => AxvelPaths::resolve().context("resolve Axvel home directory")?,
    };
    paths.ensure_dirs().context("create Axvel directories")?;

    let mut config = AxvelConfig::load(&paths, None, None).context("load Axvel config")?;
    if args.log_stderr {
        config.logging.stderr = true;
    }
    let _log_guard =
        init_logging(&paths.logs_dir(), &config.logging).context("initialize logging")?;

    let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));
    if let Some(base_url) = args.openai_base_url {
        let model = args
            .openai_model
            .clone()
            .unwrap_or_else(|| "default".to_owned());
        let provider = Arc::new(OpenAiCompatProvider::new(OpenAiCompatConfig {
            id: "openai-compat".to_owned(),
            base_url: base_url.clone(),
            api_key: args.openai_api_key.clone(),
            llama_cpp_extras: true,
            caps: ProviderCaps {
                tools: true,
                grammar: false,
                vision: false,
                prompt_cache: true,
                slots: false,
            },
        }));
        router.upsert(
            EndpointConfig {
                id: "openai-compat".to_owned(),
                kind: EndpointKind::OpenAiCompat,
                base_url: Some(base_url),
                key_ref: None,
                is_local: true,
                default_model: Some(model.clone()),
                models: vec![model],
            },
            provider,
        );
    }

    let service = Arc::new(
        DaemonService::new(
            paths,
            config,
            DaemonOptions {
                router: Some(router),
                secrets: None,
                policy: PolicyConfig {
                    approve_policy: args.approve_policy.into(),
                    rules: Vec::new(),
                },
                workspace: None,
                socket_name: args.socket_name,
                in_memory_store: false,
            },
        )
        .await
        .context("initialize daemon service")?,
    );

    let (server, endpoint, _) = service
        .bind_ipc(None, None)
        .context("bind daemon IPC server")?;
    info!("axveld listening on {}", endpoint.display_name());

    let shutdown_token = service.shutdown_token().clone();
    let signal_token = shutdown_token.clone();
    tokio::spawn(async move {
        if let Err(err) = tokio::signal::ctrl_c().await {
            error!("ctrl-c listener error: {err}");
            return;
        }
        info!("received Ctrl-C, shutting down axveld");
        signal_token.cancel();
    });

    server
        .serve(shutdown_token)
        .await
        .context("IPC server failed")?;
    service.shutdown().await;
    Ok(())
}
