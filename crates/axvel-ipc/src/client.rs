//! Async local IPC JSON-RPC client with automatic request multiplexing and event stream.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use axvel_protocol::PROTOCOL_VERSION;
use axvel_protocol::events::EventEnvelope;
use axvel_protocol::jsonrpc::{
    JsonRpcMessage, JsonRpcRequest, JsonRpcResponse, RequestId, RpcMethod, error_codes,
};
use axvel_protocol::methods::{ClientKind, DaemonHello, DaemonHelloParams, DaemonHelloResult};
use interprocess::local_socket::tokio::{Stream, prelude::*};
use serde_json::Value;
use tokio::io::BufReader;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::auth::AuthToken;
use crate::endpoint::IpcEndpoint;
use crate::error::IpcError;
use crate::framing::{read_json_frame, write_json_frame};
use crate::server::SharedStream;

type PendingMap = Arc<Mutex<HashMap<RequestId, oneshot::Sender<JsonRpcResponse>>>>;

/// Connected, authenticated local IPC client for `axveld`.
#[derive(Clone)]
pub struct IpcClient {
    hello: DaemonHelloResult,
    next_id: Arc<AtomicI64>,
    outbound_tx: mpsc::Sender<JsonRpcRequest>,
    pending: PendingMap,
}

impl IpcClient {
    /// Construct an [`IpcClient`] from an already-authenticated transport task pair.
    #[must_use]
    pub(crate) fn from_parts(
        hello: DaemonHelloResult,
        outbound_tx: mpsc::Sender<JsonRpcRequest>,
        pending: PendingMap,
    ) -> Self {
        Self {
            hello,
            next_id: Arc::new(AtomicI64::new(2)),
            outbound_tx,
            pending,
        }
    }

    /// Connect to `endpoint`, perform the `daemon.hello` handshake, and return the client
    /// alongside a receiver for server-pushed [`EventEnvelope`] notifications.
    pub async fn connect(
        endpoint: &IpcEndpoint,
        token: &AuthToken,
        client: ClientKind,
    ) -> Result<(Self, mpsc::Receiver<EventEnvelope>), IpcError> {
        Self::connect_with_protocol(endpoint, token, client, PROTOCOL_VERSION).await
    }

