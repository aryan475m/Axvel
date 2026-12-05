//! Anthropic Messages SSE provider with explicit `cache_control` breakpoints.

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::providers::discovery::filter_chat_models;
use crate::providers::error::ProviderError;
use crate::providers::openai::async_stream_from_rx;
use crate::providers::types::{
    ChatEvent, ChatRequest, ChatStream, Message, MessagePart, ProviderCaps, Role, StopReason,
    TokenUsage,
};
use crate::providers::{Provider, ensure_success_response, estimate_tokens_heuristic};

const DEFAULT_ANTHROPIC_URL: &str = "https://api.anthropic.com";
const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Configuration for [`AnthropicProvider`].
#[derive(Debug, Clone)]
pub struct AnthropicConfig {
    /// Logical provider ID.
    pub id: String,
    /// Base URL without trailing slash (defaults to `https://api.anthropic.com`).
    pub base_url: String,
    /// Anthropic API key.
    pub api_key: String,
}

impl AnthropicConfig {
    /// Construct configuration targeting the official Anthropic API.
    #[must_use]
    pub fn new(id: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            base_url: DEFAULT_ANTHROPIC_URL.to_owned(),
            api_key: api_key.into(),
        }
    }
}

/// Anthropic Messages API SSE streaming provider.
#[derive(Clone)]
pub struct AnthropicProvider {
    cfg: AnthropicConfig,
    client: reqwest::Client,
}

impl AnthropicProvider {
    /// Construct an Anthropic provider with a default `reqwest::Client`.
    #[must_use]
    pub fn new(cfg: AnthropicConfig) -> Self {
        Self {
            cfg,
            client: reqwest::Client::new(),
        }
    }

    /// Construct with an existing `reqwest::Client`.
    #[must_use]
    pub fn with_client(cfg: AnthropicConfig, client: reqwest::Client) -> Self {
        Self { cfg, client }
    }

    fn messages_url(&self) -> String {
        let base = self.cfg.base_url.trim_end_matches('/');
        if base.ends_with("/v1") {
            format!("{base}/messages")
        } else {
            format!("{base}/v1/messages")
        }
    }

    fn models_url(&self) -> String {
        let base = self.cfg.base_url.trim_end_matches('/');
        if base.ends_with("/v1") {
            format!("{base}/models")
        } else {
            format!("{base}/v1/models")
        }
    }

    fn build_request_body(&self, req: &ChatRequest) -> Value {
        let breakpoints: HashSet<usize> = req.cache_hints.iter().map(|b| b.message_index).collect();

        let mut system_blocks = Vec::new();
        let mut messages = Vec::new();

        for (idx, msg) in req.messages.iter().enumerate() {
            let cached = breakpoints.contains(&idx);
            if msg.role == Role::System {
                let text = msg.joined_text();
                if !text.is_empty() {
                    let mut block = json!({ "type": "text", "text": text });
                    if cached {
                        block["cache_control"] = json!({ "type": "ephemeral" });
                    }
                    system_blocks.push(block);
                }
                continue;
            }
            if let Some(encoded) = encode_anthropic_message(msg, cached) {
                messages.push(encoded);
            }
        }

        let mut body = json!({
            "model": req.model,
            "messages": messages,
            "max_tokens": req.max_tokens,
            "temperature": req.temperature,
            "stream": true,
        });

        if !system_blocks.is_empty() {
            body["system"] = Value::Array(system_blocks);
        }

        if !req.tools.is_empty() {
            let tools: Vec<Value> = req
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "input_schema": t.parameters,
                    })
                })
                .collect();
            body["tools"] = Value::Array(tools);
        }

        body
    }
}

#[async_trait]
impl Provider for AnthropicProvider {
    fn id(&self) -> &str {
        &self.cfg.id
    }

    fn caps(&self) -> ProviderCaps {
        ProviderCaps {
            tools: true,
            grammar: false,
            vision: true,
            prompt_cache: true,
            slots: false,
        }
    }

    async fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ChatStream, ProviderError> {
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }

