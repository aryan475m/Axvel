//! CLI subcommand implementations (`doctor`, `hw`, `exec`, `repl`, `models`, `runtime`, `code`).

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, bail};
use axvel_agent::{ApprovePolicy, PolicyConfig};
use axvel_core::{AxvelConfig, AxvelPaths};
use axvel_daemon::{DaemonOptions, DaemonService};
use axvel_inference::providers::{
    EndpointConfig, EndpointKind, OpenAiCompatConfig, OpenAiCompatProvider, ProviderCaps,
    ProviderRouter, RoutingPolicy,
};
use axvel_ipc::{AuthToken, IpcClient, IpcEndpoint, read_token};
use axvel_protocol::events::{
    ApprovalRequestedData, EventEnvelope, EventTopic, MessageDeltaData, ToolFinishedData,
    ToolStartedData, TurnFailedData,
};
use axvel_protocol::hw::HardwareSnapshot;
use axvel_protocol::ids::SessionId;
use axvel_protocol::methods::{
    ApprovalDecision, ApprovalRespond, ApprovalRespondParams, ApprovalScope, CheckpointList,
    CheckpointListParams, ClientKind, CodeRepoMap, CodeRepoMapParams, CodeSearch, CodeSearchParams,
    ContentPart, DaemonDoctor, EmptyParams, EventsSubscribe, EventsSubscribeParams, HwSnapshot,
    ModelListInstalled, ModelRecommend, ModelRecommendParams, RuntimeList, RuntimeLogs,
    RuntimeStart, RuntimeStartParams, RuntimeStatus, RuntimeStop, SessionCreate,
    SessionCreateParams, SessionList, SessionListParams, SessionMode, TurnSubmit, TurnSubmitParams,
};
use clap::{Args, Parser, Subcommand, ValueEnum};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use ulid::Ulid;

/// Top-level `axvel` CLI arguments.
#[derive(Debug, Parser)]
#[command(name = "axvel", about = "Axvel local-first AI coding CLI", version)]
pub struct Cli {
    /// Override Axvel state root (defaults to AXVEL_HOME or ~/.axvel).
    #[arg(long, global = true, env = "AXVEL_HOME")]
    pub home: Option<PathBuf>,

    /// Daemon IPC socket/pipe name.
    #[arg(long, global = true)]
    pub socket_name: Option<String>,

    /// Run an embedded in-process daemon for this invocation without needing `axveld`.
    #[arg(long, global = true)]
    pub ephemeral: bool,

    /// Target workspace directory (defaults to current working directory).
    #[arg(long, global = true)]
    pub workspace: Option<PathBuf>,

    /// Emit machine-readable JSON / NDJSON output.
    #[arg(long, global = true)]
    pub json: bool,

    /// Optional OpenAI-compatible base URL when running `--ephemeral`.
    #[arg(long, global = true, env = "AXVEL_OPENAI_BASE_URL")]
    pub openai_base_url: Option<String>,

    /// Optional model name override for `--ephemeral` or session profile.
    #[arg(long, global = true, env = "AXVEL_MODEL")]
    pub model: Option<String>,

    /// Optional API key for `--openai-base-url`.
    #[arg(long, global = true, env = "OPENAI_API_KEY")]
    pub openai_api_key: Option<String>,

    /// Subcommand to execute.
    #[command(subcommand)]
    pub command: Commands,
}

/// Supported CLI subcommands.
#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Run daemon + hardware diagnostics.
    Doctor,
    /// Print the host hardware probe snapshot.
    Hw,
    /// Run a single headless agent turn (`axvel exec "<prompt>"`).
    Exec(ExecArgs),
    /// Start an interactive multi-turn REPL session.
    Repl(ReplArgs),
    /// Inspect installed models and hardware-ranked recommendations.
    Models {
        #[command(subcommand)]
        action: ModelsCommand,
    },
    /// Inspect or control local inference sidecar runtimes.
    Runtime {
        #[command(subcommand)]
        action: RuntimeCommand,
    },
    /// Inspect workspace repo map or run ripgrep search via the daemon.
    Code {
        #[command(subcommand)]
        action: CodeCommand,
    },
}

