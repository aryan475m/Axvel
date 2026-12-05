//! Error types for `axvel-inference::providers`.

use thiserror::Error;

/// Errors produced by inference providers, secret stores, or routing.
#[derive(Debug, Error)]
pub enum ProviderError {
    /// HTTP transport or connection failure.
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    /// Upstream provider returned a non-success HTTP status.
    #[error("provider API error ({status}): {message}")]
    Api {
        /// HTTP status code.
        status: u16,
        /// Error message or body snippet.
        message: String,
        /// Whether retrying with backoff is reasonable.
        retryable: bool,
    },

    /// Provider rate-limited the request (HTTP 429).
    #[error("rate limited: {message}")]
    RateLimited {
        /// Optional `Retry-After` hint in milliseconds.
        retry_after_ms: Option<u64>,
        /// Error details.
        message: String,
    },

    /// SSE stream framing or protocol error.
    #[error("stream error: {0}")]
    Stream(String),

    /// JSON serialization or deserialization failure.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// Keychain / secret store access error.
    #[error("secret store error: {0}")]
    Secret(String),

    /// Caller cancelled the streaming request.
    #[error("request cancelled")]
    Cancelled,

    /// No configured or healthy provider matched the routing policy.
    #[error("no available provider for request")]
    NoAvailableProvider,

    /// `MockProvider` exhausted its scripted response queue.
    #[error("mock provider script exhausted")]
    ScriptExhausted,
}
