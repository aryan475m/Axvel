//! Acceptance tests for progressive skills hot-reload and MCP host (`stdio` + Streamable HTTP).

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axvel_agent::{McpHost, McpServerConfig, McpTransport, SkillRegistry};
use serde_json::{Value, json};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn main() {
    if std::env::var_os("AXVEL_TEST_MCP_STDIO").is_some() {
        run_stdio_mcp_server();
        return;
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    rt.block_on(async {
        test_skills_discovery_override_and_hot_reload();
        test_mcp_http_lazy_schema_cache_and_call().await;
        test_mcp_stdio_roundtrip_and_restart().await;
    });
}

fn run_stdio_mcp_server() {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(id) = val.get("id").cloned() else {
            // Notification (e.g. notifications/initialized) -> no response.
            continue;
        };
        let method_name = val.get("method").and_then(Value::as_str).unwrap_or("");
        let response = match method_name {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "serverInfo": { "name": "test-stdio-mcp", "version": "0.1.0" },
                    "capabilities": { "tools": {} }
                }
            }),
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        {
                            "name": "echo",
                            "description": "Echo back input text",
                            "inputSchema": {
                                "type": "object",
                                "properties": { "text": { "type": "string" } },
                                "required": ["text"]
                            }
                        },
                        {
                            "name": "fail",
                            "description": "Always returns an MCP tool error",
                            "inputSchema": { "type": "object" }
                        }
                    ]
                }
            }),
            "tools/call" => {
                let tool = val
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if tool == "echo" {
                    let msg = val
                        .pointer("/params/arguments/text")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": format!("stdio-echo:{msg}") }],
                            "isError": false
                        }
                    })
                } else {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": "boom from stdio tool" }],
                            "isError": true
                        }
                    })
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "method not found" }
            }),
        };

        let out = serde_json::to_string(&response).expect("serialize");
        writeln!(stdout, "{out}").expect("stdout write");
        stdout.flush().expect("stdout flush");
    }
}

fn test_skills_discovery_override_and_hot_reload() {
    let tmp = TempDir::new().expect("tempdir");
    let global_dir = tmp.path().join("global");
    let ws_dir = tmp.path().join("ws");

    fs::create_dir_all(global_dir.join("skills/rust-lint")).expect("mkdir");
    fs::write(
        global_dir.join("skills/rust-lint/SKILL.md"),
        "---\nname: rust-lint\ntrigger: Global lint trigger\n---\nGlobal body",
    )
    .expect("write global skill");

    fs::create_dir_all(ws_dir.join(".axvel/skills/rust-lint")).expect("mkdir");
    fs::write(
        ws_dir.join(".axvel/skills/rust-lint/SKILL.md"),
        "---\nname: rust-lint\ntrigger: Workspace lint trigger\n---\nWorkspace body",
    )
    .expect("write ws skill");

    let mut reg = SkillRegistry::discover(Some(&global_dir), Some(&ws_dir)).expect("discover");
    let ptrs = reg.pointers();
    assert_eq!(ptrs.len(), 1);
    assert_eq!(ptrs[0].trigger, "Workspace lint trigger");
    assert_eq!(
        reg.load_body("rust-lint").expect("load").body,
        "Workspace body"
    );

    // Add + update + hot reload.
    fs::create_dir_all(ws_dir.join(".axvel/skills/release")).expect("mkdir release");
    fs::write(
        ws_dir.join(".axvel/skills/release/SKILL.md"),
        "# Release Checklist\nRun cargo deny",
    )
    .expect("write release skill");
    fs::write(
        ws_dir.join(".axvel/skills/rust-lint/SKILL.md"),
        "---\nname: rust-lint\ntrigger: Updated trigger\n---\nUpdated workspace body",
    )
    .expect("update ws skill");

    let diff = reg.reload().expect("reload");
    assert_eq!(diff.added, vec!["release".to_owned()]);
    assert_eq!(diff.updated, vec!["rust-lint".to_owned()]);
    assert!(diff.removed.is_empty());

    fs::remove_dir_all(ws_dir.join(".axvel/skills/release")).expect("remove release");
    let diff2 = reg.reload().expect("reload 2");
    assert_eq!(diff2.removed, vec!["release".to_owned()]);
}

