//! Unified LLM inference provider trait, HTTP SSE adapters, router, and secret store.

pub mod anthropic;
pub mod discovery;
pub mod error;
pub mod gemini;
pub mod mock;
pub mod openai;
pub mod router;
pub mod secrets;
pub mod types;

use async_trait::async_trait;
use reqwest::Response;
use tokio_util::sync::CancellationToken;

pub use anthropic::{AnthropicConfig, AnthropicProvider};
pub use discovery::{
    DiscoveredLocalServer, LocalServerProbeTarget, default_local_server_targets,
    discover_local_servers, discover_local_servers_with_targets, filter_chat_models,
    is_chat_capable_model_id,
};
pub use error::ProviderError;
pub use gemini::{GeminiConfig, GeminiProvider};
pub use mock::{MockProvider, ScriptedResponse};
pub use openai::{OpenAiCompatConfig, OpenAiCompatProvider};
pub use router::{EndpointConfig, EndpointKind, EndpointStatus, ProviderRouter, RoutingPolicy};
pub use secrets::{KeyringSecretStore, MemorySecretStore, SecretStore};
pub use types::{
    CacheBreakpoint, ChatEvent, ChatRequest, ChatStream, Constraint, Message, MessagePart,
    ProviderCaps, Role, StopReason, TokenUsage, ToolSpec,
};

/// Unified async streaming inference provider contract.
#[async_trait]
pub trait Provider: Send + Sync {
    /// Stable provider identifier (e.g. `"local-llama"`, `"anthropic"`).
    fn id(&self) -> &str;

    /// Advertised provider capabilities.
    fn caps(&self) -> ProviderCaps;

    /// Stream chat completion events until `Done`, an error, or `cancel` is triggered.
    async fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ChatStream, ProviderError>;

    /// Estimate or compute exact token count for `text`.
    async fn count_tokens(&self, text: &str) -> Result<usize, ProviderError>;

    /// Discover available chat-capable model identifiers from this provider.
    async fn list_models(&self) -> Result<Vec<String>, ProviderError>;
}

/// Heuristic fallback token estimator (~4 UTF-8 chars per token).
#[must_use]
pub fn estimate_tokens_heuristic(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.chars().count().div_ceil(4).max(1)
    }
}

/// Inspect an HTTP response status and convert non-2xx responses into structured [`ProviderError`].
pub(crate) async fn ensure_success_response(resp: Response) -> Result<Response, ProviderError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }

    let code = status.as_u16();
    let retry_after_ms = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|secs| secs.saturating_mul(1000));

    let body = resp.text().await.unwrap_or_default();
    let message = extract_error_message(&body).unwrap_or_else(|| {
        if body.trim().is_empty() {
            status.to_string()
        } else {
            body.chars().take(512).collect()
        }
    });

    if code == 429 {
        return Err(ProviderError::RateLimited {
            retry_after_ms,
            message,
        });
    }

    let retryable = code == 408 || code >= 500;
    Err(ProviderError::Api {
        status: code,
        message,
        retryable,
    })
}

fn extract_error_message(body: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(body).ok()?;
    val.pointer("/error/message")
        .or_else(|| val.get("message"))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}
