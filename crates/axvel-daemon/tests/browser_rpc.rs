//! Daemon IPC integration tests for `browser.*` RPCs, URL policy enforcement,
//! live event emission, and clean shutdown teardown.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use axvel_agent::{ApprovePolicy, PolicyConfig};
use axvel_browser::{BrowserError, discover_browser};
use axvel_core::{AxvelConfig, AxvelPaths};
use axvel_daemon::{DaemonOptions, DaemonService};
use axvel_inference::providers::{MemorySecretStore, ProviderRouter, RoutingPolicy};
use axvel_ipc::{AuthToken, IpcClient, IpcEndpoint, IpcError};
use axvel_protocol::events::{EventEnvelope, EventTopic};
use axvel_protocol::ids::SessionId;
use axvel_protocol::jsonrpc::error_codes;
use axvel_protocol::methods::{
    BrowserAction, BrowserActionKind, BrowserActionParams, BrowserClose, BrowserCloseParams,
    BrowserConsole, BrowserConsoleParams, BrowserNavigate, BrowserNavigateParams, BrowserNetwork,
    BrowserNetworkParams, BrowserOpen, BrowserOpenParams, BrowserScreenshot,
    BrowserScreenshotParams, BrowserSnapshot, BrowserSnapshotParams, BrowserStatus,
    BrowserStatusParams, ClientKind, DaemonDoctor, EmptyParams, EventsSubscribe,
    EventsSubscribeParams, SessionCreate, SessionCreateParams, SessionMode,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use ulid::Ulid;

const TEST_PAGE_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Daemon Browser RPC Test</title></head>
<body>
  <input id="name-input" type="text" />
  <button id="submit-btn">Go</button>
  <div id="result">ready</div>
  <script>
    console.error("daemon-rpc-console-error");
    fetch("/api/missing").catch(() => {});
    document.getElementById("submit-btn").addEventListener("click", () => {
      document.getElementById("result").textContent =
        "hello:" + document.getElementById("name-input").value;
    });
  </script>
</body>
</html>"#;

async fn spawn_local_html_server() -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local test server");
    let addr = listener.local_addr().expect("local addr");
    let base_url = format!("http://{addr}");

    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0_u8; 2048];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/");
                let resp = match path {
                    "/api/missing" => {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 7\r\nConnection: close\r\n\r\nmissing"
                            .to_owned()
                    }
                    "/favicon.ico" => {
                        "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_owned()
                    }
                    _ => format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        TEST_PAGE_HTML.len(),
                        TEST_PAGE_HTML
                    ),
                };
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });

    (base_url, handle)
}

struct TestDaemon {
    _tmp: TempDir,
    service: Arc<DaemonService>,
    server_task: tokio::task::JoinHandle<()>,
    client: IpcClient,
    events: mpsc::Receiver<EventEnvelope>,
    session_id: SessionId,
}

impl TestDaemon {
    async fn shutdown(self) {
        drop(self.client);
        self.service.shutdown().await;
        let _ = self.server_task.await;
        assert_eq!(
            self.service.browser_manager().active_session_count().await,
            0
        );
    }
}

async fn spawn_test_daemon() -> TestDaemon {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("axvel-home");
    let ws = tmp.path().join("workspace");
    fs::create_dir_all(&ws).expect("mkdir ws");

    let paths = AxvelPaths::from_root(home);
    let config = AxvelConfig::default();
    let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));

    let service = Arc::new(
        DaemonService::new(
            paths.clone(),
            config,
            DaemonOptions {
                router: Some(router),
                secrets: Some(Arc::new(MemorySecretStore::new())),
                policy: PolicyConfig {
                    approve_policy: ApprovePolicy::Strict,
                    rules: Vec::new(),
                },
                workspace: Some(ws.clone()),
                socket_name: Some(format!("browser-rpc-{}", Ulid::generate())),
                in_memory_store: true,
            },
        )
        .await
        .expect("daemon service"),
    );

    let token = AuthToken::generate();
    let endpoint = IpcEndpoint::from_runtime_dir(
        &paths.run_dir(),
        &format!("browser-rpc-{}", Ulid::generate()),
    );
    let (server, bound_ep, bound_tok) = service
        .bind_ipc(Some(endpoint), Some(token))
        .expect("bind ipc");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Cli)
        .await
        .expect("connect ipc");

    let session = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: ws,
            mode: SessionMode::Direct,
            title: Some("Browser RPC Test".to_owned()),
            profile: None,
        })
        .await
        .expect("session create");

    TestDaemon {
        _tmp: tmp,
        service,
        server_task,
        client,
        events,
        session_id: session.id,
    }
}

