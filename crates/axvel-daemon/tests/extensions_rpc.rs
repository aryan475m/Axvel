//! Daemon IPC integration tests for `mcp.*` and `skills.*` RPCs:
//! TOML non-clobbering persistence, keyring secret masking, bounded timeouts,
//! skill path-traversal validation, toggle/reload, and clean removal.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axvel_agent::{ApprovePolicy, PolicyConfig};
use axvel_core::{AxvelConfig, AxvelPaths};
use axvel_daemon::{DaemonOptions, DaemonService};
use axvel_inference::providers::{MemorySecretStore, ProviderRouter, RoutingPolicy, SecretStore};
use axvel_ipc::{AuthToken, IpcClient, IpcEndpoint, IpcError};
use axvel_protocol::jsonrpc::error_codes;
use axvel_protocol::methods::{
    ClientKind, ConfigScope, McpKeyValueInput, McpList, McpListParams, McpReload, McpReloadParams,
    McpRemove, McpRemoveParams, McpServerState, McpTest, McpTestParams, McpToggle, McpToggleParams,
    McpTransportKind, McpUpsert, McpUpsertParams, SkillsList, SkillsListParams, SkillsReload,
    SkillsReloadParams, SkillsRemove, SkillsRemoveParams, SkillsToggle, SkillsToggleParams,
    SkillsUpsert, SkillsUpsertParams,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use ulid::Ulid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

struct TestDaemon {
    _tmp: TempDir,
    paths: AxvelPaths,
    workspace: PathBuf,
    secrets: Arc<MemorySecretStore>,
    service: Arc<DaemonService>,
    server_task: tokio::task::JoinHandle<()>,
    client: IpcClient,
}

impl TestDaemon {
    async fn shutdown(self) {
        drop(self.client);
        self.service.shutdown().await;
        let _ = self.server_task.await;
    }
}

async fn spawn_test_daemon(initial_global_toml: Option<&str>) -> TestDaemon {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("axvel-home");
    let ws = tmp.path().join("workspace");
    fs::create_dir_all(&home).expect("mkdir home");
    fs::create_dir_all(&ws).expect("mkdir ws");

    let paths = AxvelPaths::from_root(home);
    if let Some(raw_toml) = initial_global_toml {
        fs::write(paths.config_file(), raw_toml).expect("write initial global toml");
    }

    let config = AxvelConfig::load(&paths, Some(&ws), None).expect("load config");
    let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));
    let secrets = Arc::new(MemorySecretStore::new());

    let service = Arc::new(
        DaemonService::new(
            paths.clone(),
            config,
            DaemonOptions {
                router: Some(router),
                secrets: Some(secrets.clone()),
                policy: PolicyConfig {
                    approve_policy: ApprovePolicy::Strict,
                    rules: Vec::new(),
                },
                workspace: Some(ws.clone()),
                socket_name: Some(format!("ext-rpc-{}", Ulid::generate())),
                in_memory_store: true,
            },
        )
        .await
        .expect("daemon service"),
    );

    let token = AuthToken::generate();
    let endpoint =
        IpcEndpoint::from_runtime_dir(&paths.run_dir(), &format!("ext-rpc-{}", Ulid::generate()));
    let (server, bound_ep, bound_tok) = service
        .bind_ipc(Some(endpoint), Some(token))
        .expect("bind ipc");
    let shutdown = service.shutdown_token().clone();
    let server_task = tokio::spawn(async move {
        let _ = server.serve(shutdown).await;
    });

    let (client, _events) = IpcClient::connect(&bound_ep, &bound_tok, ClientKind::Cli)
        .await
        .expect("connect ipc");

    TestDaemon {
        _tmp: tmp,
        paths,
        workspace: ws,
        secrets,
        service,
        server_task,
        client,
    }
}

struct MockMcpResponder {
    expected_auth: Option<String>,
    delay: Option<Duration>,
}

impl Respond for MockMcpResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        if let Some(expected) = &self.expected_auth {
            let auth = request
                .headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if auth != expected {
                return ResponseTemplate::new(401).set_body_string("unauthorized");
            }
        }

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
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [{
                        "name": "demo_tool",
                        "description": "Demonstrates schema summary",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "query": { "type": "string" },
                                "limit": { "type": "integer" }
                            },
                            "required": ["query"]
                        }
                    }]
                }
            }),
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "unknown method" }
            }),
        };

        let mut tpl = ResponseTemplate::new(200).set_body_json(resp);
        if let Some(d) = self.delay {
            tpl = tpl.set_delay(d);
        }
        tpl
    }
}

