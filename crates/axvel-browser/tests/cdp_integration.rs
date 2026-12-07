//! Integration test spinning up a local HTTP test fixture and driving a real
//! system Chromium/Edge browser via `BrowserManager` (skips cleanly if none is installed).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axvel_browser::{BrowserError, BrowserManager, discover_browser};
use axvel_core::config::BrowserConfig;
use axvel_core::{BlobStore, EventBus, Store};
use axvel_protocol::ids::SessionId;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TEST_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Axvel Browser Test</title></head>
<body>
  <h1>Fixture Page</h1>
  <input id="msg" type="text" placeholder="Type here" />
  <button id="go">Run Action</button>
  <div id="out">initial</div>
  <script>
    console.error("axvel-test-console-error");
    fetch("/missing-endpoint").catch(() => {});
    document.getElementById("go").addEventListener("click", () => {
      const val = document.getElementById("msg").value;
      document.getElementById("out").textContent = "clicked:" + val;
    });
  </script>
</body>
</html>"#;

const PAGE2_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Axvel Browser Page 2</title></head>
<body><h1>Second Page</h1></body>
</html>"#;

async fn spawn_fixture_server() -> (String, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local test server");
    let addr = listener.local_addr().expect("local addr");
    let base_url = format!("http://{addr}");
    let user_agents = Arc::new(Mutex::new(Vec::new()));
    let recorded_uas = Arc::clone(&user_agents);

    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let ua_store = Arc::clone(&recorded_uas);
            tokio::spawn(async move {
                let mut buf = [0_u8; 2048];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                for line in req.lines() {
                    if let Some((name, val)) = line.split_once(':')
                        && name.trim().eq_ignore_ascii_case("user-agent")
                        && let Ok(mut guard) = ua_store.lock()
                    {
                        guard.push(val.trim().to_owned());
                    }
                }
                let first_line = req.lines().next().unwrap_or("");
                let path = first_line.split_whitespace().nth(1).unwrap_or("/");

                let resp = match path {
                    "/missing-endpoint" => {
                        let body = "missing";
                        format!(
                            "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                    }
                    "/favicon.ico" => {
                        "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_owned()
                    }
                    "/page2" => format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        PAGE2_HTML.len(),
                        PAGE2_HTML
                    ),
                    _ => format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        TEST_HTML.len(),
                        TEST_HTML
                    ),
                };
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });

    (base_url, user_agents, handle)
}

