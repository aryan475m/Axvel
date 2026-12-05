use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axvel_inference::providers::anthropic::AnthropicConfig;
use axvel_inference::providers::gemini::GeminiConfig;
use axvel_inference::providers::mock::ProviderErrorKind;
use axvel_inference::providers::openai::OpenAiCompatConfig;
use axvel_inference::providers::{
    AnthropicProvider, CacheBreakpoint, ChatEvent, ChatRequest, Constraint, EndpointConfig,
    EndpointKind, GeminiProvider, LocalServerProbeTarget, MemorySecretStore, Message, MockProvider,
    OpenAiCompatProvider, Provider, ProviderCaps, ProviderError, ProviderRouter, Role,
    RoutingPolicy, ScriptedResponse, SecretStore, StopReason, ToolSpec,
    discover_local_servers_with_targets,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn collect_events(
    mut stream: axvel_inference::providers::ChatStream,
) -> Vec<Result<ChatEvent, ProviderError>> {
    let mut out = Vec::new();
    while let Some(item) = stream.next().await {
        out.push(item);
    }
    out
}

#[tokio::test]
async fn openai_compat_llama_extras_deltas_tool_calls_timings_and_tokenize() {
    let server = MockServer::start().await;

    let sse_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"think\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"a.rs\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: {\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":20},\"timings\":{\"prompt_n\":100,\"predicted_n\":20,\"cache_n\":80,\"prompt_per_second\":500.0,\"predicted_per_second\":65.5}}\n\n",
        "data: [DONE]\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_body),
        )
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "tokens": [1, 2, 3, 4, 5] })),
        )
        .mount(&server)
        .await;

    let provider = OpenAiCompatProvider::new(OpenAiCompatConfig {
        id: "local-llama".into(),
        base_url: format!("{}/v1", server.uri()),
        api_key: None,
        llama_cpp_extras: true,
        caps: ProviderCaps {
            tools: true,
            grammar: true,
            vision: false,
            prompt_cache: true,
            slots: true,
        },
    });

    let mut req = ChatRequest::new("qwen", vec![Message::text(Role::User, "Read a.rs")]);
    req.slot = Some(2);
    req.constraint = Some(Constraint::Gbnf("root ::= \"ok\"".into()));
    req.tools = Arc::from([ToolSpec {
        name: "read_file".into(),
        description: "Read file".into(),
        parameters: json!({"type": "object"}),
    }]);

    let stream = provider
        .stream(req, CancellationToken::new())
        .await
        .expect("start stream");
    let events: Vec<ChatEvent> = collect_events(stream)
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("all events ok");

    assert!(events.contains(&ChatEvent::ReasoningDelta("think".into())));
    assert!(events.contains(&ChatEvent::TextDelta("Hello ".into())));
    assert!(events.contains(&ChatEvent::ToolCallStart {
        id: "call_1".into(),
        name: "read_file".into(),
    }));
    assert!(events.contains(&ChatEvent::ToolCallDone {
        id: "call_1".into(),
        name: "read_file".into(),
        arguments: json!({"path": "a.rs"}),
    }));

    let usage = events
        .iter()
        .find_map(|e| match e {
            ChatEvent::Usage(u) => Some(u),
            _ => None,
        })
        .expect("usage event");
    assert_eq!(usage.prompt_tokens, 100);
    assert_eq!(usage.cached_prompt_tokens, 80);
    assert_eq!(usage.predicted_per_sec, Some(65.5));

    assert!(matches!(
        events.last(),
        Some(ChatEvent::Done {
            stop_reason: StopReason::ToolUse
        })
    ));

    // Verify llama.cpp extras sent in request body.
    let recorded = server.received_requests().await.expect("requests");
    let chat_req = recorded
        .iter()
        .find(|r| r.url.path() == "/v1/chat/completions")
        .expect("chat request");
    let body: Value = serde_json::from_slice(&chat_req.body).expect("json body");
    assert_eq!(body["id_slot"], 2);
    assert_eq!(body["cache_prompt"], true);
    assert_eq!(body["grammar"], "root ::= \"ok\"");

    // Verify /tokenize support.
    assert_eq!(provider.count_tokens("hello world").await.expect("tok"), 5);
}

