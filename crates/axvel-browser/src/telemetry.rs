//! Bounded ring buffers and telemetry tracking for browser console & network events.

use std::collections::{HashMap, VecDeque};

use axvel_protocol::methods::{BrowserConsoleEntryDto, BrowserNetworkEntryDto};
use chrono::Utc;

const MAX_PENDING_REQUESTS: usize = 500;

/// Fixed-capacity ring buffer evicting the oldest entries on overflow.
#[derive(Debug, Clone)]
pub struct BoundedRing<T> {
    items: VecDeque<T>,
    capacity: usize,
}

impl<T> BoundedRing<T> {
    /// Construct a ring buffer retaining at most `capacity` entries (clamped to at least 1).
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            items: VecDeque::with_capacity(cap),
            capacity: cap,
        }
    }

    /// Push a new entry, evicting the oldest entry if at capacity.
    pub fn push(&mut self, item: T) {
        if self.items.len() >= self.capacity {
            self.items.pop_front();
        }
        self.items.push_back(item);
    }

    /// Number of entries currently stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the ring buffer is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Iterate over retained entries from oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.items.iter()
    }
}

impl<T: Clone> BoundedRing<T> {
    /// Return up to `limit` most recent entries in chronological (oldest-to-newest) order.
    #[must_use]
    pub fn recent(&self, limit: Option<usize>) -> Vec<T> {
        let count = limit.unwrap_or(self.items.len()).min(self.items.len());
        let skip = self.items.len().saturating_sub(count);
        self.items.iter().skip(skip).cloned().collect()
    }
}

#[derive(Debug, Clone)]
struct PendingRequest {
    method: String,
    url: String,
    resource_type: Option<String>,
}

/// Per-page console and network telemetry buffers.
#[derive(Debug)]
pub struct PageTelemetry {
    console: BoundedRing<BrowserConsoleEntryDto>,
    network: BoundedRing<BrowserNetworkEntryDto>,
    pending_requests: HashMap<String, PendingRequest>,
    pending_order: VecDeque<String>,
}

impl PageTelemetry {
    /// Create telemetry buffers with configured capacities.
    #[must_use]
    pub fn new(max_console_entries: usize, max_network_entries: usize) -> Self {
        Self {
            console: BoundedRing::new(max_console_entries),
            network: BoundedRing::new(max_network_entries),
            pending_requests: HashMap::new(),
            pending_order: VecDeque::new(),
        }
    }

    /// Record a console API call or uncaught JS exception.
    pub fn push_console(&mut self, entry: BrowserConsoleEntryDto) {
        self.console.push(entry);
    }

    /// Track an outgoing CDP request so its later response or failure can be correlated.
    pub fn record_request_sent(
        &mut self,
        request_id: String,
        method: String,
        url: String,
        resource_type: Option<String>,
    ) {
        if self.pending_requests.len() >= MAX_PENDING_REQUESTS
            && let Some(oldest) = self.pending_order.pop_front()
        {
            self.pending_requests.remove(&oldest);
        }
        if !self.pending_requests.contains_key(&request_id) {
            self.pending_order.push_back(request_id.clone());
        }
        self.pending_requests.insert(
            request_id,
            PendingRequest {
                method,
                url,
                resource_type,
            },
        );
    }

    /// Record a completed HTTP response (marking `failed = true` when `status >= 400`).
    pub fn record_response_received(
        &mut self,
        request_id: &str,
        url: String,
        status: u16,
        status_text: Option<String>,
        resource_type: Option<String>,
    ) -> BrowserNetworkEntryDto {
        let pending = self.pending_requests.remove(request_id);
        let (method, resolved_url, resolved_type, ts) = match pending {
            Some(p) => (
                p.method,
                if url.is_empty() { p.url } else { url },
                resource_type.or(p.resource_type),
                Utc::now(),
            ),
            None => ("GET".to_owned(), url, resource_type, Utc::now()),
        };

        let entry = BrowserNetworkEntryDto {
            ts,
            request_id: request_id.to_owned(),
            method,
            url: resolved_url,
            status: Some(status),
            status_text: status_text.filter(|s| !s.is_empty()),
            resource_type: resolved_type,
            failed: status >= 400,
            error_text: None,
        };
        self.network.push(entry.clone());
        entry
    }