    /// Connect using an explicit protocol version (primarily for version-mismatch testing).
    pub async fn connect_with_protocol(
        endpoint: &IpcEndpoint,
        token: &AuthToken,
        client: ClientKind,
        protocol: u32,
    ) -> Result<(Self, mpsc::Receiver<EventEnvelope>), IpcError> {
        let name = endpoint.to_socket_name()?;
        let stream = Stream::connect(name).await?;
        let shared = Arc::new(stream);
        let mut reader = BufReader::new(SharedStream(Arc::clone(&shared)));
        let mut writer = SharedStream(Arc::clone(&shared));

        let hello_params = DaemonHelloParams {
            protocol,
            client,
            token: token.as_str().to_owned(),
        };
        let hello_req = JsonRpcRequest::new(
            1_i64,
            <DaemonHello as RpcMethod>::METHOD,
            Some(serde_json::to_value(hello_params)?),
        );
        write_json_frame(&mut writer, &hello_req).await?;

        let Some(frame) = read_json_frame::<_, JsonRpcMessage>(&mut reader).await? else {
            return Err(IpcError::ConnectionClosed);
        };

        let hello_resp = match frame {
            JsonRpcMessage::Response(resp) => resp,
            _ => {
                return Err(IpcError::AuthFailed(
                    "expected daemon.hello response from server".into(),
                ));
            }
        };

        if let Some(err) = hello_resp.error {
            return Err(match err.code {
                error_codes::UNAUTHORIZED => IpcError::AuthFailed(err.message),
                error_codes::VERSION_MISMATCH => IpcError::VersionMismatch {
                    client: protocol,
                    daemon: PROTOCOL_VERSION,
                },
                _ => IpcError::Rpc {
                    code: err.code,
                    message: err.message,
                    data: err.data,
                },
            });
        }

        let hello: DaemonHelloResult = serde_json::from_value(
            hello_resp
                .result
                .ok_or_else(|| IpcError::AuthFailed("daemon.hello missing result".into()))?,
        )?;

        let (outbound_tx, mut outbound_rx) = mpsc::channel::<JsonRpcRequest>(128);
        let (event_tx, event_rx) = mpsc::channel::<EventEnvelope>(1024);
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let conn_cancel = CancellationToken::new();

        let writer_cancel = conn_cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = writer_cancel.cancelled() => break,
                    maybe_req = outbound_rx.recv() => {
                        let Some(req) = maybe_req else {
                            break;
                        };
                        if let Err(err) = write_json_frame(&mut writer, &req).await {
                            debug!("IPC client write error: {err}");
                            writer_cancel.cancel();
                            break;
                        }
                    }
                }
            }
        });

        let reader_pending = Arc::clone(&pending);
        let reader_cancel = conn_cancel;
        tokio::spawn(async move {
            loop {
                let frame = tokio::select! {
                    () = reader_cancel.cancelled() => break,
                    frame = read_json_frame::<_, JsonRpcMessage>(&mut reader) => frame,
                };
                match frame {
                    Ok(Some(JsonRpcMessage::Response(resp))) => {
                        if let Some(id) = resp.id.clone()
                            && let Some(tx) = reader_pending.lock().await.remove(&id)
                        {
                            let _ = tx.send(resp);
                        }
                    }
                    Ok(Some(JsonRpcMessage::Notification(notif))) => {
                        if notif.method == "event"
                            && let Some(params) = notif.params
                            && let Ok(env) = serde_json::from_value::<EventEnvelope>(params)
                        {
                            match event_tx.try_send(env) {
                                Ok(()) => {}
                                Err(mpsc::error::TrySendError::Full(_)) => {
                                    warn!(
                                        "IPC client event buffer full; dropping event to keep pipe responsive"
                                    );
                                }
                                Err(mpsc::error::TrySendError::Closed(_)) => {
                                    // Event receiver dropped; keep servicing RPC calls.
                                }
                            }
                        }
                    }
                    Ok(Some(JsonRpcMessage::Request(_))) => {}
                    Ok(None) => break,
                    Err(err) => {
                        debug!("IPC client read error: {err}");
                        break;
                    }
                }
            }

            reader_cancel.cancel();
            // Fail any in-flight waiters when the connection closes.
            let mut map = reader_pending.lock().await;
            map.clear();
        });

        Ok((
            Self {
                hello,
                next_id: Arc::new(AtomicI64::new(2)),
                outbound_tx,
                pending,
            },
            event_rx,
        ))
    }

    /// Handshake result returned by the daemon.
    #[must_use]
    pub fn hello_result(&self) -> &DaemonHelloResult {
        &self.hello
    }

    /// Return `true` if the underlying transport writer task has exited.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.outbound_tx.is_closed()
    }

    /// Invoke a strongly typed [`RpcMethod`].
    pub async fn call<M: RpcMethod>(&self, params: M::Params) -> Result<M::Result, IpcError> {
        let params_val = serde_json::to_value(params)?;
        let result_val = self.call_raw(M::METHOD, Some(params_val)).await?;
        Ok(serde_json::from_value(result_val)?)
    }

    /// Invoke an arbitrary JSON-RPC method by name.
    pub async fn call_raw(&self, method: &str, params: Option<Value>) -> Result<Value, IpcError> {
        let id = RequestId::Number(self.next_id.fetch_add(1, Ordering::Relaxed));
        let req = JsonRpcRequest::new(id.clone(), method, params);
        let (tx, rx) = oneshot::channel();

        self.pending.lock().await.insert(id.clone(), tx);
        if self.outbound_tx.send(req).await.is_err() {
            self.pending.lock().await.remove(&id);
            return Err(IpcError::ConnectionClosed);
        }

        let resp = rx.await.map_err(|_| IpcError::ConnectionClosed)?;
        if let Some(err) = resp.error {
            return Err(IpcError::Rpc {
                code: err.code,
                message: err.message,
                data: err.data,
            });
        }
        Ok(resp.result.unwrap_or(Value::Null))
    }
}