#[tokio::test]
async fn mcp_upsert_secret_masking_toggle_test_reload_and_remove() {
    let initial_toml = "[daemon]\nsocket_name = \"custom-sock\"\n\n[agent]\nmax_steps = 42\n";
    let daemon = spawn_test_daemon(Some(initial_toml)).await;

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .respond_with(MockMcpResponder {
            expected_auth: Some("Bearer super-secret-token".to_owned()),
            delay: None,
        })
        .mount(&server)
        .await;

    // 1. Upsert HTTP server with one plaintext header and one secret header.
    let upserted = daemon
        .client
        .call::<McpUpsert>(McpUpsertParams {
            name: "demo-http".to_owned(),
            scope: ConfigScope::Workspace,
            workspace: Some(daemon.workspace.clone()),
            transport: McpTransportKind::Http,
            command: None,
            args: Vec::new(),
            env: Vec::new(),
            url: Some(format!("{}/mcp", server.uri())),
            headers: vec![
                McpKeyValueInput {
                    key: "X-Plain".to_owned(),
                    value: Some("visible-val".to_owned()),
                    is_secret: false,
                },
                McpKeyValueInput {
                    key: "Authorization".to_owned(),
                    value: Some("Bearer super-secret-token".to_owned()),
                    is_secret: true,
                },
            ],
            enabled: true,
        })
        .await
        .expect("mcp.upsert");

    assert_eq!(upserted.name, "demo-http");
    assert_eq!(upserted.scope, ConfigScope::Workspace);
    assert!(upserted.enabled);

    // Verify raw secret is NEVER written to workspace TOML, and unrelated global TOML keys remain intact.
    let ws_toml = fs::read_to_string(AxvelPaths::workspace_config_file(&daemon.workspace))
        .expect("read ws config.toml");
    assert!(!ws_toml.contains("Bearer super-secret-token"));
    assert!(ws_toml.contains("secret_headers"));
    assert!(ws_toml.contains("X-Plain"));

    let global_toml = fs::read_to_string(daemon.paths.config_file()).expect("read global toml");
    assert!(global_toml.contains("custom-sock"));
    assert!(global_toml.contains("max_steps = 42"));

    // 2. mcp.list masks the secret value while exposing metadata.
    let list_res = daemon
        .client
        .call::<McpList>(McpListParams {
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("mcp.list");
    assert_eq!(list_res.servers.len(), 1);
    let listed = &list_res.servers[0];
    let auth_hdr = listed
        .headers
        .iter()
        .find(|h| h.key == "Authorization")
        .expect("auth header");
    assert!(auth_hdr.is_secret);
    assert!(auth_hdr.has_secret);
    assert_eq!(auth_hdr.value, None);
    let plain_hdr = listed
        .headers
        .iter()
        .find(|h| h.key == "X-Plain")
        .expect("plain header");
    assert!(!plain_hdr.is_secret);
    assert_eq!(plain_hdr.value.as_deref(), Some("visible-val"));

    // 3. mcp.test connects using the secret from SecretStore, discovers tools, and updates McpHost.
    let test_res = daemon
        .client
        .call::<McpTest>(McpTestParams {
            server: "demo-http".to_owned(),
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("mcp.test");
    assert!(test_res.ok, "expected ok, got error: {:?}", test_res.error);
    assert_eq!(test_res.server.status, McpServerState::Connected);
    assert_eq!(test_res.server.tool_count, 1);
    assert_eq!(test_res.server.tools[0].name, "demo_tool");
    assert!(
        test_res.server.tools[0]
            .schema_summary
            .as_deref()
            .unwrap_or("")
            .contains("query: string (required)")
    );
    let pointers = daemon.service.agent().mcp().list_pointers().await;
    assert_eq!(pointers.len(), 1);
    assert_eq!(pointers[0].tool, "demo_tool");

    // 4. mcp.toggle disables and removes tools from active pointers.
    let toggled_off = daemon
        .client
        .call::<McpToggle>(McpToggleParams {
            name: "demo-http".to_owned(),
            enabled: false,
            scope: Some(ConfigScope::Workspace),
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("mcp.toggle off");
    assert!(!toggled_off.enabled);
    assert_eq!(toggled_off.status, McpServerState::Disconnected);
    assert!(
        daemon
            .service
            .agent()
            .mcp()
            .list_pointers()
            .await
            .is_empty()
    );

    // Re-enable and reload all.
    let toggled_on = daemon
        .client
        .call::<McpToggle>(McpToggleParams {
            name: "demo-http".to_owned(),
            enabled: true,
            scope: Some(ConfigScope::Workspace),
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("mcp.toggle on");
    assert!(toggled_on.enabled);

    let reloaded = daemon
        .client
        .call::<McpReload>(McpReloadParams {
            server: None,
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("mcp.reload");
    assert_eq!(reloaded.servers.len(), 1);
    assert_eq!(reloaded.servers[0].status, McpServerState::Connected);

    // 5. Extract stored key_ref from TOML, then remove server and verify secret deletion.
    let parsed_ws: toml::Table = toml::from_str(&ws_toml).expect("parse ws toml");
    let key_ref = parsed_ws["mcp"]["servers"]["demo-http"]["secret_headers"]["Authorization"]
        .as_str()
        .expect("secret key_ref")
        .to_owned();
    assert_eq!(
        daemon
            .secrets
            .get_secret(&key_ref)
            .expect("get_secret")
            .as_deref(),
        Some("Bearer super-secret-token")
    );

    let removed = daemon
        .client
        .call::<McpRemove>(McpRemoveParams {
            name: "demo-http".to_owned(),
            scope: Some(ConfigScope::Workspace),
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("mcp.remove");
    assert!(removed.ok);
    assert_eq!(
        daemon
            .secrets
            .get_secret(&key_ref)
            .expect("get_secret after remove"),
        None
    );

    let after_remove = daemon
        .client
        .call::<McpList>(McpListParams {
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("mcp.list after remove");
    assert!(after_remove.servers.is_empty());

    // 6. Verify unreachable stdio command fails cleanly with actionable error.
    daemon
        .client
        .call::<McpUpsert>(McpUpsertParams {
            name: "bad-stdio".to_owned(),
            scope: ConfigScope::Global,
            workspace: None,
            transport: McpTransportKind::Stdio,
            command: Some("axvel_definitely_missing_mcp_binary_12345".to_owned()),
            args: Vec::new(),
            env: Vec::new(),
            url: None,
            headers: Vec::new(),
            enabled: true,
        })
        .await
        .expect("upsert bad stdio");

    let bad_test = daemon
        .client
        .call::<McpTest>(McpTestParams {
            server: "bad-stdio".to_owned(),
            workspace: None,
        })
        .await
        .expect("test bad stdio");
    assert!(!bad_test.ok);
    assert_eq!(bad_test.server.status, McpServerState::Error);
    assert!(
        bad_test
            .error
            .as_deref()
            .unwrap_or("")
            .contains("failed to spawn MCP stdio server")
    );

    daemon.shutdown().await;
}

#[tokio::test]
async fn mcp_test_enforces_bounded_10s_timeout() {
    let daemon = spawn_test_daemon(None).await;

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/slow"))
        .respond_with(MockMcpResponder {
            expected_auth: None,
            delay: Some(Duration::from_secs(15)),
        })
        .mount(&server)
        .await;

    daemon
        .client
        .call::<McpUpsert>(McpUpsertParams {
            name: "slow-http".to_owned(),
            scope: ConfigScope::Global,
            workspace: None,
            transport: McpTransportKind::Http,
            command: None,
            args: Vec::new(),
            env: Vec::new(),
            url: Some(format!("{}/slow", server.uri())),
            headers: Vec::new(),
            enabled: true,
        })
        .await
        .expect("upsert slow http");

    let started = Instant::now();
    let res = daemon
        .client
        .call::<McpTest>(McpTestParams {
            server: "slow-http".to_owned(),
            workspace: None,
        })
        .await
        .expect("mcp.test slow");
    let elapsed = started.elapsed();

    assert!(!res.ok);
    assert_eq!(res.server.status, McpServerState::Error);
    assert!(
        elapsed >= Duration::from_secs(9) && elapsed < Duration::from_secs(13),
        "expected bounded ~10s timeout, took {elapsed:?}"
    );
    assert!(
        res.error
            .as_deref()
            .unwrap_or("")
            .contains("timed out after 10s"),
        "unexpected timeout error: {:?}",
        res.error
    );

    daemon.shutdown().await;
}

#[tokio::test]
async fn skills_upsert_traversal_rejection_toggle_reload_and_remove() {
    let daemon = spawn_test_daemon(None).await;

    // 1. Reject directory traversal & unsafe IDs.
    for bad_id in [
        "../escape",
        "nested/skill",
        "nested\\skill",
        ".hidden",
        "CON",
    ] {
        let err = daemon
            .client
            .call::<SkillsUpsert>(SkillsUpsertParams {
                id: Some(bad_id.to_owned()),
                name: "Bad Skill".to_owned(),
                description: "Should fail".to_owned(),
                scope: ConfigScope::Workspace,
                workspace: Some(daemon.workspace.clone()),
                triggers: Vec::new(),
                body: "Body".to_owned(),
                enabled: true,
            })
            .await
            .expect_err("expected path traversal rejection");
        match err {
            IpcError::Rpc { code, .. } => {
                assert_eq!(code, error_codes::INVALID_PARAMS);
            }
            other => panic!("expected Rpc INVALID_PARAMS error, got {other:?}"),
        }
    }

    // 2. Create workspace and global skills.
    let ws_skill = daemon
        .client
        .call::<SkillsUpsert>(SkillsUpsertParams {
            id: Some("rust-review".to_owned()),
            name: "Rust Review".to_owned(),
            description: "Check error handling and clippy".to_owned(),
            scope: ConfigScope::Workspace,
            workspace: Some(daemon.workspace.clone()),
            triggers: vec!["rust".to_owned(), "review".to_owned()],
            body: "# Rust Review\nCheck for unwrap().".to_owned(),
            enabled: true,
        })
        .await
        .expect("upsert ws skill");
    assert_eq!(ws_skill.id, "rust-review");
    assert_eq!(ws_skill.scope, ConfigScope::Workspace);
    assert!(ws_skill.enabled);
    assert_eq!(ws_skill.triggers, vec!["rust", "review"]);

    let global_skill = daemon
        .client
        .call::<SkillsUpsert>(SkillsUpsertParams {
            id: None,
            name: "Commit Checklist".to_owned(),
            description: "Conventional commit message rules".to_owned(),
            scope: ConfigScope::Global,
            workspace: None,
            triggers: vec!["git".to_owned()],
            body: "# Commit Checklist\nKeep subject <= 72 chars.".to_owned(),
            enabled: true,
        })
        .await
        .expect("upsert global skill");
    assert_eq!(global_skill.id, "commit-checklist");
    assert_eq!(global_skill.scope, ConfigScope::Global);

    // 3. Verify skills.list and active agent pointers.
    let listed = daemon
        .client
        .call::<SkillsList>(SkillsListParams {
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("skills.list");
    assert_eq!(listed.skills.len(), 2);
    {
        let guard = daemon.service.agent().skills().read().expect("read skills");
        assert_eq!(guard.pointers().len(), 2);
    }

    // 4. Toggle workspace skill off -> excluded from active pointers, still visible in skills.list.
    let toggled = daemon
        .client
        .call::<SkillsToggle>(SkillsToggleParams {
            id: "rust-review".to_owned(),
            enabled: false,
            scope: ConfigScope::Workspace,
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("skills.toggle off");
    assert!(!toggled.enabled);
    {
        let guard = daemon.service.agent().skills().read().expect("read skills");
        let ptrs = guard.pointers();
        assert_eq!(ptrs.len(), 1);
        assert_eq!(ptrs[0].name, "Commit Checklist");
    }

    // Toggle back on and edit SKILL.md externally -> skills.reload detects update immediately.
    let _ = daemon
        .client
        .call::<SkillsToggle>(SkillsToggleParams {
            id: "rust-review".to_owned(),
            enabled: true,
            scope: ConfigScope::Workspace,
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("skills.toggle on");

    fs::write(
        &ws_skill.path,
        "---\nname: \"Rust Review\"\ndescription: \"Updated externally\"\n---\nUpdated body",
    )
    .expect("modify SKILL.md externally");

    let reloaded = daemon
        .client
        .call::<SkillsReload>(SkillsReloadParams {
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("skills.reload");
    assert_eq!(reloaded.updated, vec!["Rust Review".to_owned()]);
    let updated_entry = reloaded
        .skills
        .iter()
        .find(|s| s.id == "rust-review")
        .expect("rust-review in reloaded");
    assert_eq!(updated_entry.body, "Updated body");

    // 5. Remove workspace skill cleanly.
    let removed = daemon
        .client
        .call::<SkillsRemove>(SkillsRemoveParams {
            id: "rust-review".to_owned(),
            scope: ConfigScope::Workspace,
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("skills.remove");
    assert!(removed.ok);
    assert!(!ws_skill.path.exists());

    let listed_after = daemon
        .client
        .call::<SkillsList>(SkillsListParams {
            workspace: Some(daemon.workspace.clone()),
        })
        .await
        .expect("skills.list after remove");
    assert_eq!(listed_after.skills.len(), 1);
    assert_eq!(listed_after.skills[0].id, "commit-checklist");

    daemon.shutdown().await;
}
