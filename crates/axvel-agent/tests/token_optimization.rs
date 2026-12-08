//! Tests for progressive skill disclosure, `/slug` pre-loading, `load_skill` deduplication,
//! deferred MCP tool discovery (`mcp_search_tools` + `mcp_call` policy), and MCP JSON parsing.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::sync::{Arc, Mutex, RwLock};

use axvel_agent::{
    AgentRunner, ApprovalBroker, ApprovePolicy, ContextEngine, McpHost, McpServerConfig,
    McpToolSchema, McpTransport, PolicyConfig, PolicyDecision, PolicyEngine, PolicyRule,
    ReadTracker, RuleMatch, SkillRegistry, ToolCtx, ToolRegistry, extract_mcp_mentions,
    extract_slash_skill_slugs, parse_mcp_servers_json,
};
use axvel_core::config::ContextConfig;
use axvel_core::{BlobStore, EventBus, Store};
use axvel_inference::providers::{
    ChatEvent, EndpointConfig, EndpointKind, MockProvider, ProviderRouter, RoutingPolicy,
    ScriptedResponse, StopReason,
};
use axvel_protocol::methods::{ContentPart, SessionMode};
use serde_json::json;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn base_prompt_stays_compact_and_deterministically_sorted() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(ws.join(".axvel/skills/zebra-skill")).expect("mkdir zebra");
    fs::create_dir_all(ws.join(".axvel/skills/alpha-skill")).expect("mkdir alpha");

    let secret_body_alpha = "UNIQUE_ALPHA_BODY_SHOULD_NOT_BE_IN_TIER1_BASE_PROMPT";
    let secret_body_zebra = "UNIQUE_ZEBRA_BODY_SHOULD_NOT_BE_IN_TIER1_BASE_PROMPT";
    fs::write(
        ws.join(".axvel/skills/alpha-skill/SKILL.md"),
        format!(
            "---\nname: Alpha Skill\ndescription: First sorted skill\n---\n{secret_body_alpha}\n"
        ),
    )
    .expect("write alpha");
    fs::write(
        ws.join(".axvel/skills/zebra-skill/SKILL.md"),
        format!(
            "---\nname: Zebra Skill\ndescription: Second sorted skill\n---\n{secret_body_zebra}\n"
        ),
    )
    .expect("write zebra");

    let skills = SkillRegistry::discover(None, Some(&ws)).expect("discover");
    let pointers = skills.pointers();

    let host = McpHost::new();
    host.add_server(McpServerConfig {
        name: "github".to_owned(),
        transport: McpTransport::Http {
            url: "http://127.0.0.1:9999/mcp".to_owned(),
            headers: BTreeMap::new(),
        },
        enabled: true,
    })
    .await;
    host.register_cached_tools(
        "github",
        vec![
            McpToolSchema {
                server: "github".to_owned(),
                tool: "create_issue".to_owned(),
                description: "Create a GitHub issue".to_owned(),
                input_schema: json!({
                    "$schema": "http://json-schema.org/draft-07/schema#",
                    "type": "object",
                    "properties": { "VERBOSE_SCHEMA_PROP_TOKEN": { "type": "string" } }
                }),
                schema_version: 1,
            },
            McpToolSchema {
                server: "github".to_owned(),
                tool: "get_pr".to_owned(),
                description: "Get pull request".to_owned(),
                input_schema: json!({ "type": "object" }),
                schema_version: 1,
            },
            McpToolSchema {
                server: "github".to_owned(),
                tool: "list_commits".to_owned(),
                description: "List commits".to_owned(),
                input_schema: json!({ "type": "object" }),
                schema_version: 1,
            },
            McpToolSchema {
                server: "github".to_owned(),
                tool: "search_code".to_owned(),
                description: "Search code".to_owned(),
                input_schema: json!({ "type": "object" }),
                schema_version: 1,
            },
        ],
    )
    .await
    .expect("register tools");

    let mcp_dir = host.list_directory().await;
    let registry = ToolRegistry::standard();
    let ctx = ContextEngine::initialize(
        &ws,
        SessionMode::Direct,
        ContextConfig::default(),
        registry.specs(),
        &pointers,
        &mcp_dir,
    );

    let sys = ctx.frozen_prefix().system_message.joined_text();
    assert!(sys.contains("- alpha-skill: First sorted skill"));
    assert!(sys.contains("- zebra-skill: Second sorted skill"));
    assert!(
        sys.find("- alpha-skill:").expect("alpha") < sys.find("- zebra-skill:").expect("zebra")
    );
    assert!(sys.contains("- github: 4 tools (create_issue, get_pr, list_commits, ...)"));

    // Tier 1 must never dump full SKILL.md bodies or full MCP JSON tool schemas.
    assert!(!sys.contains(secret_body_alpha));
    assert!(!sys.contains(secret_body_zebra));
    assert!(!sys.contains("VERBOSE_SCHEMA_PROP_TOKEN"));

    // Tools array contains fixed meta-tools (load_skill, mcp_search_tools, mcp_call), not raw MCP tools.
    let tool_names: Vec<&str> = ctx
        .frozen_prefix()
        .tools
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert!(tool_names.contains(&"load_skill"));
    assert!(tool_names.contains(&"mcp_search_tools"));
    assert!(tool_names.contains(&"mcp_call"));
    assert!(!tool_names.contains(&"create_issue"));
    assert!(!tool_names.contains(&"describe_tool"));
}

