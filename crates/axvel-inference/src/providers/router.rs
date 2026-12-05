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
    /// Whether a secret store key reference is configured.
    pub has_api_key: bool,
    /// Last recorded error message, if unhealthy.
    pub last_error: Option<String>,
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
    last_error: Option<String>,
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

    /// Return a snapshot of the active routing policy.
    #[must_use]
    pub fn policy(&self) -> RoutingPolicy {
        self.policy
            .read()
            .map(|g| g.clone())
            .unwrap_or(RoutingPolicy::PreferLocal)
    }

    /// Return the configured [`EndpointConfig`] for `id` if registered.
    #[must_use]
    pub fn get_endpoint_config(&self, id: &str) -> Option<EndpointConfig> {
        self.endpoints
            .read()
            .ok()
            .and_then(|m| m.get(id).map(|ep| ep.config.clone()))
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
                    last_error: None,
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
            ep.last_error = None;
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
            if healthy {
                ep.last_error = None;
            }
        }
    }

    /// Record or clear an endpoint error message (setting `healthy = false` when `Some`).
    pub fn set_error(&self, id: &str, err: Option<String>) {
        if let Ok(mut map) = self.endpoints.write()
            && let Some(ep) = map.get_mut(id)
        {
            if err.is_some() {
                ep.healthy = false;
            }
            ep.last_error = err;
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
                has_api_key: ep.config.key_ref.is_some(),
                last_error: ep.last_error.clone(),
            })
            .collect()
    }

    /// Synchronize advertised models via [`Provider::list_models`], recording latency and
    /// auto-selecting the first discovered chat model as `default_model` if none is set.
    pub async fn sync_models(&self, id: &str) -> Result<(Vec<String>, f64), ProviderError> {
        let (provider, kind) = {
            let guard = self
                .endpoints
                .read()
                .map_err(|_| ProviderError::Stream("router lock poisoned".into()))?;
            let ep = guard.get(id).ok_or(ProviderError::NoAvailableProvider)?;
            (Arc::clone(&ep.provider), ep.config.kind)
        };

        let start = Instant::now();
        let models = match provider.list_models().await {
            Ok(m) => m,
            Err(err) => {
                self.set_error(id, Some(err.to_string()));
                return Err(err);
            }
        };

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        self.record_latency(id, elapsed_ms);

        let updated_models = {
            let mut guard = self
                .endpoints
                .write()
                .map_err(|_| ProviderError::Stream("router lock poisoned".into()))?;
            let ep = guard
                .get_mut(id)
                .ok_or(ProviderError::NoAvailableProvider)?;
            if !(kind == EndpointKind::Mock && models.is_empty()) {
                ep.config.models = models;
            }
            let has_default = ep
                .config
                .default_model
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            if !has_default {
                ep.config.default_model = ep.config.models.first().cloned();
            }
            ep.config.models.clone()
        };

        Ok((updated_models, elapsed_ms))
    }

    /// Probe an OpenAI-compatible endpoint's `/v1/models` route, updating its advertised
    /// models and EWMA latency.
    pub async fn probe_models(
        &self,
        id: &str,
        api_key: Option<&str>,
    ) -> Result<Vec<String>, ProviderError> {
        if api_key.is_none() {
            return self.sync_models(id).await.map(|(models, _)| models);
        }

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
                self.set_error(id, Some(err.to_string()));
                return Err(ProviderError::Http(err));
            }
        };
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            self.set_error(id, Some(format!("HTTP {status}")));
            return Err(ProviderError::Api {
                status,
                message: "models probe failed".into(),
                retryable: resp.status().is_server_error(),
            });
        }

        let payload: Value = resp.json().await?;
        let models = crate::providers::discovery::parse_openai_like_models(&payload);

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        self.record_latency(id, elapsed_ms);

        if let Ok(mut guard) = self.endpoints.write()
            && let Some(ep) = guard.get_mut(id)
        {
            ep.config.models = models.clone();
            let has_default = ep
                .config
                .default_model
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            if !has_default {
                ep.config.default_model = models.first().cloned();
            }
        }

        Ok(models)
    }

    /// Select a healthy [`Provider`] according to the active [`RoutingPolicy`] and optional `role`.
    pub fn select(&self, role: Option<&str>) -> Result<Arc<dyn Provider>, ProviderError> {
        self.select_with_model(role).map(|(provider, _)| provider)
    }

    /// Return `true` when active policy is `RoleMap` with distinct targets for `role_a` and `role_b`.
    #[must_use]
    pub fn has_distinct_roles(&self, role_a: &str, role_b: &str) -> bool {
        let Ok(guard) = self.policy.read() else {
            return false;
        };
        if let RoutingPolicy::RoleMap(ref map) = *guard {
            let a = map.get(role_a);
            let b = map.get(role_b);
            return match (a, b) {
                (Some(va), Some(vb)) => va != vb,
                (Some(_), None) | (None, Some(_)) => true,
                (None, None) => false,
            };
        }
        false
    }

    /// Select a healthy [`Provider`] and resolve its target model identifier, honoring an optional
    /// session profile (`"orchestrator"` or `"endpoint_id::model"` or `"model_name"`).
    pub fn select_with_profile(
        &self,
        profile: Option<&str>,
        role: Option<&str>,
    ) -> Result<(Arc<dyn Provider>, String), ProviderError> {
        let clean = profile.map(str::trim).filter(|s| !s.is_empty());
        match clean {
            None | Some("orchestrator") => self.select_with_model(role),
            Some(spec) => {
                if let Some((ep_id, model_name)) = spec.split_once("::") {
                    let map = self
                        .endpoints
                        .read()
                        .map_err(|_| ProviderError::Stream("router lock poisoned".into()))?;
                    if let Some(ep) = map.get(ep_id).filter(|ep| ep.healthy) {
                        let resolved = if model_name.is_empty() {
                            default_model_for(ep)
                        } else {
                            model_name.to_owned()
                        };
                        return Ok((Arc::clone(&ep.provider), resolved));
                    }
                    drop(map);
                    let (prov, fallback_model) = self.select_with_model(role)?;
                    let resolved = if model_name.is_empty() {
                        fallback_model
                    } else {
                        model_name.to_owned()
                    };
                    return Ok((prov, resolved));
                }
                let (prov, _) = self.select_with_model(role)?;
                Ok((prov, spec.to_owned()))
            }
        }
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

        let pick = |ep: &RegisteredEndpoint| (Arc::clone(&ep.provider), default_model_for(ep));

        match policy {
            RoutingPolicy::Explicit(target_spec) => {
                let (target_id, model_override) = split_target_spec(&target_spec);
                map.get(target_id)
                    .filter(|ep| ep.healthy)
                    .map(|ep| {
                        let model = model_override
                            .map(str::to_owned)
                            .unwrap_or_else(|| default_model_for(ep));
                        (Arc::clone(&ep.provider), model)
                    })
                    .ok_or(ProviderError::NoAvailableProvider)
            }
            RoutingPolicy::RoleMap(role_map) => {
                let target_spec = role.and_then(|r| {
                    role_map.get(r).or_else(|| {
                        if r == "executor" {
                            role_map.get("coder")
                        } else {
                            None
                        }
                    })
                });
                if let Some(spec) = target_spec {
                    let (target_id, model_override) = split_target_spec(spec);
                    if let Some(ep) = map.get(target_id).filter(|ep| ep.healthy) {
                        let model = model_override
                            .map(str::to_owned)
                            .unwrap_or_else(|| default_model_for(ep));
                        return Ok((Arc::clone(&ep.provider), model));
                    }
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

fn split_target_spec(spec: &str) -> (&str, Option<&str>) {
    match spec.split_once("::") {
        Some((ep, model)) if !model.trim().is_empty() => (ep.trim(), Some(model.trim())),
        Some((ep, _)) => (ep.trim(), None),
        None => (spec.trim(), None),
    }
}

fn default_model_for(ep: &RegisteredEndpoint) -> String {
    ep.config
        .default_model
        .clone()
        .or_else(|| ep.config.models.first().cloned())
        .unwrap_or_else(|| "default".to_owned())
}
