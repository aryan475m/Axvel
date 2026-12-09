//! Authenticated WebSocket JSON-RPC 2.0 client connecting [`crate::IpcClient`] to remote `axveld`.

use std::collections::HashMap;
use std::sync::Arc;

use axvel_protocol::PROTOCOL_VERSION;
use axvel_protocol::events::EventEnvelope;
use axvel_protocol::jsonrpc::{
    JsonRpcMessage, JsonRpcRequest, JsonRpcResponse, RequestId, RpcMethod, error_codes,
};
use axvel_protocol::methods::{ClientKind, DaemonHello, DaemonHelloParams, DaemonHelloResult};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode, header::AUTHORIZATION};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use url::Url;

use crate::auth::AuthToken;
use crate::client::IpcClient;
use crate::error::IpcError;

type PendingMap = Arc<Mutex<HashMap<RequestId, oneshot::Sender<JsonRpcResponse>>>>;

/// Validate a remote daemon WebSocket URL (`ws://` or `wss://` with a host).
pub fn validate_ws_url(raw: &str) -> Result<Url, IpcError> {
    let trimmed = raw.trim();
    let parsed = Url::parse(trimmed).map_err(|err| IpcError::InvalidEndpoint {
        endpoint: raw.to_owned(),
        reason: format!("invalid WebSocket URL: {err}"),
    })?;
    if !matches!(parsed.scheme(), "ws" | "wss") {
        return Err(IpcError::InvalidEndpoint {
            endpoint: raw.to_owned(),
            reason: format!("expected ws:// or wss:// scheme, got '{}'", parsed.scheme()),
        });
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(IpcError::InvalidEndpoint {
            endpoint: raw.to_owned(),
            reason: "WebSocket URL must include a host".to_owned(),
        });
    }
    Ok(parsed)
}

impl IpcClient {
    /// Connect to a remote `axveld` WebSocket endpoint, authenticate with `token`,
    /// complete `daemon.hello`, and return the [`IpcClient`] plus the live event receiver.
    pub async fn connect_ws(
        url: &str,
        token: &AuthToken,
        client: ClientKind,
    ) -> Result<(Self, mpsc::Receiver<EventEnvelope>), IpcError> {
        Self::connect_ws_with_protocol(url, token, client, PROTOCOL_VERSION).await
    }