struct McpHttpResponder {
    tools_list_calls: Arc<AtomicUsize>,
}

impl Respond for McpHttpResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let Some(id) = body.get("id").cloned() else {
            return ResponseTemplate::new(202);
        };
        let method_name = body.get("method").and_then(Value::as_str).unwrap_or("");
        let resp = match method_name {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "protocolVersion": "2024-11-05", "capabilities": { "tools": {} } }
            }),
            "tools/list" => {
                self.tools_list_calls.fetch_add(1, Ordering::SeqCst);
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": [{
                            "name": "ping_http",
                            "description": "HTTP test tool",
                            "inputSchema": {
                                "type": "object",
                                "properties": { "q": { "type": "string" } }
                            }
                        }]
                    }
                })
            }
            "tools/call" => {
                let q = body
                    .pointer("/params/arguments/q")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": format!("http:{q}") }],
                        "isError": false
                    }
                })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "unknown method" }
            }),
        };
        ResponseTemplate::new(200).set_body_json(resp)
    }
}

async fn test_mcp_http_lazy_schema_cache_and_call() {
    let server = MockServer::start().await;
    let tools_list_calls = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .respond_with(McpHttpResponder {
            tools_list_calls: Arc::clone(&tools_list_calls),
        })
        .mount(&server)
        .await;

    let host = McpHost::new();
    host.add_server(McpServerConfig {
        name: "http-demo".to_owned(),
        transport: McpTransport::Http {
            url: format!("{}/mcp", server.uri()),
            headers: BTreeMap::new(),
        },
        enabled: true,
    })
    .await;

    // Before describe_tool, zero tools/list calls happened.
    assert_eq!(tools_list_calls.load(Ordering::SeqCst), 0);

    let s1 = host
        .describe_tool("http-demo", "ping_http")
        .await
        .expect("describe_tool 1");
    assert_eq!(s1.schema_version, 1);
    assert_eq!(tools_list_calls.load(Ordering::SeqCst), 1);

    // Second describe_tool hits cache (no extra tools/list RPC).
    let s2 = host
        .describe_tool("http-demo", "ping_http")
        .await
        .expect("describe_tool 2");
    assert_eq!(s2, s1);
    assert_eq!(tools_list_calls.load(Ordering::SeqCst), 1);

    let out = host
        .call_tool("http-demo", "ping_http", json!({ "q": "ok" }))
        .await
        .expect("call_tool");
    assert_eq!(out, "http:ok");
}

async fn test_mcp_stdio_roundtrip_and_restart() {
    let exe = std::env::current_exe().expect("current_exe");
    let mut env = BTreeMap::new();
    env.insert("AXVEL_TEST_MCP_STDIO".to_owned(), "1".to_owned());

    let host = McpHost::new();
    host.add_server(McpServerConfig {
        name: "stdio-demo".to_owned(),
        transport: McpTransport::Stdio {
            command: exe.to_string_lossy().into_owned(),
            args: Vec::new(),
            env,
        },
        enabled: true,
    })
    .await;

    let schema = host
        .describe_tool("stdio-demo", "echo")
        .await
        .expect("stdio describe_tool");
    assert_eq!(schema.schema_version, 1);

    let out = host
        .call_tool("stdio-demo", "echo", json!({ "text": "hello" }))
        .await
        .expect("stdio call_tool");
    assert_eq!(out, "stdio-echo:hello");

    let err = host
        .call_tool("stdio-demo", "fail", json!({}))
        .await
        .expect_err("expected isError failure");
    assert!(err.to_string().contains("boom from stdio tool"));

    host.ping("stdio-demo").await.expect("ping");
    host.restart("stdio-demo").await.expect("restart");

    let schema_v2 = host
        .describe_tool("stdio-demo", "echo")
        .await
        .expect("stdio describe_tool after restart");
    assert_eq!(schema_v2.schema_version, 2);

    host.shutdown_all().await;
}