/// Execution mode flag.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ModeArg {
    Auto,
    Direct,
    Plan,
}

impl From<ModeArg> for SessionMode {
    fn from(value: ModeArg) -> Self {
        match value {
            ModeArg::Auto => Self::Auto,
            ModeArg::Direct => Self::Direct,
            ModeArg::Plan => Self::Plan,
        }
    }
}

/// Approval handling policy flag.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ApprovePolicyArg {
    Strict,
    Ci,
    Auto,
}

impl From<ApprovePolicyArg> for ApprovePolicy {
    fn from(value: ApprovePolicyArg) -> Self {
        match value {
            ApprovePolicyArg::Strict => Self::Strict,
            ApprovePolicyArg::Ci => Self::Ci,
            ApprovePolicyArg::Auto => Self::Auto,
        }
    }
}

/// Arguments for `axvel exec`.
#[derive(Debug, Args)]
pub struct ExecArgs {
    /// User prompt to execute.
    pub prompt: String,
    /// Execution mode (`auto`, `direct`, or `plan`).
    #[arg(long, value_enum, default_value_t = ModeArg::Auto)]
    pub mode: ModeArg,
    /// Approval policy (`strict`, `ci`, or `auto`).
    #[arg(long, value_enum, default_value_t = ApprovePolicyArg::Strict)]
    pub approve_policy: ApprovePolicyArg,
}

/// Arguments for `axvel repl`.
#[derive(Debug, Args)]
pub struct ReplArgs {
    /// Execution mode (`auto`, `direct`, or `plan`).
    #[arg(long, value_enum, default_value_t = ModeArg::Auto)]
    pub mode: ModeArg,
    /// Resume an existing session ID instead of creating a new one.
    #[arg(long)]
    pub session: Option<String>,
    /// Approval policy (`strict`, `ci`, or `auto`).
    #[arg(long, value_enum, default_value_t = ApprovePolicyArg::Strict)]
    pub approve_policy: ApprovePolicyArg,
}

/// Subcommands under `axvel models`.
#[derive(Debug, Subcommand)]
pub enum ModelsCommand {
    /// List locally installed models recorded in SQLite.
    List,
    /// Recommend catalog models ranked for the host hardware.
    Recommend {
        /// Filter by model role (`general`, `coder`, `router`).
        #[arg(long)]
        role: Option<String>,
        /// Target context length in tokens.
        #[arg(long, default_value_t = 8192)]
        ctx: u32,
    },
}

/// Subcommands under `axvel runtime`.
#[derive(Debug, Subcommand)]
pub enum RuntimeCommand {
    /// List supported local runtimes from the registry manifest.
    List,
    /// Query current supervised runtime status.
    Status,
    /// Fetch recent runtime stdout/stderr log lines.
    Logs,
    /// Start a local inference runtime sidecar.
    Start {
        /// Runtime ID (`llama-server` or `ovms`).
        id: String,
        /// Path to the model file or OpenVINO IR directory.
        #[arg(long)]
        model_path: PathBuf,
        /// Optional explicit path to the runtime binary.
        #[arg(long)]
        binary_path: Option<PathBuf>,
        /// Optional model name.
        #[arg(long)]
        model_id: Option<String>,
        /// Context size (`--ctx-size`).
        #[arg(long)]
        ctx_size: Option<u32>,
        /// Requested KV cache profile (`f16`, `q8_0`, `q4_0`, `turbo4`, `turbo3`).
        #[arg(long)]
        profile: Option<String>,
    },
    /// Stop the running local inference sidecar.
    Stop,
}