    /// Record a network loading failure.
    pub fn record_loading_failed(
        &mut self,
        request_id: &str,
        error_text: String,
        resource_type: Option<String>,
    ) -> BrowserNetworkEntryDto {
        let pending = self.pending_requests.remove(request_id);
        let (method, url, resolved_type, ts) = match pending {
            Some(p) => (
                p.method,
                p.url,
                resource_type.or(p.resource_type),
                Utc::now(),
            ),
            None => ("GET".to_owned(), String::new(), resource_type, Utc::now()),
        };

        let entry = BrowserNetworkEntryDto {
            ts,
            request_id: request_id.to_owned(),
            method,
            url,
            status: None,
            status_text: None,
            resource_type: resolved_type,
            failed: true,
            error_text: Some(error_text),
        };
        self.network.push(entry.clone());
        entry
    }

    /// Push a pre-built network entry (primarily for testing).
    pub fn push_network(&mut self, entry: BrowserNetworkEntryDto) {
        self.network.push(entry);
    }

    /// Return recent console entries up to `limit` (oldest to newest).
    #[must_use]
    pub fn console_entries(&self, limit: Option<usize>) -> Vec<BrowserConsoleEntryDto> {
        self.console.recent(limit)
    }

    /// Return recent network entries, optionally filtered to failed / HTTP >= 400 entries.
    #[must_use]
    pub fn network_entries(
        &self,
        errors_only: bool,
        limit: Option<usize>,
    ) -> Vec<BrowserNetworkEntryDto> {
        if !errors_only {
            return self.network.recent(limit);
        }
        let filtered: Vec<BrowserNetworkEntryDto> =
            self.network.iter().filter(|e| e.failed).cloned().collect();
        let count = limit.unwrap_or(filtered.len()).min(filtered.len());
        let skip = filtered.len().saturating_sub(count);
        filtered.into_iter().skip(skip).collect()
    }

    /// Count retained console error/exception entries.
    #[must_use]
    pub fn console_error_count(&self) -> usize {
        self.console.iter().filter(|e| e.is_error).count()
    }

    /// Count retained failed/HTTP>=400 network entries.
    #[must_use]
    pub fn network_error_count(&self) -> usize {
        self.network.iter().filter(|e| e.failed).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_evicts_oldest_and_tracks_error_counts() {
        let mut telemetry = PageTelemetry::new(200, 200);
        for i in 0..250 {
            telemetry.push_console(BrowserConsoleEntryDto {
                ts: Utc::now(),
                level: if i % 10 == 0 { "error" } else { "log" }.to_owned(),
                text: format!("msg-{i}"),
                source: None,
                is_error: i % 10 == 0,
            });
        }

        let all_console = telemetry.console_entries(None);
        assert_eq!(all_console.len(), 200);
        assert_eq!(all_console.first().map(|e| e.text.as_str()), Some("msg-50"));
        assert_eq!(all_console.last().map(|e| e.text.as_str()), Some("msg-249"));
        assert_eq!(telemetry.console_error_count(), 20);
        assert_eq!(telemetry.console_entries(Some(5)).len(), 5);

        for i in 0..250 {
            let req_id = format!("req-{i}");
            telemetry.record_request_sent(
                req_id.clone(),
                "GET".to_owned(),
                format!("http://localhost:3000/item/{i}"),
                Some("XHR".to_owned()),
            );
            if i % 25 == 0 {
                telemetry.record_response_received(
                    &req_id,
                    format!("http://localhost:3000/item/{i}"),
                    404,
                    Some("Not Found".to_owned()),
                    None,
                );
            } else {
                telemetry.record_response_received(
                    &req_id,
                    format!("http://localhost:3000/item/{i}"),
                    200,
                    Some("OK".to_owned()),
                    None,
                );
            }
        }

        let all_net = telemetry.network_entries(false, None);
        assert_eq!(all_net.len(), 200);
        assert_eq!(
            all_net.first().map(|e| e.request_id.as_str()),
            Some("req-50")
        );
        assert_eq!(telemetry.network_error_count(), 8);

        let err_net = telemetry.network_entries(true, Some(3));
        assert_eq!(err_net.len(), 3);
        assert!(err_net.iter().all(|e| e.failed && e.status == Some(404)));
    }
}
