//! Deterministic in-process mock LSP server tests verifying handshake, server requests,
//! `didOpen`/`didChange`/`publishDiagnostics`, go-to-definition, timeouts, missing binaries,
//! and clean shutdown.

use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axvel_core::config::{LspConfig, LspServerOverride};
use axvel_lsp::{
    LspClient, LspPool, LspReader, LspTransport, LspWriter, path_to_uri, strip_windows_verbatim,
};
use axvel_protocol::events::DiagnosticSeverity;
use serde_json::{Value, json};
use tempfile::TempDir;

struct MockServerStats {
    initialized: AtomicBool,
    config_requested: AtomicBool,
    did_open_count: std::sync::atomic::AtomicUsize,
    did_change_count: std::sync::atomic::AtomicUsize,
    shutdown_called: AtomicBool,
    exit_called: AtomicBool,
}

impl Default for MockServerStats {
    fn default() -> Self {
        Self {
            initialized: AtomicBool::new(false),
            config_requested: AtomicBool::new(false),
            did_open_count: std::sync::atomic::AtomicUsize::new(0),
            did_change_count: std::sync::atomic::AtomicUsize::new(0),
            shutdown_called: AtomicBool::new(false),
            exit_called: AtomicBool::new(false),
        }
    }
}

fn spawn_mock_lsp_server(
    silent_on_change: bool,
) -> (
    LspTransport,
    Arc<MockServerStats>,
    tokio::task::JoinHandle<()>,
) {
    let (client_stream, server_stream) = tokio::io::duplex(64 * 1024);
    let (c_read, c_write) = tokio::io::split(client_stream);
    let (s_read, s_write) = tokio::io::split(server_stream);

    let transport = LspTransport::from_streams(c_read, c_write);
    let stats = Arc::new(MockServerStats::default());
    let stats_bg = Arc::clone(&stats);

    let handle = tokio::spawn(async move {
        let mut reader = LspReader::new(Box::new(s_read));
        let mut writer = LspWriter::new(Box::new(s_write));

        while let Ok(Some(msg)) = reader.read_message().await {
            let method = msg.get("method").and_then(Value::as_str);
            let id = msg.get("id").cloned();

            match method {
                Some("initialize") => {
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "capabilities": {
                                "textDocumentSync": 1,
                                "definitionProvider": true
                            }
                        }
                    });
                    if writer.write_message(&reply).await.is_err() {
                        break;
                    }
                }
                Some("initialized") => {
                    stats_bg.initialized.store(true, Ordering::SeqCst);
                    // Send a server-initiated `workspace/configuration` request like rust-analyzer does.
                    let cfg_req = json!({
                        "jsonrpc": "2.0",
                        "id": 9001,
                        "method": "workspace/configuration",
                        "params": { "items": [{ "section": "rust-analyzer" }] }
                    });
                    let _ = writer.write_message(&cfg_req).await;
                }
                Some("textDocument/didOpen") => {
                    stats_bg.did_open_count.fetch_add(1, Ordering::SeqCst);
                    if !silent_on_change
                        && let Some(uri) = msg
                            .get("params")
                            .and_then(|p| p.get("textDocument"))
                            .and_then(|t| t.get("uri"))
                            .and_then(Value::as_str)
                        && let Some(text) = msg
                            .get("params")
                            .and_then(|p| p.get("textDocument"))
                            .and_then(|t| t.get("text"))
                            .and_then(Value::as_str)
                    {
                        let diags = build_diagnostics_for_text(text);
                        let notif = json!({
                            "jsonrpc": "2.0",
                            "method": "textDocument/publishDiagnostics",
                            "params": { "uri": uri, "diagnostics": diags }
                        });
                        let _ = writer.write_message(&notif).await;
                    }
                }
                Some("textDocument/didChange") => {
                    stats_bg.did_change_count.fetch_add(1, Ordering::SeqCst);
                    if !silent_on_change
                        && let Some(uri) = msg
                            .get("params")
                            .and_then(|p| p.get("textDocument"))
                            .and_then(|t| t.get("uri"))
                            .and_then(Value::as_str)
                        && let Some(text) = msg
                            .get("params")
                            .and_then(|p| p.get("contentChanges"))
                            .and_then(Value::as_array)
                            .and_then(|arr| arr.first())
                            .and_then(|c| c.get("text"))
                            .and_then(Value::as_str)
                    {
                        let diags = build_diagnostics_for_text(text);
                        let notif = json!({
                            "jsonrpc": "2.0",
                            "method": "textDocument/publishDiagnostics",
                            "params": { "uri": uri, "diagnostics": diags }
                        });
                        let _ = writer.write_message(&notif).await;
                    }
                }
                Some("textDocument/definition") => {
                    let uri = msg
                        .get("params")
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|t| t.get("uri"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": [{
                            "uri": uri,
                            "range": {
                                "start": { "line": 0, "character": 7 },
                                "end": { "line": 0, "character": 12 }
                            }
                        }]
                    });
                    let _ = writer.write_message(&reply).await;
                }
                Some("shutdown") => {
                    stats_bg.shutdown_called.store(true, Ordering::SeqCst);
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": null
                    });
                    let _ = writer.write_message(&reply).await;
                }
                Some("exit") => {
                    stats_bg.exit_called.store(true, Ordering::SeqCst);
                    break;
                }
                None if msg.get("id").and_then(Value::as_i64) == Some(9001)
                    && msg.get("result").is_some() =>
                {
                    stats_bg.config_requested.store(true, Ordering::SeqCst);
                }
                _ => {}
            }
        }
    });

    (transport, stats, handle)
}