#[tokio::test]
async fn openai_compat_handles_rate_limit_and_api_errors() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "3")
                .set_body_json(json!({"error": {"message": "slow down"}})),
        )
        .mount(&server)
        .await;

    let provider = OpenAiCompatProvider::new(OpenAiCompatConfig {
        id: "remote".into(),
        base_url: server.uri(),
        api_key: Some("secret".into()),
        llama_cpp_extras: false,
        caps: ProviderCaps::default(),
    });

    let Err(err) = provider
        .stream(
            ChatRequest::new("gpt-test", vec![Message::text(Role::User, "hi")]),
            CancellationToken::new(),
        )
        .await
    else {
        panic!("expected 429 error");
    };

    match err {
        ProviderError::RateLimited {
            retry_after_ms,
            message,
        } => {
            assert_eq!(retry_after_ms, Some(3000));
            assert_eq!(message, "slow down");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[tokio::test]
async fn anthropic_sse_prompt_cache_tools_and_usage() {
    let server = MockServer::start().await;

    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":50,\"cache_read_input_tokens\":40,\"cache_creation_input_tokens\":10}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Working...\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"search\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"q\\\":\\\"axvel\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":12}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", "ant-key"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&server)
        .await;

    let provider = AnthropicProvider::new(AnthropicConfig {
        id: "anthropic".into(),
        base_url: server.uri(),
        api_key: "ant-key".into(),
    });

    let mut req = ChatRequest::new(
        "claude-sonnet",
        vec![
            Message::text(Role::System, "frozen prefix"),
            Message::text(Role::User, "find axvel"),
        ],
    );
    req.cache_hints = vec![CacheBreakpoint { message_index: 0 }];

    let events: Vec<ChatEvent> = collect_events(
        provider
            .stream(req, CancellationToken::new())
            .await
            .expect("anthropic stream"),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()
    .expect("ok events");

    assert!(events.contains(&ChatEvent::TextDelta("Working...".into())));
    assert!(events.contains(&ChatEvent::ToolCallDone {
        id: "toolu_1".into(),
        name: "search".into(),
        arguments: json!({"q": "axvel"}),
    }));

    let usage = events
        .iter()
        .find_map(|e| match e {
            ChatEvent::Usage(u) => Some(u),
            _ => None,
        })
        .expect("usage");
    assert_eq!(usage.prompt_tokens, 50);
    assert_eq!(usage.completion_tokens, 12);
    assert_eq!(usage.cached_prompt_tokens, 40);
    assert_eq!(usage.cache_creation_tokens, 10);

    // Check cache_control breakpoint was attached to system block.
    let reqs = server.received_requests().await.expect("reqs");
    let body: Value = serde_json::from_slice(&reqs[0].body).expect("json");
    assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
}

#[tokio::test]
async fn gemini_sse_text_function_call_and_cached_usage() {
    let server = MockServer::start().await;

    let sse = concat!(
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Checking \"}]}}]}\n\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"list_files\",\"args\":{\"dir\":\".\"}}}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":80,\"candidatesTokenCount\":15,\"cachedContentTokenCount\":60}}\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1beta/models/gemini-2.5-pro:streamGenerateContent"))
        .and(header("x-goog-api-key", "gem-key"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&server)
        .await;

    let provider = GeminiProvider::new(GeminiConfig {
        id: "gemini".into(),
        base_url: server.uri(),
        api_key: "gem-key".into(),
    });

    let req = ChatRequest::new("gemini-2.5-pro", vec![Message::text(Role::User, "list")]);
    let events: Vec<ChatEvent> = collect_events(
        provider
            .stream(req, CancellationToken::new())
            .await
            .expect("gemini stream"),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()
    .expect("ok events");

    assert!(events.contains(&ChatEvent::TextDelta("Checking ".into())));
    assert!(events.iter().any(|e| matches!(
        e,
        ChatEvent::ToolCallDone { name, arguments, .. } if name == "list_files" && arguments == &json!({"dir": "."})
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        ChatEvent::Usage(u) if u.prompt_tokens == 80 && u.cached_prompt_tokens == 60
    )));
    assert!(matches!(
        events.last(),
        Some(ChatEvent::Done {
            stop_reason: StopReason::ToolUse
        })
    ));
}

#[tokio::test]
async fn mock_provider_cancellation_router_and_secret_store() {
    // 1. Mid-stream cancellation on MockProvider.
    let mock = MockProvider::new(
        "mock-1",
        vec![
            ScriptedResponse::Events(vec![
                ChatEvent::TextDelta("one".into()),
                ChatEvent::TextDelta("two".into()),
                ChatEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]),
            ScriptedResponse::Error(ProviderErrorKind::Api {
                status: 503,
                message: "unavailable".into(),
                retryable: true,
            }),
        ],
    )
    .with_event_delay(Duration::from_millis(40));

    let cancel = CancellationToken::new();
    let mut stream = mock
        .stream(
            ChatRequest::new("m", vec![Message::text(Role::User, "hi")]),
            cancel.clone(),
        )
        .await
        .expect("stream 1");
    let first = stream.next().await.expect("first item").expect("ok");
    assert_eq!(first, ChatEvent::TextDelta("one".into()));
    cancel.cancel();
    let second = stream.next().await.expect("cancelled item");
    assert!(matches!(second, Err(ProviderError::Cancelled)));
    assert_eq!(mock.recorded_requests().len(), 1);

    // Second scripted response returns configured error.
    let Err(err) = mock
        .stream(
            ChatRequest::new("m", vec![Message::text(Role::User, "hi2")]),
            CancellationToken::new(),
        )
        .await
    else {
        panic!("scripted error");
    };
    assert!(matches!(err, ProviderError::Api { status: 503, .. }));

    // 2. ProviderRouter policies + /v1/models probe.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "qwen-coder-7b" }]
        })))
        .mount(&server)
        .await;

    let remote = Arc::new(OpenAiCompatProvider::new(OpenAiCompatConfig {
        id: "remote-ep".into(),
        base_url: server.uri(),
        api_key: None,
        llama_cpp_extras: false,
        caps: ProviderCaps::default(),
    }));
    let local = Arc::new(MockProvider::new("local-ep", vec![]));

    let router = ProviderRouter::new(RoutingPolicy::PreferLocal);
    router.upsert(
        EndpointConfig {
            id: "remote-ep".into(),
            kind: EndpointKind::OpenAiCompat,
            base_url: Some(server.uri()),
            key_ref: None,
            is_local: false,
            default_model: None,
            models: vec![],
        },
        remote,
    );
    router.upsert(
        EndpointConfig {
            id: "local-ep".into(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: true,
            default_model: Some("local".into()),
            models: vec!["local".into()],
        },
        local,
    );

    assert_eq!(router.select(None).expect("prefer local").id(), "local-ep");

    let probed = router
        .probe_models("remote-ep", None)
        .await
        .expect("probe models");
    assert_eq!(probed, vec!["qwen-coder-7b"]);
    assert!(router.ewma_latency_ms("remote-ep").is_some());

    router.record_latency("local-ep", 200.0);
    router.record_latency("remote-ep", 10.0);
    router.set_policy(RoutingPolicy::LowestLatency);
    assert_eq!(
        router.select(None).expect("lowest latency").id(),
        "remote-ep"
    );

    let mut role_map = HashMap::new();
    role_map.insert("router".to_owned(), "local-ep".to_owned());
    router.set_policy(RoutingPolicy::RoleMap(role_map));
    assert_eq!(
        router.select(Some("router")).expect("role map").id(),
        "local-ep"
    );

    // 3. SecretStore round-trip (MemorySecretStore).
    let store = MemorySecretStore::new();
    assert_eq!(store.get_secret("openai").expect("get empty"), None);
    store.set_secret("openai", "sk-test-123").expect("set");
    assert_eq!(
        store.get_secret("openai").expect("get set"),
        Some("sk-test-123".into())
    );
    store.delete_secret("openai").expect("del");
    assert_eq!(store.get_secret("openai").expect("get deleted"), None);
}

