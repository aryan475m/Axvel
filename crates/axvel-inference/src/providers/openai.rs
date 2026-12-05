//! OpenAI-compatible Chat Completions provider (covers `llama-server`, OVMS, vLLM,
//! Ollama, LM Studio, OpenRouter, DeepSeek, and cloud OpenAI endpoints).

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::providers::discovery::parse_openai_like_models;
use crate::providers::error::ProviderError;
use crate::providers::types::{
    ChatEvent, ChatRequest, ChatStream, Constraint, Message, MessagePart, ProviderCaps, Role,
    StopReason, TokenUsage,
};
use crate::providers::{Provider, ensure_success_response, estimate_tokens_heuristic};

/// Configuration for [`OpenAiCompatProvider`].
#[derive(Debug, Clone)]
pub struct OpenAiCompatConfig {
    /// Logical provider ID.
    pub id: String,
    /// Base URL without trailing slash (e.g. `"http://127.0.0.1:8080/v1"` or `"http://127.0.0.1:8080"`).
    pub base_url: String,
    /// Optional Bearer API key.
    pub api_key: Option<String>,
    /// Enable `llama.cpp`-specific parameters (`id_slot`, `cache_prompt`, `grammar`, `timings`, `/tokenize`).
    pub llama_cpp_extras: bool,
    /// Capabilities advertised by this endpoint.
    pub caps: ProviderCaps,
}

/// OpenAI-compatible SSE streaming provider.
#[derive(Clone)]
pub struct OpenAiCompatProvider {
    cfg: OpenAiCompatConfig,
    client: reqwest::Client,
}

impl OpenAiCompatProvider {
    /// Construct a new OpenAI-compatible provider with a default `reqwest::Client`.
    #[must_use]
    pub fn new(cfg: OpenAiCompatConfig) -> Self {
        Self {
            cfg,
            client: reqwest::Client::new(),
        }
    }

    /// Construct with a pre-configured `reqwest::Client`.
    #[must_use]
    pub fn with_client(cfg: OpenAiCompatConfig, client: reqwest::Client) -> Self {
        Self { cfg, client }
    }

    fn chat_completions_url(&self) -> String {
        let base = self.cfg.base_url.trim_end_matches('/');
        if base.ends_with("/v1") || base.ends_with("/v3") {
            format!("{base}/chat/completions")
        } else {
            format!("{base}/v1/chat/completions")
        }
    }

    fn models_url(&self) -> String {
        let base = self.cfg.base_url.trim_end_matches('/');
        if base.ends_with("/v1") || base.ends_with("/v3") {
            format!("{base}/models")
        } else {
            format!("{base}/v1/models")
        }
    }

    fn tokenize_url(&self) -> String {
        let base = self.cfg.base_url.trim_end_matches('/');
        let root = base
            .strip_suffix("/v1")
            .or_else(|| base.strip_suffix("/v3"))
            .unwrap_or(base);
        format!("{root}/tokenize")
    }

    fn build_request_body(&self, req: &ChatRequest) -> Value {
        let mut messages = Vec::new();
        for msg in &req.messages {
            messages.extend(encode_openai_message(msg));
        }

        let mut body = json!({
            "model": req.model,
            "messages": messages,
            "stream": true,
            "max_tokens": req.max_tokens,
            "temperature": req.temperature,
            "stream_options": { "include_usage": true },
        });

        if !req.tools.is_empty() {
            let tools: Vec<Value> = req
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.parameters,
                        }
                    })
                })
                .collect();
            body["tools"] = Value::Array(tools);
        }

        if let Some(constraint) = &req.constraint {
            match constraint {
                Constraint::JsonSchema { name, schema } => {
                    body["response_format"] = json!({
                        "type": "json_schema",
                        "json_schema": {
                            "name": name,
                            "strict": true,
                            "schema": schema,
                        }
                    });
                    if self.cfg.llama_cpp_extras {
                        body["json_schema"] = schema.clone();
                    }
                }
                Constraint::Gbnf(grammar) => {
                    if self.cfg.llama_cpp_extras {
                        body["grammar"] = Value::String(grammar.clone());
                    }
                }
            }
        }

        if self.cfg.llama_cpp_extras {
            body["cache_prompt"] = Value::Bool(true);
            body["timings_per_token"] = Value::Bool(true);
            if let Some(slot) = req.slot {
                body["id_slot"] = json!(slot);
            }
        }

        body
    }
}

#[async_trait]
impl Provider for OpenAiCompatProvider {
    fn id(&self) -> &str {
        &self.cfg.id
    }

    fn caps(&self) -> ProviderCaps {
        self.cfg.caps
    }

    async fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ChatStream, ProviderError> {
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }

        let url = self.chat_completions_url();
        let body = self.build_request_body(&req);

        let mut builder = self.client.post(&url).json(&body);
        if let Some(key) = &self.cfg.api_key {
            builder = builder.bearer_auth(key);
        }

        let resp = tokio::select! {
            () = cancel.cancelled() => return Err(ProviderError::Cancelled),
            res = builder.send() => res?,
        };
        let resp = ensure_success_response(resp).await?;