fn build_diagnostics_for_text(text: &str) -> Vec<Value> {
    if text.contains("BROKEN_TYPE") {
        vec![
            json!({
                "range": {
                    "start": { "line": 1, "character": 4 },
                    "end": { "line": 1, "character": 15 }
                },
                "severity": 1,
                "code": "E0308",
                "source": "rustc",
                "message": "mismatched types: expected i32, found ()"
            }),
            json!({
                "range": {
                    "start": { "line": 0, "character": 0 },
                    "end": { "line": 0, "character": 5 }
                },
                "severity": 2,
                "code": "unused_var",
                "source": "rustc",
                "message": "unused variable"
            }),
        ]
    } else {
        Vec::new()
    }
}

#[tokio::test]
async fn mock_lsp_lifecycle_diagnostics_definition_and_shutdown() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = strip_windows_verbatim(&fs::canonicalize(tmp.path()).expect("canon ws"));
    fs::create_dir_all(ws.join("src")).expect("mkdir");
    let file_path = ws.join("src/lib.rs");
    fs::write(&file_path, "pub fn alpha() -> i32 {\n    BROKEN_TYPE\n}\n").expect("write");

    let (transport, stats, server_handle) = spawn_mock_lsp_server(false);
    let client = Arc::new(
        LspClient::start_from_transport(ws.clone(), "rust", transport, Duration::from_secs(2))
            .await
            .expect("client initialize"),
    );

    let pool = LspPool::new(LspConfig::default());
    pool.register_client(&ws, "rust", "mock-rust-analyzer", Arc::clone(&client))
        .await;

    let report1 = pool
        .notify_file_changed_and_wait(&ws, &file_path, Some(Duration::from_secs(2)))
        .await;
    assert!(report1.server_available);
    assert_eq!(report1.language_id.as_deref(), Some("rust"));
    assert_eq!(report1.total_errors, 1);
    assert_eq!(report1.total_warnings, 1);
    assert_eq!(report1.diagnostics.len(), 2);
    assert_eq!(report1.diagnostics[0].file, "src/lib.rs");
    assert_eq!(report1.diagnostics[0].line, 2);
    assert_eq!(report1.diagnostics[0].col, 5);
    assert_eq!(report1.diagnostics[0].severity, DiagnosticSeverity::Error);
    assert_eq!(report1.diagnostics[0].code.as_deref(), Some("E0308"));
    assert_eq!(report1.diagnostics[0].source.as_deref(), Some("rustc"));

    // Fix the file and ensure didChange clears diagnostics.
    fs::write(&file_path, "pub fn alpha() -> i32 {\n    42\n}\n").expect("fix file");
    let report2 = pool
        .notify_file_changed_and_wait(&ws, &file_path, Some(Duration::from_secs(2)))
        .await;
    assert_eq!(report2.total_errors, 0);
    assert_eq!(report2.total_warnings, 0);
    assert!(report2.diagnostics.is_empty());

    // Go-to-definition returns normalized 1-based location.
    let defs = pool
        .definition(&ws, &file_path, 1, 8)
        .await
        .expect("definition");
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].file, "src/lib.rs");
    assert_eq!(defs[0].line, 1);
    assert_eq!(defs[0].col, 8);

    // Status reflects running server and zero errors after fix.
    let status = pool.status(Some(&ws)).await;
    let rust_status = status
        .servers
        .iter()
        .find(|s| s.language_id == "rust")
        .expect("rust status");
    assert_eq!(rust_status.state, "running");

    // Clean shutdown fires shutdown + exit and finishes server loop.
    pool.shutdown_all().await;
    let _ = tokio::time::timeout(Duration::from_secs(2), server_handle).await;

    assert!(stats.initialized.load(Ordering::SeqCst));
    assert!(stats.config_requested.load(Ordering::SeqCst));
    assert_eq!(stats.did_open_count.load(Ordering::SeqCst), 1);
    assert_eq!(stats.did_change_count.load(Ordering::SeqCst), 1);
    assert!(stats.shutdown_called.load(Ordering::SeqCst));
    assert!(stats.exit_called.load(Ordering::SeqCst));

    // Verify helper round-trip on path_to_uri.
    let uri = path_to_uri(&file_path).expect("uri");
    assert!(uri.as_str().starts_with("file://"));
}

