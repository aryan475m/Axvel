//! Google Gemini native `generateContent` SSE provider.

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
    ChatEvent, ChatRequest, ChatStream, Constraint, Message, MessagePart, ProviderCaps, Role,
    StopReason, TokenUsage,
};
use crate::providers::{Provider, ensure_success_response, estimate_tokens_heuristic};

const DEFAULT_GEMINI_URL: &str = "https://generativelanguage.googleapis.com";

/// Configuration for [`GeminiProvider`].
#[derive(Debug, Clone)]
pub struct GeminiConfig {
    /// Logical provider ID.
    pub id: String,
    /// Base URL without trailing slash.
    pub base_url: String,
    /// Gemini API key.
    pub api_key: String,
}

impl GeminiConfig {
    /// Construct configuration targeting the Google Gemini API.
    #[must_use]
    pub fn new(id: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            base_url: DEFAULT_GEMINI_URL.to_owned(),
            api_key: api_key.into(),
        }
    }
}

/// Gemini native SSE streaming provider.
#[derive(Clone)]
pub struct GeminiProvider {
    cfg: GeminiConfig,
    client: reqwest::Client,
}

impl GeminiProvider {
    /// Construct a Gemini provider with a default `reqwest::Client`.
    #[must_use]
    pub fn new(cfg: GeminiConfig) -> Self {
        Self {
            cfg,
            client: reqwest::Client::new(),
        }
    }

    /// Construct with an existing `reqwest::Client`.
    #[must_use]
    pub fn with_client(cfg: GeminiConfig, client: reqwest::Client) -> Self {
        Self { cfg, client }
    }

    fn stream_url(&self, model: &str) -> String {
        let base = self.cfg.base_url.trim_end_matches('/');
        format!("{base}/v1beta/models/{model}:streamGenerateContent?alt=sse")
    }

    fn models_url(&self) -> String {
        let base = self.cfg.base_url.trim_end_matches('/');
        if base.ends_with("/v1beta") || base.ends_with("/v1") {
            format!("{base}/models")
        } else {
            format!("{base}/v1beta/models")
        }
    }

    fn build_request_body(&self, req: &ChatRequest) -> Value {
        let mut system_parts = Vec::new();
        let mut contents = Vec::new();

        for msg in &req.messages {
            if msg.role == Role::System {
                let text = msg.joined_text();
                if !text.is_empty() {
                    system_parts.push(json!({ "text": text }));
                }
                continue;
            }
            if let Some(encoded) = encode_gemini_message(msg) {
                contents.push(encoded);
            }
        }

        let mut gen_cfg = json!({
            "maxOutputTokens": req.max_tokens,
            "temperature": req.temperature,
        });

        if let Some(Constraint::JsonSchema { schema, .. }) = &req.constraint {
            gen_cfg["responseMimeType"] = json!("application/json");
            gen_cfg["responseSchema"] = schema.clone();
        }

        let mut body = json!({
            "contents": contents,
            "generationConfig": gen_cfg,
        });

        if !system_parts.is_empty() {
            body["systemInstruction"] = json!({ "parts": system_parts });
        }

        if !req.tools.is_empty() {
            let decls: Vec<Value> = req
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    })
                })
                .collect();
            body["tools"] = json!([{ "functionDeclarations": decls }]);
        }

        body
    }
}

#[async_trait]
impl Provider for GeminiProvider {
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

        let url = self.stream_url(&req.model);
        let body = self.build_request_body(&req);
        let builder = self
            .client
            .post(&url)
            .header("x-goog-api-key", &self.cfg.api_key)
            .json(&body);

        let resp = tokio::select! {
            () = cancel.cancelled() => return Err(ProviderError::Cancelled),
            res = builder.send() => res?,
        };
        let resp = ensure_success_response(resp).await?;

        let (tx, rx) = mpsc::channel::<Result<ChatEvent, ProviderError>>(64);
        tokio::spawn(async move {
            drive_gemini_sse(resp, tx, cancel).await;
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
            .header("x-goog-api-key", &self.cfg.api_key)
            .send()
            .await?;
        let resp = ensure_success_response(resp).await?;
        let payload: Value = resp.json().await?;
        let raw_ids = payload
            .get("models")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|item| {
                item.get("supportedGenerationMethods")
                    .and_then(Value::as_array)
                    .is_some_and(|methods| {
                        methods
                            .iter()
                            .any(|m| m.as_str() == Some("generateContent"))
                    })
            })
            .filter_map(|item| {
                item.get("name")
                    .and_then(Value::as_str)
                    .map(|name| name.strip_prefix("models/").unwrap_or(name).to_owned())
            });
        Ok(filter_chat_models(raw_ids))
    }
}