#[test]
fn role_map_endpoint_model_specs_and_profile_selection() {
    let ep_a = Arc::new(MockProvider::new("ep-a", vec![]));
    let ep_b = Arc::new(MockProvider::new("ep-b", vec![]));

    let router = ProviderRouter::new(RoutingPolicy::PreferLocal);
    router.upsert(
        EndpointConfig {
            id: "ep-a".into(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: true,
            default_model: Some("default-a".into()),
            models: vec!["default-a".into(), "planner-large".into()],
        },
        ep_a,
    );
    router.upsert(
        EndpointConfig {
            id: "ep-b".into(),
            kind: EndpointKind::Mock,
            base_url: None,
            key_ref: None,
            is_local: false,
            default_model: Some("default-b".into()),
            models: vec!["default-b".into(), "coder-fast".into()],
        },
        ep_b,
    );

    let mut roles = HashMap::new();
    roles.insert("planner".to_owned(), "ep-a::planner-large".to_owned());
    roles.insert("coder".to_owned(), "ep-b::coder-fast".to_owned());
    router.set_policy(RoutingPolicy::RoleMap(roles));

    assert!(router.has_distinct_roles("planner", "coder"));
    assert!(router.has_distinct_roles("planner", "executor"));

    let (p_plan, m_plan) = router
        .select_with_profile(Some("orchestrator"), Some("planner"))
        .expect("planner");
    assert_eq!(p_plan.id(), "ep-a");
    assert_eq!(m_plan, "planner-large");

    // `executor` falls back to `coder` when `executor` isn't explicitly set.
    let (p_exec, m_exec) = router
        .select_with_profile(None, Some("executor"))
        .expect("executor");
    assert_eq!(p_exec.id(), "ep-b");
    assert_eq!(m_exec, "coder-fast");

    // Explicit `endpoint::model` profile overrides RoleMap.
    let (p_ovr, m_ovr) = router
        .select_with_profile(Some("ep-a::default-a"), Some("executor"))
        .expect("explicit profile");
    assert_eq!(p_ovr.id(), "ep-a");
    assert_eq!(m_ovr, "default-a");
}

#[tokio::test]
async fn openai_list_models_filters_non_chat_and_sends_bearer() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer sk-openai-test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                { "id": "gpt-4o" },
                { "id": "text-embedding-3-large" },
                { "id": "tts-1-hd" },
                { "id": "whisper-1" },
                { "id": "dall-e-3" },
                { "id": "omni-moderation-latest" },
                { "id": "gpt-4o-realtime-preview" },
                { "id": "babbage-002" },
                { "id": "gpt-3.5-turbo-instruct" },
                { "id": "o3-mini" },
                { "id": "gpt-4o" }
            ]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v1/models"))
        .and(header("authorization", "Bearer sk-or-test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                { "id": "qwen/qwen-2.5-coder-32b-instruct" },
                { "id": "openai/text-embedding-3-small" }
            ]
        })))
        .mount(&server)
        .await;

    let openai = OpenAiCompatProvider::new(OpenAiCompatConfig {
        id: "openai".into(),
        base_url: format!("{}/v1", server.uri()),
        api_key: Some("sk-openai-test".into()),
        llama_cpp_extras: false,
        caps: ProviderCaps::default(),
    });
    let models = openai.list_models().await.expect("openai list_models");
    assert_eq!(models, vec!["gpt-4o", "o3-mini"]);

    let openrouter = OpenAiCompatProvider::new(OpenAiCompatConfig {
        id: "openrouter".into(),
        base_url: format!("{}/api/v1", server.uri()),
        api_key: Some("sk-or-test".into()),
        llama_cpp_extras: false,
        caps: ProviderCaps::default(),
    });
    let or_models = openrouter
        .list_models()
        .await
        .expect("openrouter list_models");
    assert_eq!(or_models, vec!["qwen/qwen-2.5-coder-32b-instruct"]);
}