#[tokio::test]
async fn explicit_slash_slug_preloads_only_requested_skill() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(ws.join(".axvel/skills/building-data-apps")).expect("mkdir bda");
    fs::create_dir_all(ws.join(".axvel/skills/other-skill")).expect("mkdir other");

    fs::write(
        ws.join(".axvel/skills/building-data-apps/SKILL.md"),
        "---\nname: Building Data Apps\ndescription: Build Streamlit or React data dashboards\n---\nSTEP_BY_STEP_DASHBOARD_INSTRUCTIONS\n",
    )
    .expect("write bda");
    fs::write(
        ws.join(".axvel/skills/other-skill/SKILL.md"),
        "---\nname: Other Skill\ndescription: Unrelated skill\n---\nUNRELATED_OTHER_SKILL_BODY\n",
    )
    .expect("write other");

    assert_eq!(
        extract_slash_skill_slugs("Please use /building-data-apps on /src/app.ts, thanks!"),
        vec!["building-data-apps".to_owned()]
    );
    assert_eq!(
        extract_mcp_mentions(
            "Check @mcp:github and @postgres for issues",
            &["postgres".to_owned()]
        ),
        vec!["github".to_owned(), "postgres".to_owned()]
    );

    let store = Store::open_in_memory().await.expect("store");
    let blobs = BlobStore::new(tmp.path().join("blobs")).expect("blobs");
    let bus = EventBus::new(store.clone(), 128);
    let mock = Arc::new(MockProvider::new(
        "mock",
        vec![ScriptedResponse::Events(vec![
            ChatEvent::TextDelta("Applying dashboard skill.".to_owned()),
            ChatEvent::Done {
                stop_reason: StopReason::EndTurn,
            },
        ])],
    ));

    let router = Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal));
    router.upsert(
        EndpointConfig {
            id: "mock".to_owned(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: true,
            default_model: Some("mock-1".to_owned()),
            models: vec!["mock-1".to_owned()],
        },
        mock.clone(),
    );

    let skills = SkillRegistry::discover(None, Some(&ws)).expect("discover");
    let runner = AgentRunner::new(
        store.clone(),
        blobs,
        bus,
        router,
        Arc::new(RwLock::new(PolicyEngine::default())),
        Arc::new(ApprovalBroker::new()),
        Arc::new(RwLock::new(skills)),
        Arc::new(McpHost::new()),
        Arc::new(ToolRegistry::standard()),
        ContextConfig::default(),
    );

    let session = store
        .create_session(&ws, "slash test", SessionMode::Direct, None)
        .await
        .expect("session");
    let turn = runner
        .run_turn(
            &session.id,
            vec![ContentPart::Text {
                text: "/building-data-apps create sales dashboard".to_owned(),
            }],
        )
        .await
        .expect("run_turn");
    assert_eq!(turn.status, "completed");

    let reqs = mock.recorded_requests();
    assert_eq!(reqs.len(), 1);
    let all_prompt_text: String = reqs[0]
        .messages
        .iter()
        .map(|m| m.joined_text())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all_prompt_text.contains("STEP_BY_STEP_DASHBOARD_INSTRUCTIONS"));
    assert!(!all_prompt_text.contains("UNRELATED_OTHER_SKILL_BODY"));
}