async fn drive_gemini_sse(
    resp: reqwest::Response,
    tx: mpsc::Sender<Result<ChatEvent, ProviderError>>,
    cancel: CancellationToken,
) {
    let mut es = resp.bytes_stream().eventsource();
    let mut last_usage: Option<TokenUsage> = None;
    let mut stop_reason = StopReason::EndTurn;
    let mut saw_tool_call = false;
    let mut call_seq: usize = 0;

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
                .unwrap_or("gemini stream error")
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

        if let Some(candidates) = chunk.get("candidates").and_then(|v| v.as_array()) {
            for cand in candidates {
                if let Some(parts) = cand.pointer("/content/parts").and_then(|v| v.as_array()) {
                    for part in parts {
                        let is_thought = part
                            .get("thought")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        if let Some(text) = part.get("text").and_then(|v| v.as_str())
                            && !text.is_empty()
                        {
                            let ev = if is_thought {
                                ChatEvent::ReasoningDelta(text.to_owned())
                            } else {
                                ChatEvent::TextDelta(text.to_owned())
                            };
                            if tx.send(Ok(ev)).await.is_err() {
                                return;
                            }
                        }

                        if let Some(fc) = part.get("functionCall") {
                            saw_tool_call = true;
                            call_seq += 1;
                            let id = fc
                                .get("id")
                                .and_then(|v| v.as_str())
                                .map(str::to_owned)
                                .unwrap_or_else(|| format!("gemini_call_{call_seq}"));
                            let name = fc
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_owned();
                            let arguments = fc.get("args").cloned().unwrap_or_else(|| json!({}));

                            if tx
                                .send(Ok(ChatEvent::ToolCallStart {
                                    id: id.clone(),
                                    name: name.clone(),
                                }))
                                .await
                                .is_err()
                            {
                                return;
                            }
                            if tx
                                .send(Ok(ChatEvent::ToolCallDone {
                                    id,
                                    name,
                                    arguments,
                                }))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                }

                if let Some(reason) = cand.get("finishReason").and_then(|v| v.as_str()) {
                    stop_reason = match reason {
                        "STOP" if saw_tool_call => StopReason::ToolUse,
                        "STOP" => StopReason::EndTurn,
                        "MAX_TOKENS" => StopReason::MaxTokens,
                        _ => StopReason::Other,
                    };
                }
            }
        }

        if let Some(u) = chunk.get("usageMetadata") {
            let prompt_tokens = u
                .get("promptTokenCount")
                .and_then(|v| v.as_u64())
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0);
            let completion_tokens = u
                .get("candidatesTokenCount")
                .and_then(|v| v.as_u64())
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0);
            let cached_prompt_tokens = u
                .get("cachedContentTokenCount")
                .and_then(|v| v.as_u64())
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0);
            last_usage = Some(TokenUsage {
                prompt_tokens,
                completion_tokens,
                cached_prompt_tokens,
                cache_creation_tokens: 0,
                prompt_per_sec: None,
                predicted_per_sec: None,
            });
        }
    }

    if let Some(usage) = last_usage {
        let _ = tx.send(Ok(ChatEvent::Usage(usage))).await;
    }
    if saw_tool_call && stop_reason == StopReason::EndTurn {
        stop_reason = StopReason::ToolUse;
    }
    let _ = tx.send(Ok(ChatEvent::Done { stop_reason })).await;
}

fn encode_gemini_message(msg: &Message) -> Option<Value> {
    let role = match msg.role {
        Role::User | Role::Tool => "user",
        Role::Assistant => "model",
        Role::System => return None,
    };

    let parts: Vec<Value> = msg
        .parts
        .iter()
        .map(|part| match part {
            MessagePart::Text { text } => json!({ "text": text }),
            MessagePart::ImageBase64 { media_type, data } => json!({
                "inlineData": {
                    "mimeType": media_type,
                    "data": data,
                }
            }),
            MessagePart::ToolCall {
                name, arguments, ..
            } => json!({
                "functionCall": {
                    "name": name,
                    "args": arguments,
                }
            }),
            MessagePart::ToolResult {
                tool_call_id,
                name,
                content,
                ..
            } => {
                let fn_name = name.as_deref().unwrap_or(tool_call_id.as_str());
                let response_obj = serde_json::from_str::<Value>(content)
                    .unwrap_or_else(|_| json!({ "output": content }));
                json!({
                    "functionResponse": {
                        "name": fn_name,
                        "response": response_obj,
                    }
                })
            }
        })
        .collect();

    if parts.is_empty() {
        return None;
    }

    Some(json!({
        "role": role,
        "parts": parts,
    }))
}