#[tokio::test]
async fn daemon_browser_status_policy_enforcement_and_shutdown_wiring() {
    let daemon = spawn_test_daemon().await;

    let doctor = daemon
        .client
        .call::<DaemonDoctor>(EmptyParams {})
        .await
        .expect("doctor");
    assert!(doctor.healthy);
    assert!(doctor.checks.iter().any(|c| c.name == "browser"));

    // 1. Fresh session reports inactive browser status and closing it is a no-op.
    let initial_status = daemon
        .client
        .call::<BrowserStatus>(BrowserStatusParams {
            session_id: daemon.session_id.clone(),
        })
        .await
        .expect("browser.status");
    assert!(!initial_status.active);
    assert_eq!(initial_status.url, None);
    assert_eq!(initial_status.title, None);
    assert_eq!(initial_status.console_errors, 0);
    assert_eq!(initial_status.network_errors, 0);

    let closed = daemon
        .client
        .call::<BrowserClose>(BrowserCloseParams {
            session_id: daemon.session_id.clone(),
        })
        .await
        .expect("browser.close when inactive");
    assert!(!closed.closed);

    // 2. URL policy enforcement blocks dangerous schemes and unapproved external URLs.
    for blocked in [
        "javascript:alert(1)",
        "chrome://settings",
        "file:///etc/passwd",
        "https://example.com/",
    ] {
        let err = daemon
            .client
            .call::<BrowserOpen>(BrowserOpenParams {
                session_id: daemon.session_id.clone(),
                url: Some(blocked.to_owned()),
                viewport: None,
                user_initiated: false,
            })
            .await
            .expect_err("policy should block dangerous or unapproved external URL");
        assert!(
            matches!(err, IpcError::Rpc { code, .. } if code == error_codes::POLICY_DENIED),
            "unexpected error for {blocked}: {err}"
        );

        let nav_err = daemon
            .client
            .call::<BrowserNavigate>(BrowserNavigateParams {
                session_id: daemon.session_id.clone(),
                url: blocked.to_owned(),
                user_initiated: false,
            })
            .await
            .expect_err("browser.navigate should enforce policy");
        assert!(
            matches!(nav_err, IpcError::Rpc { code, .. } if code == error_codes::POLICY_DENIED),
            "unexpected nav error for {blocked}: {nav_err}"
        );
    }

    // 2b. User-initiated external https:// URLs bypass the agent network policy check
    // (tested via browser.navigate with no active CDP session so it passes policy -> NOT_FOUND
    // without depending on external internet access), while dangerous schemes remain blocked.
    for external_ok in ["https://google.com", "https://example.com/"] {
        let nav_res = daemon
            .client
            .call::<BrowserNavigate>(BrowserNavigateParams {
                session_id: daemon.session_id.clone(),
                url: external_ok.to_owned(),
                user_initiated: true,
            })
            .await
            .expect_err("no active CDP session yet");
        assert!(
            matches!(nav_res, IpcError::Rpc { code, .. } if code == error_codes::NOT_FOUND),
            "user_initiated navigation to {external_ok} should pass policy (got {nav_res})"
        );
    }

    for dangerous in [
        "javascript:alert(1)",
        "chrome://settings",
        "file:///etc/passwd",
    ] {
        let open_err = daemon
            .client
            .call::<BrowserOpen>(BrowserOpenParams {
                session_id: daemon.session_id.clone(),
                url: Some(dangerous.to_owned()),
                viewport: None,
                user_initiated: true,
            })
            .await
            .expect_err("dangerous scheme must still be blocked when user_initiated=true");
        assert!(
            matches!(open_err, IpcError::Rpc { code, .. } if code == error_codes::POLICY_DENIED),
            "unexpected open error for {dangerous}: {open_err}"
        );

        let nav_err = daemon
            .client
            .call::<BrowserNavigate>(BrowserNavigateParams {
                session_id: daemon.session_id.clone(),
                url: dangerous.to_owned(),
                user_initiated: true,
            })
            .await
            .expect_err(
                "dangerous scheme must still be blocked on navigate when user_initiated=true",
            );
        assert!(
            matches!(nav_err, IpcError::Rpc { code, .. } if code == error_codes::POLICY_DENIED),
            "unexpected nav error for {dangerous}: {nav_err}"
        );
    }

    // `eval` action is also gated by policy under Strict mode.
    let eval_err = daemon
        .client
        .call::<BrowserAction>(BrowserActionParams {
            session_id: daemon.session_id.clone(),
            action: BrowserActionKind::Eval,
            selector: None,
            text: None,
            submit: None,
            script: Some("1 + 1".to_owned()),
        })
        .await
        .expect_err("browser.action eval should require approval/deny under Strict RPC");
    assert!(
        matches!(eval_err, IpcError::Rpc { code, .. } if code == error_codes::POLICY_DENIED),
        "unexpected eval error: {eval_err}"
    );

    daemon.shutdown().await;
}

