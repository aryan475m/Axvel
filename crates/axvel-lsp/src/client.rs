//! Single language-server client handling LSP lifecycle, diagnostics, and definition queries.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use axvel_protocol::events::{DiagnosticItem, DiagnosticSeverity};
use lsp_types::{
    ClientCapabilities, Diagnostic, DiagnosticClientCapabilities, DiagnosticServerCapabilities,
    DidChangeTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    DocumentDiagnosticParams, DocumentDiagnosticReport, DocumentDiagnosticReportResult,
    GotoCapability, GotoDefinitionParams, GotoDefinitionResponse, InitializeParams,
    InitializeResult, InitializedParams, NumberOrString, Position,
    PublishDiagnosticsClientCapabilities, PublishDiagnosticsParams, TextDocumentClientCapabilities,
    TextDocumentContentChangeEvent, TextDocumentIdentifier, TextDocumentItem,
    TextDocumentPositionParams, TextDocumentSyncClientCapabilities, Uri,
    VersionedTextDocumentIdentifier, WorkspaceClientCapabilities, WorkspaceFolder,
};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc, oneshot};
use tokio::task::JoinHandle;
use tracing::debug;

use crate::error::LspError;
use crate::registry::LspRegistry;
use crate::transport::{LspTransport, LspWriter};

const DEFAULT_SETTLE_WINDOW_MS: u64 = 120;
const DEFAULT_INIT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

/// Resolved go-to-definition target location (1-based coordinates).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionLocation {
    /// Workspace-relative (or normalized) file path.
    pub file: String,
    /// 1-based start line.
    pub line: u32,
    /// 1-based start column.
    pub col: u32,
}

type PendingRequests = Arc<StdMutex<HashMap<i64, oneshot::Sender<Result<Value, LspError>>>>>;

enum OutboundMessage {
    Payload(Value),
    ExitAndStop(Value),
}

#[derive(Default)]
struct DiagnosticsState {
    by_uri: BTreeMap<String, Vec<DiagnosticItem>>,
    generation: u64,
}

/// Asynchronous LSP client managing one running language server instance.
pub struct LspClient {
    workspace_root: PathBuf,
    language_id: String,
    next_id: AtomicI64,
    tx_out: mpsc::UnboundedSender<OutboundMessage>,
    pending: PendingRequests,
    doc_versions: StdMutex<HashMap<String, i32>>,
    diagnostics: Arc<StdMutex<DiagnosticsState>>,
    diag_notify: Arc<Notify>,
    supports_pull_diagnostics: AtomicBool,
    alive: Arc<AtomicBool>,
    last_error: Arc<StdMutex<Option<String>>>,
    reader_task: AsyncMutex<Option<JoinHandle<()>>>,
    writer_task: AsyncMutex<Option<JoinHandle<()>>>,
    child: AsyncMutex<Option<tokio::process::Child>>,
    request_counter: AtomicU64,
}

impl LspClient {
    /// Spawn an external language server binary and complete the `initialize` -> `initialized` handshake.
    pub async fn spawn(
        workspace_root: PathBuf,
        language_id: impl Into<String>,
        command: &Path,
        args: &[String],
    ) -> Result<Self, LspError> {
        let transport = LspTransport::spawn(command, args, &workspace_root)?;
        Self::start_from_transport(workspace_root, language_id, transport, DEFAULT_INIT_TIMEOUT)
            .await
    }