/// Subcommands under `axvel code`.
#[derive(Debug, Subcommand)]
pub enum CodeCommand {
    /// Render a PageRank repository symbol map.
    RepoMap {
        /// Token budget.
        #[arg(long, default_value_t = 2048)]
        budget: usize,
        /// Focus paths to seed PageRank.
        #[arg(long)]
        focus: Vec<PathBuf>,
    },
    /// Search workspace files with ripgrep regex.
    Search {
        /// Regex or literal pattern.
        pattern: String,
        /// Optional glob filter.
        #[arg(long)]
        glob: Option<String>,
        /// Case-insensitive match.
        #[arg(short = 'i', long)]
        case_insensitive: bool,
    },
}

struct EphemeralHandle {
    service: Arc<DaemonService>,
    server_task: JoinHandle<()>,
}

impl EphemeralHandle {
    async fn shutdown(self) {
        self.service.shutdown().await;
        let _ = self.server_task.await;
    }
}

/// Execute the parsed CLI command.
pub async fn run(cli: Cli) -> anyhow::Result<()> {
    let workspace = match cli.workspace.clone() {
        Some(ws) => ws,
        None => std::env::current_dir().context("resolve current directory")?,
    };
    let paths = match cli.home.clone() {
        Some(root) => AxvelPaths::from_root(root),
        None => AxvelPaths::resolve().context("resolve Axvel home")?,
    };

    let client_kind = match cli.command {
        Commands::Exec(_) => ClientKind::Exec,
        _ => ClientKind::Cli,
    };

    let approve_policy = match &cli.command {
        Commands::Exec(a) => a.approve_policy.into(),
        Commands::Repl(a) => a.approve_policy.into(),
        _ => ApprovePolicy::Strict,
    };

    let (client, mut events, ephemeral) =
        connect_client(&cli, &paths, &workspace, client_kind, approve_policy).await?;

    let res = dispatch_command(&cli, &workspace, &client, &mut events).await;

    if let Some(eph) = ephemeral {
        eph.shutdown().await;
    }

    res
}

async fn connect_client(
    cli: &Cli,
    paths: &AxvelPaths,
    workspace: &Path,
    client_kind: ClientKind,
    approve_policy: ApprovePolicy,
) -> anyhow::Result<(
    IpcClient,
    mpsc::Receiver<EventEnvelope>,
    Option<EphemeralHandle>,
)> {
    if cli.ephemeral {
        paths.ensure_dirs().context("create Axvel directories")?;
        let config =
            AxvelConfig::load(paths, Some(workspace), None).context("load Axvel configuration")?;

        let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));
        if let Some(ref base_url) = cli.openai_base_url {
            let model = cli.model.clone().unwrap_or_else(|| "default".to_owned());
            let provider = Arc::new(OpenAiCompatProvider::new(OpenAiCompatConfig {
                id: "openai-compat".to_owned(),
                base_url: base_url.clone(),
                api_key: cli.openai_api_key.clone(),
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
                    base_url: Some(base_url.clone()),
                    key_ref: None,
                    is_local: true,
                    default_model: Some(model.clone()),
                    models: vec![model],
                },
                provider,
            );
        }

        let socket_name = format!("ephemeral-{}", Ulid::generate());
        let service = Arc::new(
            DaemonService::new(
                paths.clone(),
                config,
                DaemonOptions {
                    router: Some(router),
                    secrets: None,
                    policy: PolicyConfig {
                        approve_policy,
                        rules: Vec::new(),
                    },
                    workspace: Some(workspace.to_path_buf()),
                    socket_name: Some(socket_name.clone()),
                    in_memory_store: false,
                },
            )
            .await
            .context("start ephemeral daemon service")?,
        );

        let token = AuthToken::generate();
        let endpoint = IpcEndpoint::from_runtime_dir(&paths.run_dir(), &socket_name);
        let (server, bound_ep, bound_tok) = service
            .bind_ipc(Some(endpoint), Some(token))
            .context("bind ephemeral IPC server")?;
        let shutdown = service.shutdown_token().clone();
        let server_task = tokio::spawn(async move {
            let _ = server.serve(shutdown).await;
        });

        let (client, events) = IpcClient::connect(&bound_ep, &bound_tok, client_kind)
            .await
            .context("connect to ephemeral daemon")?;
        return Ok((
            client,
            events,
            Some(EphemeralHandle {
                service,
                server_task,
            }),
        ));
    }

    let config = AxvelConfig::load(paths, Some(workspace), None).unwrap_or_default();
    let socket_name = cli.socket_name.clone().unwrap_or(config.daemon.socket_name);
    let endpoint = IpcEndpoint::from_runtime_dir(&paths.run_dir(), &socket_name);
    let token = read_token(&paths.auth_token_file()).with_context(|| {
        format!(
            "failed to read daemon auth token at '{}' (is `axveld` running? or pass `--ephemeral`)",
            paths.auth_token_file().display()
        )
    })?;
    let (client, events) = IpcClient::connect(&endpoint, &token, client_kind)
        .await
        .with_context(|| {
            format!(
                "failed to connect to axveld at '{}' (pass `--ephemeral` to run in-process)",
                endpoint.display_name()
            )
        })?;
    Ok((client, events, None))
}