#[tokio::test]
async fn anthropic_list_models_sends_headers_and_parses_ids() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("x-api-key", "sk-ant-test"))
        .and(header("anthropic-version", "2023-06-01"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                { "id": "claude-sonnet-4-5" },
                { "id": "claude-3-5-haiku-latest" }
            ]
        })))
        .mount(&server)
        .await;

    let provider = AnthropicProvider::new(AnthropicConfig {
        id: "anthropic".into(),
        base_url: server.uri(),
        api_key: "sk-ant-test".into(),
    });

    let models = provider.list_models().await.expect("anthropic list_models");
    assert_eq!(models, vec!["claude-sonnet-4-5", "claude-3-5-haiku-latest"]);
}

#[tokio::test]
async fn gemini_list_models_strips_prefix_and_filters_generate_content() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1beta/models"))
        .and(header("x-goog-api-key", "AIza-test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "models": [
                {
                    "name": "models/gemini-2.5-pro",
                    "supportedGenerationMethods": ["generateContent", "countTokens"]
                },
                {
                    "name": "models/gemini-2.5-flash",
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-2.5-flash-preview-tts",
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/text-embedding-004",
                    "supportedGenerationMethods": ["embedContent"]
                },
                {
                    "name": "models/aqa",
                    "supportedGenerationMethods": ["generateAnswer"]
                }
            ]
        })))
        .mount(&server)
        .await;

    let provider = GeminiProvider::new(GeminiConfig {
        id: "gemini".into(),
        base_url: server.uri(),
        api_key: "AIza-test".into(),
    });

    let models = provider.list_models().await.expect("gemini list_models");
    assert_eq!(models, vec!["gemini-2.5-pro", "gemini-2.5-flash"]);
}