    /// Attach to an existing [`LspTransport`] (e.g. an in-process duplex stream) and complete initialization.
    pub async fn start_from_transport(
        workspace_root: PathBuf,
        language_id: impl Into<String>,
        transport: LspTransport,
        init_timeout: Duration,
    ) -> Result<Self, LspError> {
        let workspace_root = strip_windows_verbatim(
            &fs::canonicalize(&workspace_root).unwrap_or_else(|_| workspace_root.clone()),
        );
        let language_id = language_id.into();

        let (tx_out, mut rx_out) = mpsc::unbounded_channel::<OutboundMessage>();
        let pending: PendingRequests = Arc::new(StdMutex::new(HashMap::new()));
        let diagnostics = Arc::new(StdMutex::new(DiagnosticsState::default()));
        let diag_notify = Arc::new(Notify::new());
        let alive = Arc::new(AtomicBool::new(true));
        let last_error = Arc::new(StdMutex::new(None));

        let mut writer: LspWriter = transport.writer;
        let alive_w = Arc::clone(&alive);
        let err_w = Arc::clone(&last_error);
        let writer_task = tokio::spawn(async move {
            while let Some(item) = rx_out.recv().await {
                let (msg, stop_after) = match item {
                    OutboundMessage::Payload(v) => (v, false),
                    OutboundMessage::ExitAndStop(v) => (v, true),
                };
                if let Err(err) = writer.write_message(&msg).await {
                    if let Ok(mut guard) = err_w.lock() {
                        *guard = Some(err.to_string());
                    }
                    alive_w.store(false, Ordering::SeqCst);
                    break;
                }
                if stop_after {
                    break;
                }
            }
        });

        let mut reader = transport.reader;
        let pending_r = Arc::clone(&pending);
        let diag_r = Arc::clone(&diagnostics);
        let notify_r = Arc::clone(&diag_notify);
        let tx_r = tx_out.clone();
        let ws_r = workspace_root.clone();
        let alive_r = Arc::clone(&alive);
        let err_r = Arc::clone(&last_error);

        let reader_task = tokio::spawn(async move {
            loop {
                match reader.read_message().await {
                    Ok(Some(msg)) => {
                        handle_incoming_message(msg, &ws_r, &pending_r, &diag_r, &notify_r, &tx_r);
                    }
                    Ok(None) => break,
                    Err(err) => {
                        if let Ok(mut guard) = err_r.lock() {
                            *guard = Some(err.to_string());
                        }
                        break;
                    }
                }
            }
            alive_r.store(false, Ordering::SeqCst);
            if let Ok(mut guard) = pending_r.lock() {
                for (_, tx) in guard.drain() {
                    let _ = tx.send(Err(LspError::Closed));
                }
            }
            notify_r.notify_waiters();
        });

        let client = Self {
            workspace_root,
            language_id,
            next_id: AtomicI64::new(1),
            tx_out,
            pending,
            doc_versions: StdMutex::new(HashMap::new()),
            diagnostics,
            diag_notify,
            supports_pull_diagnostics: AtomicBool::new(false),
            alive,
            last_error,
            reader_task: AsyncMutex::new(Some(reader_task)),
            writer_task: AsyncMutex::new(Some(writer_task)),
            child: AsyncMutex::new(transport.child),
            request_counter: AtomicU64::new(0),
        };

        if let Err(err) = client.initialize(init_timeout).await {
            client.shutdown().await;
            return Err(err);
        }
        Ok(client)
    }

    async fn initialize(&self, timeout: Duration) -> Result<(), LspError> {
        let ws_uri = path_to_uri(&self.workspace_root)?;
        let ws_name = self
            .workspace_root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workspace")
            .to_owned();

        let params = InitializeParams {
            process_id: Some(std::process::id()),
            workspace_folders: Some(vec![WorkspaceFolder {
                uri: ws_uri,
                name: ws_name,
            }]),
            capabilities: ClientCapabilities {
                workspace: Some(WorkspaceClientCapabilities {
                    configuration: Some(true),
                    workspace_folders: Some(true),
                    ..WorkspaceClientCapabilities::default()
                }),
                text_document: Some(TextDocumentClientCapabilities {
                    synchronization: Some(TextDocumentSyncClientCapabilities {
                        did_save: Some(true),
                        dynamic_registration: Some(false),
                        will_save: Some(false),
                        will_save_wait_until: Some(false),
                    }),
                    publish_diagnostics: Some(PublishDiagnosticsClientCapabilities {
                        related_information: Some(false),
                        version_support: Some(true),
                        ..PublishDiagnosticsClientCapabilities::default()
                    }),
                    diagnostic: Some(DiagnosticClientCapabilities {
                        dynamic_registration: Some(false),
                        related_document_support: Some(false),
                    }),
                    definition: Some(GotoCapability {
                        dynamic_registration: Some(false),
                        link_support: Some(true),
                    }),
                    ..TextDocumentClientCapabilities::default()
                }),
                ..ClientCapabilities::default()
            },
            ..InitializeParams::default()
        };

        let result_val = self
            .send_request("initialize", serde_json::to_value(params)?, timeout)
            .await?;
        let init_result: InitializeResult = serde_json::from_value(result_val)?;

        let has_pull = matches!(
            init_result.capabilities.diagnostic_provider,
            Some(
                DiagnosticServerCapabilities::Options(_)
                    | DiagnosticServerCapabilities::RegistrationOptions(_)
            )
        );
        self.supports_pull_diagnostics
            .store(has_pull, Ordering::SeqCst);

        let initialized_params = serde_json::to_value(InitializedParams {})?;
        self.send_notification("initialized", initialized_params)?;
        Ok(())
    }