async fn dispatch_command(
    cli: &Cli,
    workspace: &Path,
    client: &IpcClient,
    events: &mut mpsc::Receiver<EventEnvelope>,
) -> anyhow::Result<()> {
    match &cli.command {
        Commands::Doctor => {
            let doc = client.call::<DaemonDoctor>(EmptyParams {}).await?;
            let hw = client.call::<HwSnapshot>(EmptyParams {}).await?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "doctor": doc,
                        "hardware": hw,
                    }))?
                );
            } else {
                println!(
                    "Axvel Doctor: {}",
                    if doc.healthy { "HEALTHY" } else { "UNHEALTHY" }
                );
                for check in &doc.checks {
                    println!(
                        "  [{}] {}: {}",
                        if check.ok { "OK" } else { "FAIL" },
                        check.name,
                        check.message
                    );
                }
                println!();
                print_hw_summary(&hw);
            }
            if !doc.healthy {
                bail!("one or more doctor checks failed");
            }
        }
        Commands::Hw => {
            let hw = client.call::<HwSnapshot>(EmptyParams {}).await?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&hw)?);
            } else {
                print_hw_summary(&hw);
            }
        }
        Commands::Exec(args) => {
            run_exec(cli, workspace, client, events, args).await?;
        }
        Commands::Repl(args) => {
            run_repl(cli, workspace, client, events, args).await?;
        }
        Commands::Models { action } => match action {
            ModelsCommand::List => {
                let res = client.call::<ModelListInstalled>(EmptyParams {}).await?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&res)?);
                } else if res.models.is_empty() {
                    println!("No installed models registered.");
                } else {
                    for m in res.models {
                        println!(
                            "{}  {} / {}  ({} MB, {})",
                            m.id,
                            m.repo,
                            m.file,
                            m.bytes / (1024 * 1024),
                            m.quant.as_deref().unwrap_or(&m.format)
                        );
                    }
                }
            }
            ModelsCommand::Recommend { role, ctx } => {
                let res = client
                    .call::<ModelRecommend>(ModelRecommendParams {
                        role: role.clone(),
                        ctx: Some(*ctx),
                    })
                    .await?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&res)?);
                } else {
                    for r in res.recommendations {
                        println!(
                            "{:<26} role={:<8} quant={:<8} verdict={:<13} req={:.2} GiB / budget={:.2} GiB ({:.0}%)",
                            r.id,
                            r.role,
                            r.quant,
                            r.verdict,
                            r.total_required_bytes as f64 / 1_073_741_824.0,
                            r.budget_bytes as f64 / 1_073_741_824.0,
                            r.utilization * 100.0
                        );
                    }
                }
            }
        },
        Commands::Runtime { action } => match action {
            RuntimeCommand::List => {
                let res = client.call::<RuntimeList>(EmptyParams {}).await?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&res)?);
                } else {
                    for rt in res.runtimes {
                        println!(
                            "{:<14} ({}) backends=[{}] - {}",
                            rt.id,
                            rt.binary_name,
                            rt.supported_backends.join(","),
                            rt.description
                        );
                    }
                }
            }
            RuntimeCommand::Status => {
                let res = client.call::<RuntimeStatus>(EmptyParams {}).await?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&res)?);
                } else {
                    println!(
                        "state={} url={} kv={}",
                        res.state,
                        res.base_url.as_deref().unwrap_or("-"),
                        res.effective_kv_profile.as_deref().unwrap_or("-")
                    );
                }
            }
            RuntimeCommand::Logs => {
                let res = client.call::<RuntimeLogs>(EmptyParams {}).await?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&res)?);
                } else {
                    for line in res.lines {
                        println!("{line}");
                    }
                }
            }
            RuntimeCommand::Start {
                id,
                model_path,
                binary_path,
                model_id,
                ctx_size,
                profile,
            } => {
                let res = client
                    .call::<RuntimeStart>(RuntimeStartParams {
                        id: id.clone(),
                        binary_path: binary_path.clone(),
                        model_path: model_path.clone(),
                        model_id: model_id.clone(),
                        ctx_size: *ctx_size,
                        profile: profile.clone(),
                    })
                    .await?;
                println!("{}", serde_json::to_string_pretty(&res)?);
            }
            RuntimeCommand::Stop => {
                let res = client.call::<RuntimeStop>(EmptyParams {}).await?;
                println!("{}", serde_json::to_string_pretty(&res)?);
            }
        },
        Commands::Code { action } => match action {
            CodeCommand::RepoMap { budget, focus } => {
                let res = client
                    .call::<CodeRepoMap>(CodeRepoMapParams {
                        workspace: workspace.to_path_buf(),
                        focus: focus.clone(),
                        budget: Some(*budget),
                    })
                    .await?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&res)?);
                } else {
                    println!("Indexed {} files:\n{}", res.file_count, res.repo_map);
                }
            }
            CodeCommand::Search {
                pattern,
                glob,
                case_insensitive,
            } => {
                let res = client
                    .call::<CodeSearch>(CodeSearchParams {
                        workspace: workspace.to_path_buf(),
                        pattern: pattern.clone(),
                        glob: glob.clone(),
                        case_insensitive: *case_insensitive,
                        max_matches: Some(100),
                    })
                    .await?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&res)?);
                } else {
                    for m in res.matches {
                        println!("{}:{}: {}", m.path.display(), m.line, m.text);
                    }
                }
            }
        },
    }
    Ok(())
}