#[tokio::test]
async fn silent_server_returns_cleanly_after_timeout_and_missing_binary_is_unavailable() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = strip_windows_verbatim(&fs::canonicalize(tmp.path()).expect("canon ws"));
    let file_path = ws.join("main.rs");
    fs::write(&file_path, "fn main() {}\n").expect("write");

    let (transport, _stats, server_handle) = spawn_mock_lsp_server(true);
    let client = Arc::new(
        LspClient::start_from_transport(ws.clone(), "rust", transport, Duration::from_secs(2))
            .await
            .expect("client init"),
    );

    let pool = LspPool::new(LspConfig::default());
    pool.register_client(&ws, "rust", "silent-mock", Arc::clone(&client))
        .await;

    // Silent server never sends publishDiagnostics; wait must return cleanly after short timeout.
    let report = pool
        .notify_file_changed_and_wait(&ws, &file_path, Some(Duration::from_millis(180)))
        .await;
    assert!(report.server_available);
    assert!(report.diagnostics.is_empty());

    pool.shutdown_all().await;
    let _ = tokio::time::timeout(Duration::from_secs(1), server_handle).await;

    // Missing binary override must gracefully report unavailable without error.
    let mut servers = BTreeMap::new();
    servers.insert(
        "rust".to_owned(),
        LspServerOverride {
            command: "definitely_missing_axvel_lsp_binary_xyz".to_owned(),
            args: Vec::new(),
            extensions: vec!["rs".to_owned()],
            enabled: true,
        },
    );
    let missing_pool = LspPool::new(LspConfig {
        enabled: true,
        diagnostics_timeout_ms: 250,
        servers,
    });
    let missing_report = missing_pool
        .notify_file_changed_and_wait(&ws, &file_path, None)
        .await;
    assert!(!missing_report.server_available);
    assert_eq!(missing_report.language_id.as_deref(), Some("rust"));

    let status = missing_pool.status(Some(&ws)).await;
    let rust_entry = status
        .servers
        .iter()
        .find(|s| s.language_id == "rust")
        .expect("rust status");
    assert_eq!(rust_entry.state, "unavailable");
    assert!(!rust_entry.installed);
}