    /// Connect to a remote `axveld` WebSocket endpoint with an explicit protocol version.
    pub async fn connect_ws_with_protocol(
        url: &str,
        token: &AuthToken,
        client: ClientKind,
        protocol: u32,
    ) -> Result<(Self, mpsc::Receiver<EventEnvelope>), IpcError> {
        let parsed = validate_ws_url(url)?;
        let mut request =
            parsed
                .as_str()
                .into_client_request()
                .map_err(|err| IpcError::InvalidEndpoint {
                    endpoint: url.to_owned(),
                    reason: err.to_string(),
                })?;

        let auth_header = HeaderValue::from_str(&format!("Bearer {}", token.as_str()))
            .map_err(|err| IpcError::AuthFailed(format!("invalid bearer token header: {err}")))?;
        request.headers_mut().insert(AUTHORIZATION, auth_header);

        let (ws_stream, _) = connect_async(request)
            .await
            .map_err(map_tungstenite_error)?;
        let (mut ws_sink, mut ws_source) = ws_stream.split();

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
        let hello_text = serde_json::to_string(&hello_req)?;
        ws_sink
            .send(Message::text(hello_text))
            .await
            .map_err(map_tungstenite_error)?;

        let hello_msg = loop {
            match ws_source.next().await {
                Some(Ok(Message::Text(text))) => break text,
                Some(Ok(Message::Ping(payload))) => {
                    ws_sink
                        .send(Message::Pong(payload))
                        .await
                        .map_err(map_tungstenite_error)?;
                }
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | None => return Err(IpcError::ConnectionClosed),
                Some(Ok(_)) => {
                    return Err(IpcError::AuthFailed(
                        "expected JSON text daemon.hello response from server".into(),
                    ));
                }
                Some(Err(err)) => return Err(map_tungstenite_error(err)),
            }
        };

        let frame: JsonRpcMessage = serde_json::from_str(hello_msg.as_str())?;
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
        let (pong_tx, mut pong_rx) = mpsc::channel::<Vec<u8>>(16);
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let conn_cancel = CancellationToken::new();

        let writer_cancel = conn_cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    () = writer_cancel.cancelled() => break,
                    maybe_pong = pong_rx.recv() => {
                        let Some(payload) = maybe_pong else {
                            break;
                        };
                        if let Err(err) = ws_sink.send(Message::Pong(payload.into())).await {
                            debug!("WebSocket client pong error: {err}");
                            writer_cancel.cancel();
                            break;
                        }
                    }
                    maybe_req = outbound_rx.recv() => {
                        let Some(req) = maybe_req else {
                            break;
                        };
                        match serde_json::to_string(&req) {
                            Ok(text) => {
                                if let Err(err) = ws_sink.send(Message::text(text)).await {
                                    debug!("WebSocket client write error: {err}");
                                    writer_cancel.cancel();
                                    break;
                                }
                            }
                            Err(err) => {
                                debug!("WebSocket client serialize error: {err}");
                            }
                        }
                    }
                }
            }
            let _ = ws_sink.close().await;
        });

        let reader_pending = Arc::clone(&pending);
        let reader_cancel = conn_cancel;
        tokio::spawn(async move {
            loop {
                let next_msg = tokio::select! {
                    () = reader_cancel.cancelled() => break,
                    msg = ws_source.next() => msg,
                };
                match next_msg {
                    Some(Ok(Message::Text(text))) => {
                        match serde_json::from_str::<JsonRpcMessage>(text.as_str()) {
                            Ok(JsonRpcMessage::Response(resp)) => {
                                if let Some(id) = resp.id.clone()
                                    && let Some(tx) = reader_pending.lock().await.remove(&id)
                                {
                                    let _ = tx.send(resp);
                                }
                            }
                            Ok(JsonRpcMessage::Notification(notif)) => {
                                if notif.method == "event"
                                    && let Some(params) = notif.params
                                    && let Ok(env) = serde_json::from_value::<EventEnvelope>(params)
                                {
                                    match event_tx.try_send(env) {
                                        Ok(()) => {}
                                        Err(mpsc::error::TrySendError::Full(_)) => {
                                            warn!(
                                                "WebSocket client event buffer full; dropping event"
                                            );
                                        }
                                        Err(mpsc::error::TrySendError::Closed(_)) => {}
                                    }
                                }
                            }
                            Ok(JsonRpcMessage::Request(_)) => {}
                            Err(err) => {
                                debug!("WebSocket client invalid JSON frame: {err}");
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = pong_tx.try_send(payload.to_vec());
                    }
                    Some(Ok(Message::Pong(_)))
                    | Some(Ok(Message::Binary(_)))
                    | Some(Ok(Message::Frame(_))) => {}
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(err)) => {
                        debug!("WebSocket client read error: {err}");
                        break;
                    }
                }
            }

            reader_cancel.cancel();
            let mut map = reader_pending.lock().await;
            map.clear();
        });

        Ok((Self::from_parts(hello, outbound_tx, pending), event_rx))
    }
}

fn map_tungstenite_error(err: tokio_tungstenite::tungstenite::Error) -> IpcError {
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp)
            if matches!(
                resp.status(),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            ) =>
        {
            IpcError::AuthFailed(format!(
                "remote daemon rejected bearer token (HTTP {})",
                resp.status()
            ))
        }
        tokio_tungstenite::tungstenite::Error::ConnectionClosed
        | tokio_tungstenite::tungstenite::Error::AlreadyClosed => IpcError::ConnectionClosed,
        tokio_tungstenite::tungstenite::Error::Io(io_err) => IpcError::Io(io_err),
        other => IpcError::Transport(other.to_string()),
    }
}