    /// Return whether the underlying transport/process is still alive.
    #[must_use]
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Return the workspace root attached to this client.
    #[must_use]
    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    /// Return the language identifier handled by this client.
    #[must_use]
    pub fn language_id(&self) -> &str {
        &self.language_id
    }

    /// Return the last recorded transport/server error, if any.
    #[must_use]
    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|g| g.clone())
    }

    /// Notify the language server of an updated file on disk (`didOpen`/`didChange` + `didSave`)
    /// and wait briefly (up to `timeout`) for fresh diagnostics.
    pub async fn notify_file_changed_and_wait(
        &self,
        path: &Path,
        timeout: Duration,
    ) -> Result<Vec<DiagnosticItem>, LspError> {
        if !self.is_alive() {
            return Err(LspError::Closed);
        }

        let abs = resolve_abs_path(&self.workspace_root, path);
        let uri = path_to_uri(&abs)?;
        let uri_key = uri.to_string();
        let text = tokio::fs::read_to_string(&abs).await?;

        let start_gen = self.diagnostics.lock().map(|g| g.generation).unwrap_or(0);

        let is_first_open = {
            let mut versions = self
                .doc_versions
                .lock()
                .map_err(|_| LspError::Protocol("doc version lock poisoned".to_owned()))?;
            if let Some(ver) = versions.get_mut(&uri_key) {
                *ver += 1;
                (false, *ver)
            } else {
                versions.insert(uri_key.clone(), 1);
                (true, 1)
            }
        };

        if is_first_open.0 {
            let lsp_lang = LspRegistry::lsp_language_id_for_path(&abs)
                .unwrap_or(&self.language_id)
                .to_owned();
            let open_params = DidOpenTextDocumentParams {
                text_document: TextDocumentItem {
                    uri: uri.clone(),
                    language_id: lsp_lang,
                    version: is_first_open.1,
                    text: text.clone(),
                },
            };
            self.send_notification("textDocument/didOpen", serde_json::to_value(open_params)?)?;
        } else {
            let change_params = DidChangeTextDocumentParams {
                text_document: VersionedTextDocumentIdentifier {
                    uri: uri.clone(),
                    version: is_first_open.1,
                },
                content_changes: vec![TextDocumentContentChangeEvent {
                    range: None,
                    range_length: None,
                    text: text.clone(),
                }],
            };
            self.send_notification(
                "textDocument/didChange",
                serde_json::to_value(change_params)?,
            )?;
        }

        let save_params = DidSaveTextDocumentParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            text: Some(text),
        };
        self.send_notification("textDocument/didSave", serde_json::to_value(save_params)?)?;

        let deadline = tokio::time::Instant::now() + timeout;

        if self.supports_pull_diagnostics.load(Ordering::SeqCst) {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if !remaining.is_zero() {
                let pull_params = DocumentDiagnosticParams {
                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                    identifier: None,
                    previous_result_id: None,
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                if let Ok(val) = self
                    .send_request(
                        "textDocument/diagnostic",
                        serde_json::to_value(pull_params)?,
                        remaining,
                    )
                    .await
                    && let Ok(DocumentDiagnosticReportResult::Report(
                        DocumentDiagnosticReport::Full(full),
                    )) = serde_json::from_value::<DocumentDiagnosticReportResult>(val)
                {
                    let items = normalize_diagnostics(
                        &self.workspace_root,
                        &uri,
                        &full.full_document_diagnostic_report.items,
                    );
                    if let Ok(mut guard) = self.diagnostics.lock() {
                        guard.by_uri.insert(uri_key.clone(), items);
                        guard.generation = guard.generation.saturating_add(1);
                    }
                    return Ok(self.diagnostics(Some(&abs)));
                }
            }
        }

        // Wait for `publishDiagnostics` notification to advance `generation`, then allow a brief settle window.
        let mut saw_update = false;
        while tokio::time::Instant::now() < deadline {
            let current_gen = self
                .diagnostics
                .lock()
                .map(|g| g.generation)
                .unwrap_or(start_gen);
            if current_gen > start_gen {
                saw_update = true;
                break;
            }
            if !self.is_alive() {
                break;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if tokio::time::timeout(remaining, self.diag_notify.notified())
                .await
                .is_err()
            {
                break;
            }
        }

        if saw_update {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let settle = remaining.min(Duration::from_millis(DEFAULT_SETTLE_WINDOW_MS));
            if !settle.is_zero() {
                tokio::time::sleep(settle).await;
            }
        }

        Ok(self.diagnostics(Some(&abs)))
    }

    /// Query `textDocument/definition` for 1-based `(line, col)`.
    pub async fn definition(
        &self,
        path: &Path,
        line: u32,
        col: u32,
    ) -> Result<Vec<DefinitionLocation>, LspError> {
        let abs = resolve_abs_path(&self.workspace_root, path);
        let uri = path_to_uri(&abs)?;
        let uri_key = uri.to_string();

        // Ensure the document has been opened at least once before requesting definition.
        let needs_open = self
            .doc_versions
            .lock()
            .map(|v| !v.contains_key(&uri_key))
            .unwrap_or(false);
        if needs_open && abs.is_file() {
            let _ = self
                .notify_file_changed_and_wait(&abs, Duration::from_millis(100))
                .await;
        }

        let params = GotoDefinitionParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri },
                position: Position {
                    line: line.saturating_sub(1),
                    character: col.saturating_sub(1),
                },
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };

        let val = self
            .send_request(
                "textDocument/definition",
                serde_json::to_value(params)?,
                DEFAULT_REQUEST_TIMEOUT,
            )
            .await?;

        if val.is_null() {
            return Ok(Vec::new());
        }

        let resp: GotoDefinitionResponse = serde_json::from_value(val)?;
        let mut out = Vec::new();
        match resp {
            GotoDefinitionResponse::Scalar(loc) => {
                out.push(definition_from_location(&self.workspace_root, &loc));
            }
            GotoDefinitionResponse::Array(locs) => {
                for loc in locs {
                    out.push(definition_from_location(&self.workspace_root, &loc));
                }
            }
            GotoDefinitionResponse::Link(links) => {
                for link in links {
                    out.push(DefinitionLocation {
                        file: display_uri_path(&self.workspace_root, &link.target_uri),
                        line: link.target_selection_range.start.line + 1,
                        col: link.target_selection_range.start.character + 1,
                    });
                }
            }
        }
        Ok(out)
    }

    /// Return cached diagnostics for a single file or all files tracked by this client.
    #[must_use]
    pub fn diagnostics(&self, path: Option<&Path>) -> Vec<DiagnosticItem> {
        let Ok(guard) = self.diagnostics.lock() else {
            return Vec::new();
        };

        if let Some(target) = path {
            let abs = resolve_abs_path(&self.workspace_root, target);
            if let Ok(uri) = path_to_uri(&abs) {
                return guard
                    .by_uri
                    .get(&uri.to_string())
                    .cloned()
                    .unwrap_or_default();
            }
            let rel = normalize_display_path(&self.workspace_root, &abs);
            return guard
                .by_uri
                .values()
                .flat_map(|items| items.iter().filter(|d| d.file == rel).cloned())
                .collect();
        }

        guard
            .by_uri
            .values()
            .flat_map(|items| items.iter().cloned())
            .collect()
    }

    /// Return `(error_count, warning_count)` across all cached diagnostics in this client.
    #[must_use]
    pub fn diagnostic_counts(&self) -> (usize, usize) {
        let Ok(guard) = self.diagnostics.lock() else {
            return (0, 0);
        };
        count_diagnostics(guard.by_uri.values().flat_map(|v| v.iter()))
    }

    /// Perform a clean LSP `shutdown` -> `exit` sequence and terminate any managed child process.
    pub async fn shutdown(&self) {
        if self.is_alive() {
            let _ = self
                .send_request("shutdown", Value::Null, SHUTDOWN_TIMEOUT)
                .await;
            let exit_payload = json!({
                "jsonrpc": "2.0",
                "method": "exit",
                "params": Value::Null,
            });
            let _ = self.tx_out.send(OutboundMessage::ExitAndStop(exit_payload));
        }
        self.alive.store(false, Ordering::SeqCst);

        if let Some(mut handle) = self.writer_task.lock().await.take()
            && tokio::time::timeout(Duration::from_millis(300), &mut handle)
                .await
                .is_err()
        {
            handle.abort();
        }
        if let Some(handle) = self.reader_task.lock().await.take() {
            handle.abort();
        }
        if let Some(mut child) = self.child.lock().await.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }

    async fn send_request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, LspError> {
        if !self.is_alive() {
            return Err(LspError::Closed);
        }

        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.request_counter.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self
                .pending
                .lock()
                .map_err(|_| LspError::Protocol("pending map lock poisoned".to_owned()))?;
            guard.insert(id, tx);
        }

        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if self.tx_out.send(OutboundMessage::Payload(payload)).is_err() {
            if let Ok(mut guard) = self.pending.lock() {
                guard.remove(&id);
            }
            return Err(LspError::Closed);
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(LspError::Closed),
            Err(_) => {
                if let Ok(mut guard) = self.pending.lock() {
                    guard.remove(&id);
                }
                Err(LspError::Timeout)
            }
        }
    }

    fn send_notification(&self, method: &str, params: Value) -> Result<(), LspError> {
        if !self.is_alive() {
            return Err(LspError::Closed);
        }
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.tx_out
            .send(OutboundMessage::Payload(payload))
            .map_err(|_| LspError::Closed)
    }
}