async fn run_exec(
    cli: &Cli,
    workspace: &Path,
    client: &IpcClient,
    events: &mut mpsc::Receiver<EventEnvelope>,
    args: &ExecArgs,
) -> anyhow::Result<()> {
    let session = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: workspace.to_path_buf(),
            mode: args.mode.into(),
            title: Some("axvel exec".to_owned()),
            profile: cli.model.clone(),
        })
        .await?;

    let _sub = client
        .call::<EventsSubscribe>(EventsSubscribeParams {
            topics: Vec::new(),
            session_id: Some(session.id.clone()),
            since_seq: Some(0),
        })
        .await?;

    let _turn = client
        .call::<TurnSubmit>(TurnSubmitParams {
            session_id: session.id.clone(),
            input: vec![ContentPart::Text {
                text: args.prompt.clone(),
            }],
        })
        .await?;

    stream_turn_events(
        client,
        events,
        &session.id,
        cli.json,
        args.approve_policy.into(),
        false,
    )
    .await
}

async fn run_repl(
    cli: &Cli,
    workspace: &Path,
    client: &IpcClient,
    events: &mut mpsc::Receiver<EventEnvelope>,
    args: &ReplArgs,
) -> anyhow::Result<()> {
    let mut mode: SessionMode = args.mode.into();
    let session = match &args.session {
        Some(raw) => {
            let sid: SessionId = raw.parse()?;
            let sessions = client
                .call::<SessionList>(SessionListParams { workspace: None })
                .await?;
            sessions
                .sessions
                .into_iter()
                .find(|s| s.id == sid)
                .ok_or_else(|| anyhow::anyhow!("session {sid} not found"))?
        }
        None => {
            client
                .call::<SessionCreate>(SessionCreateParams {
                    workspace: workspace.to_path_buf(),
                    mode,
                    title: Some("axvel repl".to_owned()),
                    profile: cli.model.clone(),
                })
                .await?
        }
    };

    let _sub = client
        .call::<EventsSubscribe>(EventsSubscribeParams {
            topics: Vec::new(),
            session_id: Some(session.id.clone()),
            since_seq: None,
        })
        .await?;

    println!(
        "Axvel REPL session {} ({:?}) — type /help or /quit",
        session.id, mode
    );

    let stdin = io::stdin();
    loop {
        print!("\naxvel> ");
        io::stdout().flush()?;
        let mut line = String::new();
        let n = stdin.lock().read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match trimmed {
            "/quit" | "/exit" => break,
            "/help" => {
                println!("Commands: /hw, /sessions, /checkpoints, /mode, /quit");
                continue;
            }
            "/hw" => {
                let hw = client.call::<HwSnapshot>(EmptyParams {}).await?;
                print_hw_summary(&hw);
                continue;
            }
            "/sessions" => {
                let res = client
                    .call::<SessionList>(SessionListParams { workspace: None })
                    .await?;
                for s in res.sessions {
                    println!("{}  {:?}  {}", s.id, s.mode, s.title);
                }
                continue;
            }
            "/checkpoints" => {
                let res = client
                    .call::<CheckpointList>(CheckpointListParams {
                        session_id: session.id.clone(),
                    })
                    .await?;
                for cp in res.checkpoints {
                    println!("{}  kind={}  seq={}", cp.id, cp.kind, cp.msg_seq);
                }
                continue;
            }
            "/mode" => {
                mode = match mode {
                    SessionMode::Auto | SessionMode::Direct => SessionMode::Plan,
                    _ => SessionMode::Auto,
                };
                println!("Local mode indicator: {mode:?}");
                continue;
            }
            _ => {}
        }

        let _turn = client
            .call::<TurnSubmit>(TurnSubmitParams {
                session_id: session.id.clone(),
                input: vec![ContentPart::Text {
                    text: trimmed.to_owned(),
                }],
            })
            .await?;

        if let Err(err) = stream_turn_events(
            client,
            events,
            &session.id,
            cli.json,
            args.approve_policy.into(),
            true,
        )
        .await
        {
            eprintln!("Turn error: {err}");
        }
    }
    Ok(())
}

