//! Lossless event bus backed by the SQLite `events` log and a live broadcast channel.

use axvel_protocol::events::{EventEnvelope, EventTopic};
use axvel_protocol::ids::SessionId;
use chrono::Utc;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc};

use crate::error::CoreError;
use crate::store::Store;

/// Durable event bus combining SQLite persistence (`seq` assignment) with live broadcast delivery.
#[derive(Clone)]
pub struct EventBus {
    store: Store,
    tx: broadcast::Sender<EventEnvelope>,
    max_rows: usize,
}

/// Active filtered subscription receiving replayed and live events in monotonic `seq` order.
pub struct EventSubscription {
    rx: mpsc::Receiver<EventEnvelope>,
}

impl EventSubscription {
    /// Receive the next matching event, or `None` if the subscription closed.
    pub async fn recv(&mut self) -> Option<EventEnvelope> {
        self.rx.recv().await
    }
}

impl EventBus {
    /// Create a new event bus backed by `store` with ring-buffer limit `max_rows`.
    #[must_use]
    pub fn new(store: Store, max_rows: usize) -> Self {
        let (tx, _) = broadcast::channel(2048);
        Self {
            store,
            tx,
            max_rows,
        }
    }

    /// Broadcast an ephemeral event (`seq = 0`) to live subscribers without persisting to SQLite.
    ///
    /// Used for high-frequency streams such as interactive PTY terminal output so SQLite
    /// transactions and ring-table eviction are not contended.
    pub fn publish_ephemeral(
        &self,
        session_id: Option<SessionId>,
        topic: EventTopic,
        data: Value,
    ) -> EventEnvelope {
        let env = EventEnvelope {
            seq: 0,
            ts: Utc::now(),
            session_id,
            topic,
            data,
        };
        let _ = self.tx.send(env.clone());
        env
    }

    /// Persist an event in SQLite and broadcast it to all live subscribers.
    pub async fn publish(
        &self,
        session_id: Option<SessionId>,
        topic: EventTopic,
        data: Value,
    ) -> Result<EventEnvelope, CoreError> {
        let env = self
            .store
            .append_event(session_id, topic, data, self.max_rows)
            .await?;
        let _ = self.tx.send(env.clone());
        Ok(env)
    }

    /// Subscribe to events, optionally replaying persisted events strictly after `since_seq`
    /// without gaps or duplicates.
    pub async fn subscribe(
        &self,
        since_seq: Option<u64>,
        session_id: Option<SessionId>,
        topics: Vec<EventTopic>,
    ) -> Result<(EventSubscription, u64), CoreError> {
        // Subscribe BEFORE querying SQLite so events published concurrently are buffered.
        let mut live_rx = self.tx.subscribe();
        let latest_seq = self.store.latest_event_seq().await?;

        let replay = match since_seq {
            Some(seq) => {
                self.store
                    .query_events_since(seq, session_id.clone(), topics.clone(), 10_000)
                    .await?
            }
            None => Vec::new(),
        };

        let mut last_sent_seq = replay
            .last()
            .map(|e| e.seq)
            .or(since_seq)
            .unwrap_or(latest_seq);

        let (out_tx, out_rx) = mpsc::channel(512);

        tokio::spawn(async move {
            for ev in replay {
                if out_tx.send(ev).await.is_err() {
                    return;
                }
            }

            loop {
                match live_rx.recv().await {
                    Ok(ev) => {
                        if ev.seq != 0 && ev.seq <= last_sent_seq {
                            continue;
                        }
                        if !matches_filter(&ev, session_id.as_ref(), &topics) {
                            continue;
                        }
                        if ev.seq != 0 {
                            last_sent_seq = ev.seq;
                        }
                        if out_tx.send(ev).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        // Broadcast lagged; caller can reconnect with `since_seq` if needed.
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        Ok((EventSubscription { rx: out_rx }, latest_seq))
    }
}

fn matches_filter(
    ev: &EventEnvelope,
    session_id: Option<&SessionId>,
    topics: &[EventTopic],
) -> bool {
    if let Some(target_sid) = session_id
        && ev.session_id.as_ref() != Some(target_sid)
    {
        return false;
    }
    topics.is_empty() || topics.contains(&ev.topic)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axvel_protocol::events::TerminalOutputData;

    #[tokio::test]
    async fn ephemeral_events_stream_without_persisting_seq() {
        let store = Store::open_in_memory().await.expect("in-memory store");
        let bus = EventBus::new(store.clone(), 100);

        let (mut sub, latest_seq) = bus
            .subscribe(Some(0), None, vec![])
            .await
            .expect("subscribe");
        assert_eq!(latest_seq, 0);

        // Publish one persisted event so `last_sent_seq` advances past 0.
        let persisted = bus
            .publish(
                None,
                EventTopic::RuntimeState,
                serde_json::json!({ "runtime_id": "test", "state": "ready" }),
            )
            .await
            .expect("publish persisted");
        assert_eq!(persisted.seq, 1);

        let ev1 = sub.recv().await.expect("recv persisted");
        assert_eq!(ev1.seq, 1);

        // Now publish an ephemeral terminal output event (`seq == 0`); subscriber must still receive it.
        let eph_payload = serde_json::to_value(TerminalOutputData {
            id: "term_test".to_owned(),
            data_b64: "aGVsbG8=".to_owned(),
        })
        .expect("serialize payload");
        let eph = bus.publish_ephemeral(None, EventTopic::TerminalOutput, eph_payload);
        assert_eq!(eph.seq, 0);

        let ev2 = sub.recv().await.expect("recv ephemeral");
        assert_eq!(ev2.seq, 0);
        assert_eq!(ev2.topic, EventTopic::TerminalOutput);

        // SQLite latest seq must remain 1.
        assert_eq!(store.latest_event_seq().await.expect("latest seq"), 1);
    }
}
