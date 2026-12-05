//! Provider capability flags, unified chat request/message types, and stream events.

use std::pin::Pin;
use std::sync::Arc;

use futures_core::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::providers::error::ProviderError;

/// Boxed stream of chat completion events yielded by [`super::Provider::stream`].
pub type ChatStream = Pin<Box<dyn Stream<Item = Result<ChatEvent, ProviderError>> + Send>>;

/// Feature matrix advertised by a provider implementation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderCaps {
    /// Native function/tool calling support.
    pub tools: bool,
    /// Constrained decoding (`JsonSchema` or `Gbnf`) support.
    pub grammar: bool,
    /// Multimodal image input support.
    pub vision: bool,
    /// Explicit or automatic KV/prompt cache reuse support.
    pub prompt_cache: bool,
    /// Named/indexed KV slot pinning (`id_slot`) support.
    pub slots: bool,
}

/// Conversation message role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// System / developer instruction.
    System,
    /// End-user message.
    User,
    /// Assistant message (text and/or tool calls).
    Assistant,
    /// Tool execution output tied to a `tool_call_id`.
    Tool,
}

/// Individual content block inside a [`Message`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MessagePart {
    /// UTF-8 text block.
    Text {
        /// Text content.
        text: String,
    },
    /// Base64-encoded image attachment.
    ImageBase64 {
        /// Image MIME type (e.g. `"image/png"`).
        media_type: String,
        /// Base64 payload.
        data: String,
    },
    /// Assistant tool call invocation.
    ToolCall {
        /// Provider-unique call ID.
        id: String,
        /// Tool name.
        name: String,
        /// Parsed JSON arguments.
        arguments: Value,
    },
    /// Tool execution result returned by the agent.
    ToolResult {
        /// Matching tool call ID.
        tool_call_id: String,
        /// Optional tool name (used by Gemini `functionResponse`).
        name: Option<String>,
        /// Output text or JSON string.
        content: String,
        /// Whether execution returned an error.
        is_error: bool,
    },
}

/// Chat message sent to a provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Message role.
    pub role: Role,
    /// Ordered content parts.
    pub parts: Vec<MessagePart>,
}

impl Message {
    /// Convenience constructor for a plain text message.
    #[must_use]
    pub fn text(role: Role, text: impl Into<String>) -> Self {
        Self {
            role,
            parts: vec![MessagePart::Text { text: text.into() }],
        }
    }

    /// Concatenate all text parts in this message.
    #[must_use]
    pub fn joined_text(&self) -> String {
        let mut out = String::new();
        for part in &self.parts {
            if let MessagePart::Text { text } = part {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(text);
            }
        }
        out
    }
}

/// Tool schema exposed in `ChatRequest::tools`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    /// Tool name.
    pub name: String,
    /// Concise 1-line description.
    pub description: String,
    /// JSON Schema for tool parameters.
    pub parameters: Value,
}

/// Structured output constraint passed on a per-request basis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Constraint {
    /// JSON Schema constraint.
    JsonSchema {
        /// Schema name.
        name: String,
        /// JSON Schema document.
        schema: Value,
    },
    /// GBNF grammar string (llama.cpp).
    Gbnf(String),
}

/// Explicit prompt-caching breakpoint targeting a message index in `ChatRequest::messages`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheBreakpoint {
    /// Zero-based index into `ChatRequest::messages`.
    pub message_index: usize,
}

/// Unified chat completion request accepted by every [`super::Provider`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    /// Target model identifier.
    pub model: String,
    /// Ordered conversation messages (frozen prefix + compaction + active tail).
    pub messages: Vec<Message>,
    /// Fixed tool set for this session.
    pub tools: Arc<[ToolSpec]>,
    /// Optional per-request structured output / grammar constraint.
    pub constraint: Option<Constraint>,
    /// Optional local KV slot ID (`id_slot` on llama-server).
    pub slot: Option<u32>,
    /// Prompt cache breakpoints (used by Anthropic).
    pub cache_hints: Vec<CacheBreakpoint>,
    /// Maximum tokens to generate.
    pub max_tokens: u32,
    /// Sampling temperature.
    pub temperature: f32,
}

impl ChatRequest {
    /// Construct a minimal request with sensible defaults.
    #[must_use]
    pub fn new(model: impl Into<String>, messages: Vec<Message>) -> Self {
        Self {
            model: model.into(),
            messages,
            tools: Arc::from([]),
            constraint: None,
            slot: None,
            cache_hints: Vec::new(),
            max_tokens: 4096,
            temperature: 0.2,
        }
    }
}

/// Normalized token usage and local timing metrics reported by providers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    /// Input / prompt tokens processed.
    pub prompt_tokens: u32,
    /// Output / completion tokens generated.
    pub completion_tokens: u32,
    /// Prompt tokens served from KV/prompt cache (`cache_n`, `cache_read_input_tokens`, etc.).
    pub cached_prompt_tokens: u32,
    /// Tokens written into cache on this call (`cache_creation_input_tokens`).
    pub cache_creation_tokens: u32,
    /// Prompt evaluation speed in tokens/sec when reported (`llama.cpp timings`).
    pub prompt_per_sec: Option<f64>,
    /// Decode generation speed in tokens/sec when reported (`llama.cpp timings`).
    pub predicted_per_sec: Option<f64>,
}

/// Reason a generation stream finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// Natural end-of-turn / stop token.
    EndTurn,
    /// Model emitted one or more tool calls.
    ToolUse,
    /// Hit `max_tokens` limit.
    MaxTokens,
    /// Other or provider-specific stop reason.
    Other,
}

/// Events yielded by [`super::Provider::stream`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ChatEvent {
    /// Incremental assistant text chunk.
    TextDelta(String),
    /// Incremental reasoning / thinking chunk.
    ReasoningDelta(String),
    /// Beginning of a streamed tool invocation.
    ToolCallStart {
        /// Tool call ID.
        id: String,
        /// Tool name.
        name: String,
    },
    /// Incremental JSON arguments fragment for an in-flight tool call.
    ToolCallArgsDelta {
        /// Tool call ID.
        id: String,
        /// Raw JSON fragment.
        delta: String,
    },
    /// Completed tool call with parsed JSON arguments.
    ToolCallDone {
        /// Tool call ID.
        id: String,
        /// Tool name.
        name: String,
        /// Parsed JSON arguments object.
        arguments: Value,
    },
    /// Token usage / KV cache / timing report.
    Usage(TokenUsage),
    /// Stream finished normally.
    Done {
        /// Final stop reason.
        stop_reason: StopReason,
    },
}
