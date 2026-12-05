//! Deterministic scripted mock provider for replayable agent-loop and cancellation tests.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::providers::discovery::filter_chat_models;
use crate::providers::error::ProviderError;
use crate::providers::openai::async_stream_from_rx;
use crate::providers::types::{ChatEvent, ChatRequest, ChatStream, ProviderCaps};
use crate::providers::{Provider, estimate_tokens_heuristic};

/// Single scripted turn outcome returned by [`MockProvider`].
#[derive(Debug, Clone)]
pub enum ScriptedResponse {
    /// Emit a deterministic sequence of [`ChatEvent`]s.
    Events(Vec<ChatEvent>),
    /// Fail immediately with a [`ProviderError`].
    Error(ProviderErrorKind),
}

/// Cloneable error template for [`ScriptedResponse::Error`].
#[derive(Debug, Clone)]
pub enum ProviderErrorKind {
    /// API error.
    Api {
        /// Status code.
        status: u16,
        /// Error message.
        message: String,
        /// Retryable flag.
        retryable: bool,
    },
    /// Rate limit error.
    RateLimited {
        /// Optional retry-after hint.
        retry_after_ms: Option<u64>,
        /// Error message.
        message: String,
    },
    /// Stream failure.
    Stream(String),
}

impl From<ProviderErrorKind> for ProviderError {
    fn from(kind: ProviderErrorKind) -> Self {
        match kind {
            ProviderErrorKind::Api {
                status,
                message,
                retryable,
            } => Self::Api {
                status,
                message,
                retryable,
            },
            ProviderErrorKind::RateLimited {
                retry_after_ms,
                message,
            } => Self::RateLimited {
                retry_after_ms,
                message,
            },
            ProviderErrorKind::Stream(msg) => Self::Stream(msg),
        }
    }
}

/// Deterministic scripted [`Provider`] for unit and orchestrator tests.
#[derive(Clone)]
pub struct MockProvider {
    id: String,
    caps: ProviderCaps,
    models: Vec<String>,
    script: Arc<Mutex<VecDeque<ScriptedResponse>>>,
    recorded: Arc<Mutex<Vec<ChatRequest>>>,
    event_delay: Duration,
}

impl MockProvider {
    /// Create a mock provider seeded with a queue of scripted responses.
    #[must_use]
    pub fn new(id: impl Into<String>, responses: Vec<ScriptedResponse>) -> Self {
        Self {
            id: id.into(),
            caps: ProviderCaps {
                tools: true,
                grammar: true,
                vision: true,
                prompt_cache: true,
                slots: true,
            },
            models: Vec::new(),
            script: Arc::new(Mutex::new(VecDeque::from(responses))),
            recorded: Arc::new(Mutex::new(Vec::new())),
            event_delay: Duration::ZERO,
        }
    }

    /// Configure a per-event delay (useful for testing mid-stream cancellation).
    #[must_use]
    pub fn with_event_delay(mut self, delay: Duration) -> Self {
        self.event_delay = delay;
        self
    }

    /// Override advertised capabilities.
    #[must_use]
    pub fn with_caps(mut self, caps: ProviderCaps) -> Self {
        self.caps = caps;
        self
    }

    /// Seed advertised model IDs returned by [`Provider::list_models`].
    #[must_use]
    pub fn with_models(mut self, models: Vec<String>) -> Self {
        self.models = models;
        self
    }

    /// Return a snapshot of all [`ChatRequest`]s received so far.
    #[must_use]
    pub fn recorded_requests(&self) -> Vec<ChatRequest> {
        self.recorded.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

#[async_trait]
impl Provider for MockProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn caps(&self) -> ProviderCaps {
        self.caps
    }

    async fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ChatStream, ProviderError> {
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }

        if let Ok(mut rec) = self.recorded.lock() {
            rec.push(req);
        }

        let next = self
            .script
            .lock()
            .map_err(|_| ProviderError::Stream("mock lock poisoned".into()))?
            .pop_front()
            .ok_or(ProviderError::ScriptExhausted)?;

        let events = match next {
            ScriptedResponse::Events(evs) => evs,
            ScriptedResponse::Error(kind) => return Err(kind.into()),
        };

        let delay = self.event_delay;
        let (tx, rx) = mpsc::channel(64);
        tokio::spawn(async move {
            for ev in events {
                if !delay.is_zero() {
                    tokio::select! {
                        () = cancel.cancelled() => {
                            let _ = tx.send(Err(ProviderError::Cancelled)).await;
                            return;
                        }
                        () = tokio::time::sleep(delay) => {}
                    }
                } else if cancel.is_cancelled() {
                    let _ = tx.send(Err(ProviderError::Cancelled)).await;
                    return;
                }

                if tx.send(Ok(ev)).await.is_err() {
                    return;
                }
            }
        });

        Ok(async_stream_from_rx(rx))
    }

    async fn count_tokens(&self, text: &str) -> Result<usize, ProviderError> {
        Ok(estimate_tokens_heuristic(text))
    }

    async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        Ok(filter_chat_models(self.models.clone()))
    }
}