async fn stream_turn_events(
    client: &IpcClient,
    events: &mut mpsc::Receiver<EventEnvelope>,
    session_id: &SessionId,
    json_mode: bool,
    approve_policy: ApprovePolicy,
    interactive: bool,
) -> anyhow::Result<()> {
    while let Some(ev) = events.recv().await {
        if ev.session_id.as_ref() != Some(session_id) {
            continue;
        }
        if json_mode {
            println!("{}", serde_json::to_string(&ev)?);
        }

        match ev.topic {
            EventTopic::MessageDelta => {
                if !json_mode
                    && let Ok(d) = serde_json::from_value::<MessageDeltaData>(ev.data.clone())
                {
                    print!("{}", d.text);
                    let _ = io::stdout().flush();
                }
            }
            EventTopic::ToolStarted => {
                if !json_mode
                    && let Ok(d) = serde_json::from_value::<ToolStartedData>(ev.data.clone())
                {
                    eprintln!("\n[tool:{}] {}", d.name, d.args);
                }
            }
            EventTopic::ToolFinished => {
                if !json_mode
                    && let Ok(d) = serde_json::from_value::<ToolFinishedData>(ev.data.clone())
                {
                    eprintln!("[tool:{}] {}", if d.ok { "ok" } else { "err" }, d.summary);
                }
            }
            EventTopic::ApprovalRequested => {
                if let Ok(req) = serde_json::from_value::<ApprovalRequestedData>(ev.data.clone()) {
                    let (decision, scope) = if interactive {
                        prompt_user_approval(&req)?
                    } else {
                        match approve_policy {
                            ApprovePolicy::Auto | ApprovePolicy::Ci => {
                                (ApprovalDecision::Allow, ApprovalScope::Once)
                            }
                            ApprovePolicy::Strict => (ApprovalDecision::Deny, ApprovalScope::Once),
                        }
                    };
                    client
                        .call::<ApprovalRespond>(ApprovalRespondParams {
                            request_id: req.request_id,
                            decision,
                            scope,
                            edited_args: None,
                        })
                        .await?;
                }
            }
            EventTopic::TurnCompleted => {
                if !json_mode {
                    println!();
                }
                return Ok(());
            }
            EventTopic::TurnFailed => {
                let msg = serde_json::from_value::<TurnFailedData>(ev.data)
                    .map(|d| d.error)
                    .unwrap_or_else(|_| "turn failed".to_owned());
                if !json_mode {
                    eprintln!("\n[turn failed] {msg}");
                }
                bail!("{msg}");
            }
            _ => {}
        }
    }
    bail!("event stream closed before turn finished")
}