#[tokio::test]
async fn load_skill_deduplicates_repeat_calls_in_same_session() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(ws.join(".axvel/skills/building-data-apps")).expect("mkdir");
    fs::write(
        ws.join(".axvel/skills/building-data-apps/SKILL.md"),
        "---\nname: Building Data Apps\ndescription: Data dashboard workflow\n---\nFULL_SKILL_BODY_PAYLOAD\n",
    )
    .expect("write");

    let store = Store::open_in_memory().await.expect("store");
    let session = store
        .create_session(&ws, "dedup", SessionMode::Direct, None)
        .await
        .expect("session");
    let blobs = BlobStore::new(tmp.path().join("blobs")).expect("blobs");
    let tracker = Mutex::new(ReadTracker::new());
    let loaded_skills = Mutex::new(HashSet::new());
    let skills = RwLock::new(SkillRegistry::discover(None, Some(&ws)).expect("discover"));
    let mcp = McpHost::new();
    let cancel = CancellationToken::new();
    let registry = ToolRegistry::standard();
    let load_tool = registry.get("load_skill").expect("load_skill");

    let ctx = ToolCtx {
        session_id: &session.id,
        turn_idx: 1,
        workspace_root: &ws,
        store: &store,
        blobs: &blobs,
        spill_threshold_bytes: 8192,
        read_tracker: &tracker,
        loaded_skills: &loaded_skills,
        skills: &skills,
        mcp: &mcp,
        browser: None,
        cancel: &cancel,
    };

    let first = load_tool
        .call(&ctx, json!({ "slug": "building-data-apps" }))
        .await
        .expect("first load");
    assert!(first.content.contains("FULL_SKILL_BODY_PAYLOAD"));

    let second = load_tool
        .call(&ctx, json!({ "slug": "building-data-apps" }))
        .await
        .expect("second load");
    assert!(!second.content.contains("FULL_SKILL_BODY_PAYLOAD"));
    assert!(second.content.contains("already loaded in this session"));
}

#[tokio::test]
async fn mcp_search_tools_bounded_and_mcp_call_respects_policy() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&ws).expect("mkdir");
    let store = Store::open_in_memory().await.expect("store");
    let session = store
        .create_session(&ws, "mcp search", SessionMode::Direct, None)
        .await
        .expect("session");
    let blobs = BlobStore::new(tmp.path().join("blobs")).expect("blobs");
    let tracker = Mutex::new(ReadTracker::new());
    let loaded_skills = Mutex::new(HashSet::new());
    let skills = RwLock::new(SkillRegistry::load_from_roots(vec![]).expect("skills"));

    let mcp = McpHost::new();
    mcp.add_server(McpServerConfig {
        name: "github".to_owned(),
        transport: McpTransport::Http {
            url: "http://127.0.0.1:9999/mcp".to_owned(),
            headers: BTreeMap::new(),
        },
        enabled: true,
    })
    .await;

    let mut tools = Vec::new();
    for i in 1..=8 {
        tools.push(McpToolSchema {
            server: "github".to_owned(),
            tool: format!("issue_op_{i}"),
            description: format!("Perform issue operation {i}\nVerbose second line ignored."),
            input_schema: json!({
                "$schema": "http://json-schema.org/draft-07/schema#",
                "title": "VerboseTitle",
                "additionalProperties": false,
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "examples": ["owner/repo"],
                        "description": "Target repository slug"
                    }
                },
                "required": ["repo"]
            }),
            schema_version: 1,
        });
    }
    mcp.register_cached_tools("github", tools)
        .await
        .expect("register");

    let cancel = CancellationToken::new();
    let registry = ToolRegistry::standard();
    let search_tool = registry.get("mcp_search_tools").expect("mcp_search_tools");
    let call_tool = registry.get("mcp_call").expect("mcp_call");

    let ctx = ToolCtx {
        session_id: &session.id,
        turn_idx: 1,
        workspace_root: &ws,
        store: &store,
        blobs: &blobs,
        spill_threshold_bytes: 65536,
        read_tracker: &tracker,
        loaded_skills: &loaded_skills,
        skills: &skills,
        mcp: &mcp,
        browser: None,
        cancel: &cancel,
    };

    let search_out = search_tool
        .call(&ctx, json!({ "query": "issue" }))
        .await
        .expect("search");
    let parsed: Vec<serde_json::Value> =
        serde_json::from_str(&search_out.content).expect("json array");
    assert_eq!(parsed.len(), 5);
    assert!(!search_out.content.contains("$schema"));
    assert!(!search_out.content.contains("VerboseTitle"));
    assert!(!search_out.content.contains("additionalProperties"));
    assert!(!search_out.content.contains("Verbose second line ignored"));

    // Verify mcp_call routes through PolicyEngine (Net effect -> Ask in Strict, Allow in Auto, Deny with rule).
    let fx = call_tool.effects(
        &ws,
        &json!({ "server": "github", "tool": "issue_op_1", "arguments": { "repo": "a/b" } }),
    );
    let strict_policy = PolicyEngine::new(PolicyConfig {
        approve_policy: ApprovePolicy::Strict,
        rules: Vec::new(),
    });
    assert_eq!(
        strict_policy.evaluate(None, "mcp_call", &fx).decision,
        PolicyDecision::Ask
    );

    let deny_policy = PolicyEngine::new(PolicyConfig {
        approve_policy: ApprovePolicy::Auto,
        rules: vec![PolicyRule {
            tool: "mcp_call".to_owned(),
            match_criteria: RuleMatch {
                host: vec!["mcp://github/issue_op_1".to_owned()],
                ..RuleMatch::default()
            },
            decision: PolicyDecision::Deny,
            reason: Some("blocked in test".to_owned()),
        }],
    });
    assert_eq!(
        deny_policy.evaluate(None, "mcp_call", &fx).decision,
        PolicyDecision::Deny
    );
}

