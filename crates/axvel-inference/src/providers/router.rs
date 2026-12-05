//! Provider router with EWMA latency tracking, `/v1/models` probing, and routing policies.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::providers::Provider;
use crate::providers::error::ProviderError;

/// Endpoint wire protocol kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndpointKind {
    /// OpenAI-compatible (`/v1/chat/completions`, local or remote).
    OpenAiCompat,
    /// Anthropic Messages (`/v1/messages`).
    Anthropic,
    /// Google Gemini native (`:streamGenerateContent`).
    Gemini,
    /// Scripted mock provider.
    Mock,
}

/// Registered inference endpoint descriptor.
#[derive(Debug, Clone)]
pub struct EndpointConfig {
    /// Stable provider ID.
    pub id: String,
    /// Wire protocol kind.
    pub kind: EndpointKind,
    /// Base URL (`None` for mock providers).
    pub base_url: Option<String>,
    /// Optional secret store key reference for the API key.
    pub key_ref: Option<String>,
    /// Whether this endpoint runs locally on the user's machine.
    pub is_local: bool,
    /// Default model name advertised by this endpoint.
    pub default_model: Option<String>,
    /// Advertised model list (populated manually or via `probe_models`).
    pub models: Vec<String>,
}

/// Snapshot of a registered endpoint's configuration and live health/latency state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EndpointStatus {
    /// Stable provider ID.
    pub id: String,
    /// Wire protocol kind.
    pub kind: EndpointKind,
    /// Base URL (`None` for mock providers).
    pub base_url: Option<String>,
    /// Whether this endpoint runs locally on the user's machine.
    pub is_local: bool,
    /// Default model name advertised by this endpoint.
    pub default_model: Option<String>,
    /// Advertised model list.
    pub models: Vec<String>,
    /// Whether the endpoint is currently considered healthy.
    pub healthy: bool,
    /// Observed EWMA latency in milliseconds, if any.
    pub ewma_latency_ms: Option<f64>,
}

/// Strategy used by [`ProviderRouter::select`] to pick an active provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutingPolicy {
    /// Prefer healthy local endpoints; fall back to remote endpoints.
    PreferLocal,
    /// Choose the healthy endpoint with the lowest recorded EWMA latency.
    LowestLatency,
    /// Map agent roles (e.g. `"planner"`, `"router"`, `"coder"`) to specific endpoint IDs.
    RoleMap(HashMap<String, String>),
    /// Force a specific endpoint ID.
    Explicit(String),
}

#[derive(Clone)]
struct RegisteredEndpoint {
    config: EndpointConfig,
    provider: Arc<dyn Provider>,
    healthy: bool,
    ewma_latency_ms: Option<f64>,
}

/// Thread-safe registry and router across local and remote [`Provider`] instances.
pub struct ProviderRouter {
    endpoints: RwLock<HashMap<String, RegisteredEndpoint>>,
    order: RwLock<Vec<String>>,
    policy: RwLock<RoutingPolicy>,
    client: reqwest::Client,
}

impl Default for ProviderRouter {
    fn default() -> Self {
        Self::new(RoutingPolicy::PreferLocal)
    }
}