fn prompt_user_approval(
    req: &ApprovalRequestedData,
) -> anyhow::Result<(ApprovalDecision, ApprovalScope)> {
    eprintln!(
        "\nApproval required ({:?} risk) for `{}`: {}\n  args: {}",
        req.risk, req.tool, req.reason, req.args
    );
    eprint!("Allow? [a]llow once / [s]ession / [p]roject / [d]eny: ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(match answer.trim().to_ascii_lowercase().as_str() {
        "a" | "allow" | "y" | "yes" => (ApprovalDecision::Allow, ApprovalScope::Once),
        "s" | "session" => (ApprovalDecision::Allow, ApprovalScope::Session),
        "p" | "project" => (ApprovalDecision::Allow, ApprovalScope::Project),
        _ => (ApprovalDecision::Deny, ApprovalScope::Once),
    })
}

fn print_hw_summary(hw: &HardwareSnapshot) {
    println!("Host Hardware ({} / {}):", hw.os, hw.arch);
    println!(
        "  CPU: {} ({} physical / {} logical cores, avx2={}, avx512f={}, neon={})",
        hw.cpu.brand,
        hw.cpu
            .physical_cores
            .map(|c| c.to_string())
            .unwrap_or_else(|| "?".to_owned()),
        hw.cpu.logical_cores,
        hw.cpu.simd.avx2,
        hw.cpu.simd.avx512f,
        hw.cpu.simd.neon
    );
    println!(
        "  RAM: {:.2} GiB available / {:.2} GiB total",
        hw.memory.available_bytes as f64 / 1_073_741_824.0,
        hw.memory.total_bytes as f64 / 1_073_741_824.0
    );
    for gpu in &hw.gpus {
        println!(
            "  GPU[{}]: {} ({:?}, vram={:.2} GiB, shared={:.2} GiB)",
            gpu.index,
            gpu.name,
            gpu.vendor,
            gpu.vram_total_bytes as f64 / 1_073_741_824.0,
            gpu.shared_memory_bytes as f64 / 1_073_741_824.0
        );
    }
    for npu in &hw.npus {
        println!("  NPU: {} ({:?})", npu.name, npu.vendor);
    }
    println!("  Recommended backend: {:?}", hw.recommended_backend);
}