#[test]
fn json_paste_parser_handles_mcp_servers_and_detects_secrets() {
    let claude_json = r#"{
        "mcpServers": {
            "github": {
                "command": "npx",
                "args": ["-y", "@modelcontextprotocol/server-github"],
                "env": {
                    "GITHUB_PERSONAL_ACCESS_TOKEN": "ghp_secret_123",
                    "NODE_ENV": "production"
                }
            },
            "remote-docs": {
                "type": "http",
                "url": "https://docs.example.com/mcp",
                "headers": {
                    "Authorization": "Bearer abc",
                    "X-Client": "axvel"
                }
            }
        }
    }"#;

    let parsed = parse_mcp_servers_json(claude_json).expect("parse mcpServers");
    assert_eq!(parsed.len(), 2);

    let github = &parsed[0];
    assert_eq!(github.name, "github");
    assert_eq!(github.transport, "stdio");
    assert_eq!(github.command.as_deref(), Some("npx"));
    assert_eq!(
        github.args,
        vec![
            "-y".to_owned(),
            "@modelcontextprotocol/server-github".to_owned()
        ]
    );
    let token_kv = github
        .env
        .iter()
        .find(|kv| kv.key == "GITHUB_PERSONAL_ACCESS_TOKEN")
        .expect("token env");
    assert!(token_kv.is_secret);
    let node_kv = github
        .env
        .iter()
        .find(|kv| kv.key == "NODE_ENV")
        .expect("node env");
    assert!(!node_kv.is_secret);

    let remote = &parsed[1];
    assert_eq!(remote.name, "remote-docs");
    assert_eq!(remote.transport, "http");
    assert_eq!(remote.url.as_deref(), Some("https://docs.example.com/mcp"));
    let auth_hdr = remote
        .headers
        .iter()
        .find(|kv| kv.key == "Authorization")
        .expect("auth header");
    assert!(auth_hdr.is_secret);
    let client_hdr = remote
        .headers
        .iter()
        .find(|kv| kv.key == "X-Client")
        .expect("client header");
    assert!(!client_hdr.is_secret);

    // Single-server JSON object also works cleanly.
    let single = parse_mcp_servers_json(
        r#"{ "name": "fetch", "command": "uvx", "args": ["mcp-server-fetch"] }"#,
    )
    .expect("parse single");
    assert_eq!(single.len(), 1);
    assert_eq!(single[0].name, "fetch");
}