        let url = self.messages_url();
        let body = self.build_request_body(&req);
        let req_builder = self
            .client
            .post(&url)
            .header("x-api-key", &self.cfg.api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .json(&body);

        let resp = tokio::select! {
            () = cancel.cancelled() => return Err(ProviderError::Cancelled),
            res = req_builder.send() => res?,
        };
        let resp = ensure_success_response(resp).await?;

        let (tx, rx) = mpsc::channel::<Result<ChatEvent, ProviderError>>(64);
        tokio::spawn(async move {
            drive_anthropic_sse(resp, tx, cancel).await;
        });

        Ok(async_stream_from_rx(rx))
    }

    async fn count_tokens(&self, text: &str) -> Result<usize, ProviderError> {
        Ok(estimate_tokens_heuristic(text))
    }

    async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        let url = self.models_url();
        let resp = self
            .client
            .get(&url)
            .timeout(Duration::from_secs(10))
            .header("x-api-key", &self.cfg.api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .send()
            .await?;
        let resp = ensure_success_response(resp).await?;
        let payload: Value = resp.json().await?;
        let raw_ids = payload
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_owned));
        Ok(filter_chat_models(raw_ids))
    }
}

struct ActiveToolBlock {
    id: String,
    name: String,
    json_buf: String,
}