#[tokio::test]
async fn cdp_fixture_snapshot_click_screenshot_console_network_and_clean_close() {
    if cfg!(target_os = "linux")
        && std::env::var("CI").is_ok()
        && std::env::var("AXVEL_RUN_CDP_TESTS").as_deref() != Ok("1")
    {
        eprintln!(
            "SKIPPING cdp_integration test on Linux CI (set AXVEL_RUN_CDP_TESTS=1 to enable)"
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
                eprintln!("SKIPPING cdp_integration test: {msg}");
                return;
            }
            Err(err) => panic!("unexpected browser discovery error: {err}"),
        }

        let (base_url, recorded_uas, server_handle) = spawn_fixture_server().await;
        let tmp = TempDir::new().expect("tempdir");
        let blobs = BlobStore::new(tmp.path().join("blobs")).expect("blobs");
        let store = Store::open_in_memory().await.expect("store");
        let bus = EventBus::new(store.clone(), 100);
        let manager = Arc::new(BrowserManager::new(
            BrowserConfig::default(),
            blobs.clone(),
            Some(store),
            Some(bus),
        ));

        let sid = SessionId::new();
        let page = manager
            .open(&sid, Some(&base_url), None)
            .await
            .expect("open fixture page");
        assert_eq!(page.title, "Axvel Browser Test");
        assert!(page.url.starts_with(&base_url));
        assert!(!page.can_go_back);
        assert!(!page.can_go_forward);
        assert_eq!(manager.active_session_count().await, 1);

        let page2 = manager
            .navigate(&sid, &format!("{base_url}/page2"), None)
            .await
            .expect("navigate to /page2");
        assert_eq!(page2.title, "Axvel Browser Page 2");
        assert!(page2.can_go_back);
        assert!(!page2.can_go_forward);

        let back_page = manager.back(&sid).await.expect("navigate back");
        assert_eq!(back_page.title, "Axvel Browser Test");
        assert!(!back_page.can_go_back);
        assert!(back_page.can_go_forward);

        // Calling back at the earliest real entry must never jump to about:blank.
        let still_first = manager.back(&sid).await.expect("back at root");
        assert_eq!(still_first.title, "Axvel Browser Test");
        assert_ne!(still_first.url, "about:blank");
        assert!(!still_first.can_go_back);

        let fwd_page = manager.forward(&sid).await.expect("navigate forward");
        assert_eq!(fwd_page.title, "Axvel Browser Page 2");
        assert!(fwd_page.can_go_back);
        assert!(!fwd_page.can_go_forward);

        let back_again = manager.back(&sid).await.expect("back to fixture");
        assert_eq!(back_again.title, "Axvel Browser Test");

        // Poll briefly until the async fetch("/missing-endpoint") and console.error arrive over CDP.
        let mut console_entries = Vec::new();
        let mut failed_network = Vec::new();
        for _ in 0..40 {
            console_entries = manager.console(&sid, None).await.expect("console");
            failed_network = manager.network(&sid, true, None).await.expect("network");
            let has_console_err = console_entries
                .iter()
                .any(|e| e.is_error && e.text.contains("axvel-test-console-error"));
            let has_404 = failed_network
                .iter()
                .any(|e| e.failed && e.status == Some(404) && e.url.contains("/missing-endpoint"));
            if has_console_err && has_404 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(75)).await;
        }

        assert!(
            console_entries
                .iter()
                .any(|e| e.is_error && e.text.contains("axvel-test-console-error")),
            "expected console.error capture, got: {console_entries:?}"
        );
        assert!(
            failed_network
                .iter()
                .any(|e| e.failed && e.status == Some(404) && e.url.contains("/missing-endpoint")),
            "expected 404 network capture, got: {failed_network:?}"
        );

        let snap = manager.dom_snapshot(&sid).await.expect("dom_snapshot");
        assert_eq!(snap.title, "Axvel Browser Test");
        assert!(snap.text.contains("Fixture Page"));
        assert!(snap.elements.iter().any(|e| e.selector == "#msg"));
        assert!(snap.elements.iter().any(|e| e.selector == "#go"));

        manager
            .type_text(&sid, "#msg", "hello-axvel", false)
            .await
            .expect("type_text");
        manager.click(&sid, "#go").await.expect("click");

        let snap_after = manager
            .dom_snapshot(&sid)
            .await
            .expect("snapshot after click");
        assert!(
            snap_after.text.contains("clicked:hello-axvel"),
            "expected updated DOM text, got: {}",
            snap_after.text
        );

        let shot = manager.screenshot(&sid, false).await.expect("screenshot");
        assert_eq!(shot.mime, "image/png");
        assert!(shot.width > 0 && shot.height > 0);
        let png_bytes = blobs.get_bytes(&shot.blob_hash).expect("blob bytes");
        assert!(
            png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "screenshot blob must start with PNG magic header"
        );

        let status_open = manager.status(&sid).await.expect("status open");
        assert!(status_open.active);
        assert!(status_open.console_errors >= 1);
        assert!(status_open.network_errors >= 1);

        let js_ua = manager
            .evaluate_js(&sid, "navigator.userAgent")
            .await
            .expect("evaluate navigator.userAgent");
        let js_ua_str = js_ua.as_str().expect("userAgent string");
        assert!(
            !js_ua_str.contains("HeadlessChrome") && !js_ua_str.contains("HeadlessEdg"),
            "navigator.userAgent must not leak Headless tokens: {js_ua_str}"
        );
        let webdriver = manager
            .evaluate_js(&sid, "navigator.webdriver")
            .await
            .expect("evaluate navigator.webdriver");
        assert_eq!(
            webdriver,
            serde_json::Value::Bool(false),
            "navigator.webdriver must be false under AutomationControlled mitigation"
        );
        let uas = recorded_uas.lock().expect("ua lock").clone();
        assert!(!uas.is_empty(), "expected recorded HTTP User-Agent headers");
        assert!(
            uas.iter()
                .all(|ua| !ua.contains("HeadlessChrome") && !ua.contains("HeadlessEdg")),
            "HTTP User-Agent headers must not advertise HeadlessChrome/HeadlessEdg: {uas:?}"
        );

        assert!(manager.close(&sid).await.expect("close"));
        assert_eq!(manager.active_session_count().await, 0);
        let status_closed = manager.status(&sid).await.expect("status closed");
        assert!(!status_closed.active);

        server_handle.abort();
    })
    .await
    .expect("cdp_integration test timed out after 45s");
}