fn handle_incoming_message(
    msg: Value,
    workspace_root: &Path,
    pending: &StdMutex<HashMap<i64, oneshot::Sender<Result<Value, LspError>>>>,
    diagnostics: &StdMutex<DiagnosticsState>,
    notify: &Notify,
    tx_out: &mpsc::UnboundedSender<OutboundMessage>,
) {
    let has_method = msg.get("method").and_then(Value::as_str);
    let has_id = msg.get("id").filter(|v| !v.is_null());

    match (has_method, has_id) {
        // Server-initiated request -> reply cleanly so servers like rust-analyzer do not stall.
        (Some(method), Some(id_val)) => {
            let result = handle_server_request(method, msg.get("params"));
            let reply = json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "result": result,
            });
            let _ = tx_out.send(OutboundMessage::Payload(reply));
        }
        // Server notification.
        (Some(method), None) => {
            if method == "textDocument/publishDiagnostics"
                && let Some(params_val) = msg.get("params")
                && let Ok(parsed) =
                    serde_json::from_value::<PublishDiagnosticsParams>(params_val.clone())
            {
                let items = normalize_diagnostics(workspace_root, &parsed.uri, &parsed.diagnostics);
                if let Ok(mut guard) = diagnostics.lock() {
                    guard.by_uri.insert(parsed.uri.to_string(), items);
                    guard.generation = guard.generation.saturating_add(1);
                }
                notify.notify_waiters();
            } else {
                debug!(method, "ignoring LSP server notification");
            }
        }
        // Response to one of our requests.
        (None, Some(id_val)) => {
            let Some(req_id) = id_val.as_i64() else {
                return;
            };
            let sender = pending.lock().ok().and_then(|mut g| g.remove(&req_id));
            let Some(tx) = sender else {
                return;
            };
            if let Some(err_obj) = msg.get("error") {
                let code = err_obj
                    .get("code")
                    .and_then(Value::as_i64)
                    .unwrap_or(-32603);
                let message = err_obj
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown LSP error")
                    .to_owned();
                let _ = tx.send(Err(LspError::ServerError { code, message }));
            } else {
                let result = msg.get("result").cloned().unwrap_or(Value::Null);
                let _ = tx.send(Ok(result));
            }
        }
        (None, None) => {}
    }
}