impl ProviderRouter {
    /// Construct a new router with an initial [`RoutingPolicy`].
    #[must_use]
    pub fn new(policy: RoutingPolicy) -> Self {
        Self {
            endpoints: RwLock::new(HashMap::new()),
            order: RwLock::new(Vec::new()),
            policy: RwLock::new(policy),
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    /// Update the active routing policy.
    pub fn set_policy(&self, policy: RoutingPolicy) {
        if let Ok(mut guard) = self.policy.write() {
            *guard = policy;
        }
    }

    /// Insert or update an endpoint and its [`Provider`] implementation.
    pub fn upsert(&self, config: EndpointConfig, provider: Arc<dyn Provider>) {
        let id = config.id.clone();
        if let Ok(mut map) = self.endpoints.write() {
            let is_new = !map.contains_key(&id);
            map.insert(
                id.clone(),
                RegisteredEndpoint {
                    config,
                    provider,
                    healthy: true,
                    ewma_latency_ms: None,
                },
            );
            if is_new && let Ok(mut ord) = self.order.write() {
                ord.push(id);
            }
        }
    }

    /// Remove an endpoint by ID. Returns `true` if it existed.
    pub fn remove(&self, id: &str) -> bool {
        let removed = self
            .endpoints
            .write()
            .map(|mut m| m.remove(id).is_some())
            .unwrap_or(false);
        if removed && let Ok(mut ord) = self.order.write() {
            ord.retain(|entry| entry != id);
        }
        removed
    }

    /// Record an observed request latency in milliseconds, updating the EWMA (`alpha = 0.3`).
    pub fn record_latency(&self, id: &str, latency_ms: f64) {
        if let Ok(mut map) = self.endpoints.write()
            && let Some(ep) = map.get_mut(id)
        {
            const ALPHA: f64 = 0.3;
            ep.healthy = true;
            ep.ewma_latency_ms = Some(match ep.ewma_latency_ms {
                Some(prev) => ALPHA * latency_ms + (1.0 - ALPHA) * prev,
                None => latency_ms,
            });
        }
    }

    /// Mark an endpoint healthy or unhealthy.
    pub fn set_healthy(&self, id: &str, healthy: bool) {
        if let Ok(mut map) = self.endpoints.write()
            && let Some(ep) = map.get_mut(id)
        {
            ep.healthy = healthy;
        }
    }

    /// Return the current EWMA latency (ms) recorded for `id`.
    #[must_use]
    pub fn ewma_latency_ms(&self, id: &str) -> Option<f64> {
        self.endpoints
            .read()
            .ok()
            .and_then(|m| m.get(id).and_then(|ep| ep.ewma_latency_ms))
    }

    /// Return the configured default model (or first advertised model) for endpoint `id`.
    #[must_use]
    pub fn default_model(&self, id: &str) -> Option<String> {
        self.endpoints.read().ok().and_then(|m| {
            m.get(id).and_then(|ep| {
                ep.config
                    .default_model
                    .clone()
                    .or_else(|| ep.config.models.first().cloned())
            })
        })
    }

    /// Snapshot all registered endpoints in insertion order with health & latency status.
    #[must_use]
    pub fn list_endpoints(&self) -> Vec<EndpointStatus> {
        let Ok(map) = self.endpoints.read() else {
            return Vec::new();
        };
        let Ok(order) = self.order.read() else {
            return Vec::new();
        };
        order
            .iter()
            .filter_map(|id| map.get(id))
            .map(|ep| EndpointStatus {
                id: ep.config.id.clone(),
                kind: ep.config.kind,
                base_url: ep.config.base_url.clone(),
                is_local: ep.config.is_local,
                default_model: ep.config.default_model.clone(),
                models: ep.config.models.clone(),
                healthy: ep.healthy,
                ewma_latency_ms: ep.ewma_latency_ms,
            })
            .collect()
    }

    /// Probe an OpenAI-compatible endpoint's `/v1/models` route, updating its advertised
    /// models and EWMA latency.
    pub async fn probe_models(
        &self,
        id: &str,
        api_key: Option<&str>,
    ) -> Result<Vec<String>, ProviderError> {
        let base_url = {
            let guard = self
                .endpoints
                .read()
                .map_err(|_| ProviderError::Stream("router lock poisoned".into()))?;
            let ep = guard.get(id).ok_or(ProviderError::NoAvailableProvider)?;
            ep.config
                .base_url
                .clone()
                .ok_or(ProviderError::NoAvailableProvider)?
        };

        let trimmed = base_url.trim_end_matches('/');
        let url = if trimmed.ends_with("/v1") || trimmed.ends_with("/v3") {
            format!("{trimmed}/models")
        } else {
            format!("{trimmed}/v1/models")
        };

        let start = Instant::now();
        let mut req = self.client.get(&url);
        if let Some(key) = api_key {
            req = req.bearer_auth(key);
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(err) => {
                self.set_healthy(id, false);
                return Err(ProviderError::Http(err));
            }
        };
        if !resp.status().is_success() {
            self.set_healthy(id, false);
            return Err(ProviderError::Api {
                status: resp.status().as_u16(),
                message: "models probe failed".into(),
                retryable: resp.status().is_server_error(),
            });
        }

        let payload: Value = resp.json().await?;
        let models: Vec<String> = payload
            .get("data")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.get("id").and_then(|v| v.as_str()).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        self.record_latency(id, elapsed_ms);

        if let Ok(mut guard) = self.endpoints.write()
            && let Some(ep) = guard.get_mut(id)
        {
            ep.config.models = models.clone();
        }

        Ok(models)
    }

    /// Select a healthy [`Provider`] according to the active [`RoutingPolicy`] and optional `role`.
    pub fn select(&self, role: Option<&str>) -> Result<Arc<dyn Provider>, ProviderError> {
        self.select_with_model(role).map(|(provider, _)| provider)
    }

    /// Select a healthy [`Provider`] and resolve its target model identifier.
    pub fn select_with_model(
        &self,
        role: Option<&str>,
    ) -> Result<(Arc<dyn Provider>, String), ProviderError> {
        let policy = self
            .policy
            .read()
            .map(|g| g.clone())
            .unwrap_or(RoutingPolicy::PreferLocal);
        let map = self
            .endpoints
            .read()
            .map_err(|_| ProviderError::Stream("router lock poisoned".into()))?;
        let order = self
            .order
            .read()
            .map_err(|_| ProviderError::Stream("router lock poisoned".into()))?;

        let healthy_in_order = || {
            order
                .iter()
                .filter_map(|id| map.get(id))
                .filter(|ep| ep.healthy)
        };

        let pick = |ep: &RegisteredEndpoint| {
            let model = ep
                .config
                .default_model
                .clone()
                .or_else(|| ep.config.models.first().cloned())
                .unwrap_or_else(|| "default".to_owned());
            (Arc::clone(&ep.provider), model)
        };

        match policy {
            RoutingPolicy::Explicit(target_id) => map
                .get(&target_id)
                .filter(|ep| ep.healthy)
                .map(pick)
                .ok_or(ProviderError::NoAvailableProvider),
            RoutingPolicy::RoleMap(role_map) => {
                if let Some(r) = role
                    && let Some(target_id) = role_map.get(r)
                    && let Some(ep) = map.get(target_id).filter(|ep| ep.healthy)
                {
                    return Ok(pick(ep));
                }
                healthy_in_order()
                    .next()
                    .map(pick)
                    .ok_or(ProviderError::NoAvailableProvider)
            }
            RoutingPolicy::PreferLocal => {
                if let Some(local) = healthy_in_order().find(|ep| ep.config.is_local) {
                    return Ok(pick(local));
                }
                healthy_in_order()
                    .next()
                    .map(pick)
                    .ok_or(ProviderError::NoAvailableProvider)
            }
            RoutingPolicy::LowestLatency => healthy_in_order()
                .min_by(|a, b| {
                    let la = a.ewma_latency_ms.unwrap_or(f64::MAX);
                    let lb = b.ewma_latency_ms.unwrap_or(f64::MAX);
                    la.total_cmp(&lb)
                })
                .map(pick)
                .ok_or(ProviderError::NoAvailableProvider),
        }
    }
}