        let (tx, rx) = mpsc::channel::<Result<ChatEvent, ProviderError>>(64);
        tokio::spawn(async move {
            drive_openai_sse(resp, tx, cancel).await;
        });

        let stream = async_stream_from_rx(rx);
        Ok(stream)
    }

    async fn count_tokens(&self, text: &str) -> Result<usize, ProviderError> {
        if self.cfg.llama_cpp_extras {
            let url = self.tokenize_url();
            let mut builder = self.client.post(&url).json(&json!({ "content": text }));
            if let Some(key) = &self.cfg.api_key {
                builder = builder.bearer_auth(key);
            }
            if let Ok(resp) = builder.send().await
                && resp.status().is_success()
                && let Ok(val) = resp.json::<Value>().await
                && let Some(tokens) = val.get("tokens").and_then(|v| v.as_array())
            {
                return Ok(tokens.len());
            }
        }
        Ok(estimate_tokens_heuristic(text))
    }

    async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        let url = self.models_url();
        let mut builder = self.client.get(&url).timeout(Duration::from_secs(10));
        if let Some(key) = self.cfg.api_key.as_deref().filter(|k| !k.trim().is_empty()) {
            builder = builder.bearer_auth(key);
        }
        let resp = builder.send().await?;
        let resp = ensure_success_response(resp).await?;
        let payload: Value = resp.json().await?;
        Ok(parse_openai_like_models(&payload))
    }
}

#[derive(Default)]
struct InFlightToolCall {
    id: String,
    name: String,
    args_buf: String,
    started: bool,
}

async fn drive_openai_sse(
    resp: reqwest::Response,
    tx: mpsc::Sender<Result<ChatEvent, ProviderError>>,
    cancel: CancellationToken,
) {
    let mut es = resp.bytes_stream().eventsource();
    let mut tool_calls: BTreeMap<usize, InFlightToolCall> = BTreeMap::new();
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
        if data == "[DONE]" {
            flush_tool_calls(&mut tool_calls, &tx).await;
            if !sent_done {
                let _ = tx.send(Ok(ChatEvent::Done { stop_reason })).await;
                sent_done = true;
            }
            break;
        }

        let chunk: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(err) => {
                let _ = tx.send(Err(ProviderError::Json(err))).await;
                return;
            }
        };

        if let Some(err_obj) = chunk.get("error") {
            let message = err_obj
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("upstream stream error")
                .to_owned();
            let _ = tx
                .send(Err(ProviderError::Api {
                    status: 500,
                    message,
                    retryable: true,
                }))
                .await;
            return;
        }

        if let Some(choices) = chunk.get("choices").and_then(|v| v.as_array()) {
            for choice in choices {
                if let Some(delta) = choice.get("delta") {
                    if let Some(reasoning) = delta
                        .get("reasoning_content")
                        .or_else(|| delta.get("reasoning"))
                        .and_then(|v| v.as_str())
                        && !reasoning.is_empty()
                        && tx
                            .send(Ok(ChatEvent::ReasoningDelta(reasoning.to_owned())))
                            .await
                            .is_err()
                    {
                        return;
                    }

                    if let Some(content) = delta.get("content").and_then(|v| v.as_str())
                        && !content.is_empty()
                        && tx
                            .send(Ok(ChatEvent::TextDelta(content.to_owned())))
                            .await
                            .is_err()
                    {
                        return;
                    }

                    if let Some(tcs) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                        for tc in tcs {
                            let idx = tc
                                .get("index")
                                .and_then(|v| v.as_u64())
                                .and_then(|n| usize::try_from(n).ok())
                                .unwrap_or(0);
                            let entry = tool_calls.entry(idx).or_default();
                            if let Some(id) = tc.get("id").and_then(|v| v.as_str()) {
                                entry.id = id.to_owned();
                            }
                            if let Some(func) = tc.get("function") {
                                if let Some(name) = func.get("name").and_then(|v| v.as_str()) {
                                    entry.name = name.to_owned();
                                }
                                if !entry.started && !entry.name.is_empty() {
                                    if entry.id.is_empty() {
                                        entry.id = format!("call_{idx}");
                                    }
                                    entry.started = true;
                                    if tx
                                        .send(Ok(ChatEvent::ToolCallStart {
                                            id: entry.id.clone(),
                                            name: entry.name.clone(),
                                        }))
                                        .await
                                        .is_err()
                                    {
                                        return;
                                    }
                                }
                                if let Some(args_delta) =
                                    func.get("arguments").and_then(|v| v.as_str())
                                    && !args_delta.is_empty()
                                {
                                    entry.args_buf.push_str(args_delta);
                                    if tx
                                        .send(Ok(ChatEvent::ToolCallArgsDelta {
                                            id: entry.id.clone(),
                                            delta: args_delta.to_owned(),
                                        }))
                                        .await
                                        .is_err()
                                    {
                                        return;
                                    }
                                }
                            }
                        }
                    }
                }

                if let Some(reason) = choice.get("finish_reason").and_then(|v| v.as_str()) {
                    stop_reason = match reason {
                        "stop" => StopReason::EndTurn,
                        "tool_calls" => StopReason::ToolUse,
                        "length" => StopReason::MaxTokens,
                        _ => StopReason::Other,
                    };
                }
            }
        }

        if let Some(usage) = parse_openai_usage(&chunk)
            && tx.send(Ok(ChatEvent::Usage(usage))).await.is_err()
        {
            return;
        }
    }

    if !sent_done {
        flush_tool_calls(&mut tool_calls, &tx).await;
        let _ = tx.send(Ok(ChatEvent::Done { stop_reason })).await;
    }
}