fn handle_server_request(method: &str, params: Option<&Value>) -> Value {
    match method {
        "workspace/configuration" => {
            let count = params
                .and_then(|p| p.get("items"))
                .and_then(Value::as_array)
                .map_or(1, Vec::len);
            Value::Array(vec![Value::Null; count])
        }
        "client/registerCapability"
        | "client/unregisterCapability"
        | "window/workDoneProgress/create"
        | "workspace/applyEdit" => Value::Null,
        other => {
            debug!(
                method = other,
                "replying null to unhandled LSP server request"
            );
            Value::Null
        }
    }
}

fn normalize_diagnostics(
    workspace_root: &Path,
    uri: &Uri,
    diags: &[Diagnostic],
) -> Vec<DiagnosticItem> {
    let file = display_uri_path(workspace_root, uri);
    let mut items: Vec<DiagnosticItem> = diags
        .iter()
        .map(|d| {
            let severity = match d.severity {
                Some(lsp_types::DiagnosticSeverity::ERROR) | None => DiagnosticSeverity::Error,
                Some(lsp_types::DiagnosticSeverity::WARNING) => DiagnosticSeverity::Warning,
                Some(lsp_types::DiagnosticSeverity::INFORMATION) => DiagnosticSeverity::Info,
                Some(lsp_types::DiagnosticSeverity::HINT) => DiagnosticSeverity::Hint,
                _ => DiagnosticSeverity::Info,
            };
            let code = d.code.as_ref().map(|c| match c {
                NumberOrString::Number(n) => n.to_string(),
                NumberOrString::String(s) => s.clone(),
            });
            DiagnosticItem {
                file: file.clone(),
                line: d.range.start.line + 1,
                col: d.range.start.character + 1,
                severity,
                code,
                source: d.source.clone(),
                message: d.message.clone(),
            }
        })
        .collect();
    items.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.col.cmp(&b.col))
    });
    items
}