#[tokio::test]
async fn discover_local_servers_probes_ollama_lmstudio_fallback_and_llama_server() {
    let ollama = MockServer::start().await;
    let lmstudio_fallback = MockServer::start().await;
    let lmstudio_native = MockServer::start().await;
    let llama_server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                { "id": "qwen2.5-coder:7b" },
                { "id": "nomic-embed-text:latest" }
            ]
        })))
        .mount(&ollama)
        .await;

    // LM Studio /api/v1/models fails -> falls back to /v1/models
    Mock::given(method("GET"))
        .and(path("/api/v1/models"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&lmstudio_fallback)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "deepseek-r1-distill-qwen-7b" }]
        })))
        .mount(&lmstudio_fallback)
        .await;

    // LM Studio native /api/v1/models payload
    Mock::given(method("GET"))
        .and(path("/api/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "models": [
                { "type": "llm", "key": "lmstudio-community/qwen2.5-7b-instruct" },
                { "type": "embedding", "key": "text-embedding-nomic" }
            ]
        })))
        .mount(&lmstudio_native)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "local-coder.gguf" }]
        })))
        .mount(&llama_server)
        .await;

    let targets = vec![
        LocalServerProbeTarget {
            id: "local-ollama".into(),
            label: "Ollama".into(),
            base_url: format!("{}/v1", ollama.uri()),
            probe_urls: vec![format!("{}/v1/models", ollama.uri())],
        },
        LocalServerProbeTarget {
            id: "local-lmstudio".into(),
            label: "LM Studio".into(),
            base_url: format!("{}/v1", lmstudio_fallback.uri()),
            probe_urls: vec![
                format!("{}/api/v1/models", lmstudio_fallback.uri()),
                format!("{}/v1/models", lmstudio_fallback.uri()),
            ],
        },
        LocalServerProbeTarget {
            id: "local-lmstudio-native".into(),
            label: "LM Studio Native".into(),
            base_url: format!("{}/v1", lmstudio_native.uri()),
            probe_urls: vec![
                format!("{}/api/v1/models", lmstudio_native.uri()),
                format!("{}/v1/models", lmstudio_native.uri()),
            ],
        },
        LocalServerProbeTarget {
            id: "local-llama-server".into(),
            label: "llama-server".into(),
            base_url: format!("{}/v1", llama_server.uri()),
            probe_urls: vec![format!("{}/v1/models", llama_server.uri())],
        },
        LocalServerProbeTarget {
            id: "dead-server".into(),
            label: "Dead".into(),
            base_url: "http://127.0.0.1:9/v1".into(),
            probe_urls: vec!["http://127.0.0.1:9/v1/models".into()],
        },
    ];

    let found = discover_local_servers_with_targets(&targets, Duration::from_millis(500)).await;
    assert_eq!(found.len(), 4);
    assert_eq!(found[0].id, "local-ollama");
    assert_eq!(found[0].models, vec!["qwen2.5-coder:7b"]);
    assert_eq!(found[1].id, "local-lmstudio");
    assert_eq!(found[1].models, vec!["deepseek-r1-distill-qwen-7b"]);
    assert_eq!(found[2].id, "local-lmstudio-native");
    assert_eq!(
        found[2].models,
        vec!["lmstudio-community/qwen2.5-7b-instruct"]
    );
    assert_eq!(found[3].id, "local-llama-server");
    assert_eq!(found[3].models, vec!["local-coder.gguf"]);
}