async fn drive_anthropic_sse(
    resp: reqwest::Response,
    tx: mpsc::Sender<Result<ChatEvent, ProviderError>>,
    cancel: CancellationToken,
) {
    let mut es = resp.bytes_stream().eventsource();
    let mut active_tools: BTreeMap<usize, ActiveToolBlock> = BTreeMap::new();
    let mut usage = TokenUsage::default();
    let mut stop_reason = StopReason::EndTurn;
    let mut sent_done = false;

    loop {
        let next = tokio::select! {
            () = cancel.cancelled() => {
                let _ = tx.send(Err(ProviderError::Cancelled)).await;
                return;
            }
            item = es.next() => item,
        };

        let Some(event_res) = next else {
            break;
        };

        let ev = match event_res {
            Ok(e) => e,
            Err(err) => {
                let _ = tx.send(Err(ProviderError::Stream(err.to_string()))).await;
                return;
            }
        };

        let data = ev.data.trim();
        if data.is_empty() {
            continue;
        }

        let payload: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(err) => {
                let _ = tx.send(Err(ProviderError::Json(err))).await;
                return;
            }
        };

        let event_type = if ev.event.is_empty() {
            payload
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned()
        } else {
            ev.event
        };

        match event_type.as_str() {
            "message_start" => {
                if let Some(u) = payload.pointer("/message/usage") {
                    apply_anthropic_usage(&mut usage, u);
                }
            }
            "content_block_start" => {
                let idx = payload
                    .get("index")
                    .and_then(|v| v.as_u64())
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or(0);
                if let Some(block) = payload.get("content_block")
                    && block.get("type").and_then(|v| v.as_str()) == Some("tool_use")
                {
                    let id = block
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_owned();
                    let name = block
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_owned();
                    active_tools.insert(
                        idx,
                        ActiveToolBlock {
                            id: id.clone(),
                            name: name.clone(),
                            json_buf: String::new(),
                        },
                    );
                    if tx
                        .send(Ok(ChatEvent::ToolCallStart { id, name }))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
            "content_block_delta" => {
                let idx = payload
                    .get("index")
                    .and_then(|v| v.as_u64())
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or(0);
                if let Some(delta) = payload.get("delta") {
                    match delta.get("type").and_then(|v| v.as_str()) {
                        Some("text_delta") => {
                            if let Some(text) = delta.get("text").and_then(|v| v.as_str())
                                && !text.is_empty()
                                && tx
                                    .send(Ok(ChatEvent::TextDelta(text.to_owned())))
                                    .await
                                    .is_err()
                            {
                                return;
                            }
                        }
                        Some("thinking_delta") => {
                            if let Some(thinking) = delta.get("thinking").and_then(|v| v.as_str())
                                && !thinking.is_empty()
                                && tx
                                    .send(Ok(ChatEvent::ReasoningDelta(thinking.to_owned())))
                                    .await
                                    .is_err()
                            {
                                return;
                            }
                        }
                        Some("input_json_delta") => {
                            if let Some(partial) =
                                delta.get("partial_json").and_then(|v| v.as_str())
                                && let Some(tool) = active_tools.get_mut(&idx)
                            {
                                tool.json_buf.push_str(partial);
                                if tx
                                    .send(Ok(ChatEvent::ToolCallArgsDelta {
                                        id: tool.id.clone(),
                                        delta: partial.to_owned(),
                                    }))
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            "content_block_stop" => {
                let idx = payload
                    .get("index")
                    .and_then(|v| v.as_u64())
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or(0);
                if let Some(tool) = active_tools.remove(&idx) {
                    let arguments = if tool.json_buf.trim().is_empty() {
                        json!({})
                    } else {
                        serde_json::from_str(&tool.json_buf)
                            .unwrap_or_else(|_| json!({ "_raw": tool.json_buf }))
                    };
                    if tx
                        .send(Ok(ChatEvent::ToolCallDone {
                            id: tool.id,
                            name: tool.name,
                            arguments,
                        }))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
            "message_delta" => {
                if let Some(reason) = payload
                    .pointer("/delta/stop_reason")
                    .and_then(|v| v.as_str())
                {
                    stop_reason = match reason {
                        "end_turn" => StopReason::EndTurn,
                        "tool_use" => StopReason::ToolUse,
                        "max_tokens" => StopReason::MaxTokens,
                        _ => StopReason::Other,
                    };
                }
                if let Some(u) = payload.get("usage") {
                    apply_anthropic_usage(&mut usage, u);
                }
            }
            "message_stop" => {
                let _ = tx.send(Ok(ChatEvent::Usage(usage.clone()))).await;
                let _ = tx.send(Ok(ChatEvent::Done { stop_reason })).await;
                sent_done = true;
                break;
            }
            "error" => {
                let msg = payload
                    .pointer("/error/message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("anthropic stream error")
                    .to_owned();
                let _ = tx
                    .send(Err(ProviderError::Api {
                        status: 500,
                        message: msg,
                        retryable: true,
                    }))
                    .await;
                return;
            }
            _ => {}
        }
    }

    if !sent_done {
        let _ = tx.send(Ok(ChatEvent::Usage(usage))).await;
        let _ = tx.send(Ok(ChatEvent::Done { stop_reason })).await;
    }
}

fn apply_anthropic_usage(usage: &mut TokenUsage, src: &Value) {
    if let Some(v) = src.get("input_tokens").and_then(|v| v.as_u64()) {
        usage.prompt_tokens = u32::try_from(v).unwrap_or(u32::MAX);
    }
    if let Some(v) = src.get("output_tokens").and_then(|v| v.as_u64()) {
        usage.completion_tokens = u32::try_from(v).unwrap_or(u32::MAX);
    }
    if let Some(v) = src.get("cache_read_input_tokens").and_then(|v| v.as_u64()) {
        usage.cached_prompt_tokens = u32::try_from(v).unwrap_or(u32::MAX);
    }
    if let Some(v) = src
        .get("cache_creation_input_tokens")
        .and_then(|v| v.as_u64())
    {
        usage.cache_creation_tokens = u32::try_from(v).unwrap_or(u32::MAX);
    }
}

fn encode_anthropic_message(msg: &Message, cached: bool) -> Option<Value> {
    let role = match msg.role {
        Role::User | Role::Tool => "user",
        Role::Assistant => "assistant",
        Role::System => return None,
    };

    let mut content: Vec<Value> = msg
        .parts
        .iter()
        .map(|part| match part {
            MessagePart::Text { text } => json!({ "type": "text", "text": text }),
            MessagePart::ImageBase64 { media_type, data } => json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": media_type,
                    "data": data,
                }
            }),
            MessagePart::ToolCall {
                id,
                name,
                arguments,
            } => json!({
                "type": "tool_use",
                "id": id,
                "name": name,
                "input": arguments,
            }),
            MessagePart::ToolResult {
                tool_call_id,
                content,
                is_error,
                ..
            } => json!({
                "type": "tool_result",
                "tool_use_id": tool_call_id,
                "content": content,
                "is_error": is_error,
            }),
        })
        .collect();

    if content.is_empty() {
        return None;
    }

    if cached && let Some(last) = content.last_mut() {
        last["cache_control"] = json!({ "type": "ephemeral" });
    }

    Some(json!({
        "role": role,
        "content": content,
    }))
}