async fn flush_tool_calls(
    tool_calls: &mut BTreeMap<usize, InFlightToolCall>,
    tx: &mpsc::Sender<Result<ChatEvent, ProviderError>>,
) {
    let entries = std::mem::take(tool_calls);
    for (_, tc) in entries {
        if tc.name.is_empty() {
            continue;
        }
        let arguments = if tc.args_buf.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str::<Value>(&tc.args_buf)
                .unwrap_or_else(|_| json!({ "_raw": tc.args_buf }))
        };
        let _ = tx
            .send(Ok(ChatEvent::ToolCallDone {
                id: tc.id,
                name: tc.name,
                arguments,
            }))
            .await;
    }
}

fn parse_openai_usage(chunk: &Value) -> Option<TokenUsage> {
    let usage = chunk.get("usage");
    let timings = chunk.get("timings");
    if usage.is_none() && timings.is_none() {
        return None;
    }

    let prompt_tokens = usage
        .and_then(|u| u.get("prompt_tokens"))
        .and_then(|v| v.as_u64())
        .or_else(|| {
            timings
                .and_then(|t| t.get("prompt_n"))
                .and_then(|v| v.as_u64())
        })
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);

    let completion_tokens = usage
        .and_then(|u| u.get("completion_tokens"))
        .and_then(|v| v.as_u64())
        .or_else(|| {
            timings
                .and_then(|t| t.get("predicted_n"))
                .and_then(|v| v.as_u64())
        })
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);

    let cached_prompt_tokens = timings
        .and_then(|t| t.get("cache_n"))
        .and_then(|v| v.as_u64())
        .or_else(|| {
            usage
                .and_then(|u| u.pointer("/prompt_tokens_details/cached_tokens"))
                .and_then(|v| v.as_u64())
        })
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);

    let prompt_per_sec = timings
        .and_then(|t| t.get("prompt_per_second"))
        .and_then(|v| v.as_f64());
    let predicted_per_sec = timings
        .and_then(|t| t.get("predicted_per_second"))
        .and_then(|v| v.as_f64());

    Some(TokenUsage {
        prompt_tokens,
        completion_tokens,
        cached_prompt_tokens,
        cache_creation_tokens: 0,
        prompt_per_sec,
        predicted_per_sec,
    })
}

fn encode_openai_message(msg: &Message) -> Vec<Value> {
    match msg.role {
        Role::System => vec![json!({
            "role": "system",
            "content": msg.joined_text(),
        })],
        Role::User => {
            let has_image = msg
                .parts
                .iter()
                .any(|p| matches!(p, MessagePart::ImageBase64 { .. }));
            if !has_image {
                return vec![json!({
                    "role": "user",
                    "content": msg.joined_text(),
                })];
            }
            let content: Vec<Value> = msg
                .parts
                .iter()
                .filter_map(|part| match part {
                    MessagePart::Text { text } => Some(json!({ "type": "text", "text": text })),
                    MessagePart::ImageBase64 { media_type, data } => Some(json!({
                        "type": "image_url",
                        "image_url": { "url": format!("data:{media_type};base64,{data}") }
                    })),
                    _ => None,
                })
                .collect();
            vec![json!({ "role": "user", "content": content })]
        }
        Role::Assistant => {
            let text = msg.joined_text();
            let tool_calls: Vec<Value> = msg
                .parts
                .iter()
                .filter_map(|p| match p {
                    MessagePart::ToolCall {
                        id,
                        name,
                        arguments,
                    } => Some(json!({
                        "id": id,
                        "type": "function",
                        "function": {
                            "name": name,
                            "arguments": arguments.to_string(),
                        }
                    })),
                    _ => None,
                })
                .collect();

            let mut obj = json!({ "role": "assistant" });
            if !text.is_empty() {
                obj["content"] = Value::String(text);
            } else {
                obj["content"] = Value::Null;
            }
            if !tool_calls.is_empty() {
                obj["tool_calls"] = Value::Array(tool_calls);
            }
            vec![obj]
        }
        Role::Tool => msg
            .parts
            .iter()
            .filter_map(|p| match p {
                MessagePart::ToolResult {
                    tool_call_id,
                    content,
                    ..
                } => Some(json!({
                    "role": "tool",
                    "tool_call_id": tool_call_id,
                    "content": content,
                })),
                _ => None,
            })
            .collect(),
    }
}

pub(crate) fn async_stream_from_rx(
    rx: mpsc::Receiver<Result<ChatEvent, ProviderError>>,
) -> ChatStream {
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        let item = rx.recv().await?;
        Some((item, rx))
    });
    Box::pin(stream)
}
