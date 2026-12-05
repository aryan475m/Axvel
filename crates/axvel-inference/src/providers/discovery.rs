//! Chat-capable model filtering, OpenAI/LM Studio payload parsing, and local server discovery.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::providers::EndpointKind;

/// Local inference server probe target definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalServerProbeTarget {
    /// Stable endpoint identifier (e.g. `"local-ollama"`).
    pub id: String,
    /// Human-readable server label (e.g. `"Ollama"`).
    pub label: String,
    /// OpenAI-compatible base URL used for inference once attached.
    pub base_url: String,
    /// Ordered list of model-listing URLs to probe (`200 OK` on first match wins).
    pub probe_urls: Vec<String>,
}

/// Discovered running local inference server and its advertised chat models.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoveredLocalServer {
    /// Suggested endpoint identifier.
    pub id: String,
    /// Display label (`"Ollama"`, `"LM Studio"`, `"llama-server"`).
    pub label: String,
    /// Wire protocol kind (typically `EndpointKind::OpenAiCompat`).
    pub kind: EndpointKind,
    /// Base URL for inference.
    pub base_url: String,
    /// Chat-capable models discovered on this server.
    pub models: Vec<String>,
    /// Probe round-trip latency in milliseconds.
    pub latency_ms: f64,
}

/// Default localhost inference server probe targets (Ollama, LM Studio, llama-server).
#[must_use]
pub fn default_local_server_targets() -> Vec<LocalServerProbeTarget> {
    vec![
        LocalServerProbeTarget {
            id: "local-ollama".to_owned(),
            label: "Ollama".to_owned(),
            base_url: "http://localhost:11434/v1".to_owned(),
            probe_urls: vec!["http://localhost:11434/v1/models".to_owned()],
        },
        LocalServerProbeTarget {
            id: "local-lmstudio".to_owned(),
            label: "LM Studio".to_owned(),
            base_url: "http://localhost:1234/v1".to_owned(),
            probe_urls: vec![
                "http://localhost:1234/api/v1/models".to_owned(),
                "http://localhost:1234/v1/models".to_owned(),
            ],
        },
        LocalServerProbeTarget {
            id: "local-llama-server".to_owned(),
            label: "llama-server".to_owned(),
            base_url: "http://localhost:8080/v1".to_owned(),
            probe_urls: vec!["http://localhost:8080/v1/models".to_owned()],
        },
    ]
}

/// Returns `true` when `id` appears to be a chat-capable model rather than an embedding,
/// TTS, transcription, image/video generator, moderation, or legacy completion-only model.
#[must_use]
pub fn is_chat_capable_model_id(id: &str) -> bool {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return false;
    }

    let lower = trimmed.to_ascii_lowercase();
    let tail = lower.rsplit('/').next().unwrap_or(&lower);

    // Embeddings & rerankers
    if lower.contains("embed")
        || lower.contains("rerank")
        || tail.starts_with("bge-")
        || tail.starts_with("e5-")
    {
        return false;
    }

    // Audio / TTS / STT / Realtime
    if lower.contains("tts")
        || lower.contains("whisper")
        || lower.contains("transcribe")
        || lower.contains("audio")
        || lower.contains("realtime")
        || lower.contains("speech")
        || lower.contains("s2s")
    {
        return false;
    }

    // Image / video generation
    if lower.contains("dall-e")
        || lower.contains("imagen")
        || lower.contains("veo")
        || lower.contains("sora")
        || lower.contains("gpt-image")
        || lower.contains("stable-diffusion")
        || lower.contains("sdxl")
        || lower.contains("flux")
        || lower.contains("midjourney")
    {
        return false;
    }

    // Moderation & AQA
    if lower.contains("moderation") || tail == "aqa" || tail.starts_with("aqa-") {
        return false;
    }

    // Legacy completion-only base models
    const LEGACY_PREFIXES: &[&str] = &[
        "babbage-",
        "davinci-",
        "curie-",
        "ada-",
        "text-davinci",
        "text-curie",
        "text-babbage",
        "text-ada",
        "text-search-",
        "text-similarity-",
        "code-search-",
    ];
    !(LEGACY_PREFIXES.iter().any(|p| tail.starts_with(p))
        || matches!(
            tail,
            "babbage" | "davinci" | "curie" | "ada" | "gpt-3.5-turbo-instruct"
        ))
}

/// Filter to chat-capable model IDs and deduplicate while preserving order.
#[must_use]
pub fn filter_chat_models(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in ids {
        let trimmed = raw.trim().to_owned();
        if !is_chat_capable_model_id(&trimmed) {
            continue;
        }
        if seen.insert(trimmed.clone()) {
            out.push(trimmed);
        }
    }
    out
}

/// Parse OpenAI `/v1/models` (`data[*].id`) and LM Studio `/api/v1/models` (`models[*]`) payloads.
#[must_use]
pub(crate) fn parse_openai_like_models(payload: &Value) -> Vec<String> {
    let mut raw_ids = Vec::new();

    if let Some(arr) = payload.get("data").and_then(Value::as_array) {
        for item in arr {
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                raw_ids.push(id.to_owned());
            }
        }
    }

    if raw_ids.is_empty()
        && let Some(arr) = payload.get("models").and_then(Value::as_array)
    {
        for item in arr {
            if let Some(ty) = item.get("type").and_then(Value::as_str)
                && matches!(
                    ty.to_ascii_lowercase().as_str(),
                    "embedding" | "vlm_embedding"
                )
            {
                continue;
            }
            if let Some(id) = item
                .get("key")
                .or_else(|| item.get("id"))
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
            {
                raw_ids.push(id.to_owned());
            }
        }
    }

    filter_chat_models(raw_ids)
}

/// Probe localhost for running Ollama, LM Studio, and llama-server instances using a 500ms timeout.
pub async fn discover_local_servers() -> Vec<DiscoveredLocalServer> {
    discover_local_servers_with_targets(&default_local_server_targets(), Duration::from_millis(500))
        .await
}

/// Probe `targets` concurrently with per-request `timeout` and return responding servers.
pub async fn discover_local_servers_with_targets(
    targets: &[LocalServerProbeTarget],
    timeout: Duration,
) -> Vec<DiscoveredLocalServer> {
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(timeout)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let probes = targets
        .iter()
        .map(|target| probe_single_local_target(&client, target));
    join_all(probes).await.into_iter().flatten().collect()
}

async fn probe_single_local_target(
    client: &reqwest::Client,
    target: &LocalServerProbeTarget,
) -> Option<DiscoveredLocalServer> {
    for url in &target.probe_urls {
        let start = Instant::now();
        let Ok(resp) = client.get(url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(payload) = resp.json::<Value>().await else {
            continue;
        };
        let latency_ms = start.elapsed().as_secs_f64() * 1000.0;
        let models = parse_openai_like_models(&payload);
        return Some(DiscoveredLocalServer {
            id: target.id.clone(),
            label: target.label.clone(),
            kind: EndpointKind::OpenAiCompat,
            base_url: target.base_url.clone(),
            models,
            latency_ms,
        });
    }
    None
}