fn definition_from_location(
    workspace_root: &Path,
    loc: &lsp_types::Location,
) -> DefinitionLocation {
    DefinitionLocation {
        file: display_uri_path(workspace_root, &loc.uri),
        line: loc.range.start.line + 1,
        col: loc.range.start.character + 1,
    }
}

/// Count `(errors, warnings)` across an iterator of [`DiagnosticItem`].
pub(crate) fn count_diagnostics<'a, I>(items: I) -> (usize, usize)
where
    I: Iterator<Item = &'a DiagnosticItem>,
{
    let mut errors = 0_usize;
    let mut warnings = 0_usize;
    for d in items {
        match d.severity {
            DiagnosticSeverity::Error => errors += 1,
            DiagnosticSeverity::Warning => warnings += 1,
            DiagnosticSeverity::Info | DiagnosticSeverity::Hint => {}
        }
    }
    (errors, warnings)
}

/// Strip Windows `\\?\` verbatim path prefix produced by `std::fs::canonicalize`.
#[must_use]
pub fn strip_windows_verbatim(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

/// Resolve `path` against `workspace_root`, canonicalizing if possible and stripping `\\?\`.
#[must_use]
pub fn resolve_abs_path(workspace_root: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace_root.join(path)
    };
    strip_windows_verbatim(&fs::canonicalize(&joined).unwrap_or(joined))
}

/// Convert a filesystem path to an `lsp_types::Uri`.
pub fn path_to_uri(path: &Path) -> Result<Uri, LspError> {
    let clean = strip_windows_verbatim(path);
    let url = url::Url::from_file_path(&clean)
        .map_err(|()| LspError::InvalidUri(clean.display().to_string()))?;
    url.as_str()
        .parse::<Uri>()
        .map_err(|_| LspError::InvalidUri(url.to_string()))
}

/// Convert an `lsp_types::Uri` back to a filesystem [`PathBuf`] if it is a `file://` URI.
#[must_use]
pub fn uri_to_path(uri: &Uri) -> Option<PathBuf> {
    let url = url::Url::parse(uri.as_str()).ok()?;
    let path = url.to_file_path().ok()?;
    Some(strip_windows_verbatim(&path))
}

/// Format an `lsp_types::Uri` as a workspace-relative `/` path when inside `workspace_root`.
#[must_use]
pub fn display_uri_path(workspace_root: &Path, uri: &Uri) -> String {
    let Some(path) = uri_to_path(uri) else {
        return uri.to_string();
    };
    normalize_display_path(workspace_root, &path)
}

/// Format an arbitrary path as workspace-relative with `/` separators when inside `workspace_root`.
#[must_use]
pub fn normalize_display_path(workspace_root: &Path, path: &Path) -> String {
    let clean_ws = strip_windows_verbatim(
        &fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf()),
    );
    let clean_path = strip_windows_verbatim(path);
    if let Ok(rel) = clean_path.strip_prefix(&clean_ws) {
        return rel.to_string_lossy().replace('\\', "/");
    }
    clean_path.to_string_lossy().replace('\\', "/")
}