#[tokio::test]
async fn daemon_browser_live_cdp_rpc_flow_and_shutdown_cleanup() {
    if cfg!(target_os = "linux")
        && std::env::var("CI").is_ok()
        && std::env::var("AXVEL_RUN_CDP_TESTS").as_deref() != Ok("1")
    {
        eprintln!(
            "SKIPPING live browser_rpc test on Linux CI (set AXVEL_RUN_CDP_TESTS=1 to enable)"
        );
        return;
    }

    tokio::time::timeout(Duration::from_secs(45), async {
        match discover_browser(None) {
            Ok(found) => eprintln!(
                "Using system browser: {} ({})",
                found.name,
                found.path.display()
            ),
            Err(BrowserError::NoBrowserFound(msg)) => {
                eprintln!("SKIPPING live browser RPC flow (no system browser installed): {msg}");
                return;
            }
            Err(err) => panic!("unexpected browser discovery error: {err}"),
        }

        let mut daemon = spawn_test_daemon().await;

        daemon
            .client
            .call::<EventsSubscribe>(EventsSubscribeParams {
                topics: vec![
                    EventTopic::BrowserUpdated,
                    EventTopic::BrowserConsoleEntry,
                    EventTopic::BrowserNetworkEntry,
                ],
                session_id: Some(daemon.session_id.clone()),
                since_seq: Some(0),
            })
            .await
            .expect("subscribe browser events");

        let (base_url, fixture_task) = spawn_local_html_server().await;
        let opened = daemon
            .client
            .call::<BrowserOpen>(BrowserOpenParams {
                session_id: daemon.session_id.clone(),
                url: Some(base_url.clone()),
                viewport: None,
                user_initiated: false,
            })
            .await
            .expect("browser.open local url");
        assert_eq!(opened.page.title, "Daemon Browser RPC Test");
        assert_eq!(
            daemon
                .service
                .browser_manager()
                .active_session_count()
                .await,
            1
        );

        // Wait briefly for console error & 404 network entry.
        let mut has_console = false;
        let mut has_network = false;
        for _ in 0..30 {
            let c = daemon
                .client
                .call::<BrowserConsole>(BrowserConsoleParams {
                    session_id: daemon.session_id.clone(),
                    limit: None,
                })
                .await
                .expect("browser.console");
            let n = daemon
                .client
                .call::<BrowserNetwork>(BrowserNetworkParams {
                    session_id: daemon.session_id.clone(),
                    errors_only: Some(true),
                    limit: None,
                })
                .await
                .expect("browser.network");
            has_console = c
                .entries
                .iter()
                .any(|e| e.is_error && e.text.contains("daemon-rpc-console-error"));
            has_network = n
                .entries
                .iter()
                .any(|e| e.failed && e.status == Some(404) && e.url.contains("/api/missing"));
            if has_console && has_network {
                break;
            }
            tokio::time::sleep(Duration::from_millis(75)).await;
        }
        assert!(has_console, "expected console.error via browser.console");
        assert!(has_network, "expected 404 via browser.network");

        daemon
            .client
            .call::<BrowserAction>(BrowserActionParams {
                session_id: daemon.session_id.clone(),
                action: BrowserActionKind::Type,
                selector: Some("#name-input".to_owned()),
                text: Some("axvel".to_owned()),
                submit: Some(false),
                script: None,
            })
            .await
            .expect("browser.action type");
        daemon
            .client
            .call::<BrowserAction>(BrowserActionParams {
                session_id: daemon.session_id.clone(),
                action: BrowserActionKind::Click,
                selector: Some("#submit-btn".to_owned()),
                text: None,
                submit: None,
                script: None,
            })
            .await
            .expect("browser.action click");

        let snap = daemon
            .client
            .call::<BrowserSnapshot>(BrowserSnapshotParams {
                session_id: daemon.session_id.clone(),
            })
            .await
            .expect("browser.snapshot");
        assert!(snap.text.contains("hello:axvel"));

        let shot = daemon
            .client
            .call::<BrowserScreenshot>(BrowserScreenshotParams {
                session_id: daemon.session_id.clone(),
                full_page: Some(false),
            })
            .await
            .expect("browser.screenshot");
        assert_eq!(shot.mime, "image/png");
        assert!(!shot.blob_hash.is_empty());
        assert!(!shot.data_base64.is_empty());

        let active_status = daemon
            .client
            .call::<BrowserStatus>(BrowserStatusParams {
                session_id: daemon.session_id.clone(),
            })
            .await
            .expect("active status");
        assert!(active_status.active);
        assert!(active_status.console_errors >= 1);
        assert!(active_status.network_errors >= 1);

        // Confirm live browser.updated event arrived.
        let mut saw_browser_updated = false;
        while let Ok(Some(ev)) =
            tokio::time::timeout(Duration::from_millis(250), daemon.events.recv()).await
        {
            if ev.topic == EventTopic::BrowserUpdated {
                saw_browser_updated = true;
                break;
            }
        }
        assert!(saw_browser_updated, "expected browser.updated event");

        fixture_task.abort();

        // Verify DaemonService shutdown tears down all active browser sessions cleanly.
        daemon.shutdown().await;
    })
    .await
    .expect("browser_rpc live CDP test timed out after 45s");
}
