//! Authenticated WebSocket JSON-RPC 2.0 server and `/health` probe endpoint.

use std::net::SocketAddr;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use axvel_protocol::PROTOCOL_VERSION;
use axvel_protocol::jsonrpc::{
    JsonRpcError, JsonRpcMessage, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, RpcMethod,
    error_codes,
};
use axvel_protocol::methods::{ClientKind, DaemonHello, DaemonHelloParams, DaemonHelloResult};
use futures_util::{FutureExt, SinkExt, StreamExt};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{StatusCode, header::AUTHORIZATION};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, warn};

use crate::auth::AuthToken;
use crate::error::IpcError;
use crate::framing::MAX_FRAME_BYTES;
use crate::server::{ConnectionContext, RpcHandler};

/// Unauthenticated lightweight health snapshot returned on `GET /health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WsHealthSnapshot {
    /// Whether the daemon is alive and serving requests.
    pub ok: bool,
    /// Daemon semantic version.
    pub daemon_version: String,
    /// Host OS (`std::env::consts::OS`).
    pub host_os: String,
    /// Host architecture (`std::env::consts::ARCH`).
    pub host_arch: String,
    /// Daemon service uptime in seconds.
    pub uptime_secs: u64,
}

/// Callback returning the current lightweight health snapshot for `GET /health`.
pub type HealthProvider = Arc<dyn Fn() -> WsHealthSnapshot + Send + Sync>;

/// Enforce loopback-only binding unless `allow_remote` is explicitly enabled.
pub fn validate_ws_bind_addr(addr: SocketAddr, allow_remote: bool) -> Result<(), IpcError> {
    if !addr.ip().is_loopback() && !allow_remote {
        return Err(IpcError::RemoteBindForbidden(format!(
            "refusing to bind WebSocket listener on non-loopback address {addr} without \
             --allow-remote; keep axveld bound to 127.0.0.1 and tunnel over ssh -L or Tailscale"
        )));
    }
    Ok(())
}

/// Authenticated WebSocket JSON-RPC 2.0 server mirroring [`crate::IpcServer`].
pub struct WsServer {
    listener: TcpListener,
    local_addr: SocketAddr,
    auth_token: AuthToken,
    daemon_version: String,
    capabilities: Vec<String>,
    handler: Arc<dyn RpcHandler>,
    health_provider: HealthProvider,
}

impl WsServer {
    /// Bind a WebSocket listener on `addr` after enforcing the `--allow-remote` safety guard.
    pub async fn bind(
        addr: SocketAddr,
        auth_token: AuthToken,
        allow_remote: bool,
        daemon_version: impl Into<String>,
        capabilities: Vec<String>,
        handler: Arc<dyn RpcHandler>,
        health_provider: HealthProvider,
    ) -> Result<Self, IpcError> {
        validate_ws_bind_addr(addr, allow_remote)?;
        let listener = TcpListener::bind(addr).await?;
        let local_addr = listener.local_addr()?;

        Ok(Self {
            listener,
            local_addr,
            auth_token,
            daemon_version: daemon_version.into(),
            capabilities,
            handler,
            health_provider,
        })
    }

    /// Return the actual bound socket address.
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Accept incoming TCP/WebSocket connections until `cancel` is triggered.
    pub async fn serve(self, cancel: CancellationToken) -> Result<(), IpcError> {
        let auth_token = Arc::new(self.auth_token);
        let daemon_version = Arc::new(self.daemon_version);
        let capabilities = Arc::new(self.capabilities);
        let handler = self.handler;
        let health_provider = self.health_provider;

        loop {
            tokio::select! {
                () = cancel.cancelled() => {
                    debug!("WebSocket server shutting down: {}", self.local_addr);
                    break;
                }
                accept_res = self.listener.accept() => {
                    match accept_res {
                        Ok((stream, peer_addr)) => {
                            let auth = Arc::clone(&auth_token);
                            let version = Arc::clone(&daemon_version);
                            let caps = Arc::clone(&capabilities);
                            let handler = Arc::clone(&handler);
                            let health = Arc::clone(&health_provider);
                            let conn_cancel = cancel.child_token();
                            tokio::spawn(async move {
                                let res = AssertUnwindSafe(handle_tcp_connection(
                                    stream,
                                    peer_addr,
                                    &auth,
                                    &version,
                                    &caps,
                                    handler,
                                    health,
                                    conn_cancel,
                                ))
                                .catch_unwind()
                                .await;
                                match res {
                                    Ok(Err(err)) => {
                                        debug!("WebSocket connection ({peer_addr}) ended: {err}");
                                    }
                                    Err(payload) => {
                                        let msg = panic_payload_message(payload.as_ref());
                                        error!("WebSocket connection task ({peer_addr}) panicked: {msg}");
                                    }
                                    Ok(Ok(())) => {}
                                }
                            });
                        }
                        Err(err) => {
                            warn!("WebSocket accept error: {err}");
                        }
                    }
                }
            }
        }

        Ok(())
    }
}

fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_owned()
    }
}

fn parse_bearer_token(header_val: &str) -> Option<&str> {
    let mut parts = header_val.trim().splitn(2, char::is_whitespace);
    let scheme = parts.next()?;
    let token = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() {
        Some(token)
    } else {
        None
    }
}

fn is_health_probe(peek_bytes: &[u8]) -> bool {
    let Ok(prefix) = std::str::from_utf8(peek_bytes) else {
        return false;
    };
    let line = prefix.lines().next().unwrap_or("");
    line.starts_with("GET /health ") || line.starts_with("GET /health?")
}

async fn serve_health_probe(
    mut stream: TcpStream,
    health_provider: &HealthProvider,
) -> Result<(), IpcError> {
    let mut buf = [0_u8; 4096];
    let _ = stream.read(&mut buf).await;
    let snapshot = health_provider();
    let body = serde_json::to_vec(&snapshot)?;
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(&body).await?;
    stream.flush().await?;
    Ok(())
}

fn unauthorized_http_response() -> ErrorResponse {
    let mut resp = ErrorResponse::new(Some("unauthorized".to_owned()));
    *resp.status_mut() = StatusCode::UNAUTHORIZED;
    resp
}

#[allow(clippy::too_many_arguments)]
async fn handle_tcp_connection(
    stream: TcpStream,
    peer_addr: SocketAddr,
    auth_token: &AuthToken,
    daemon_version: &str,
    capabilities: &[String],
    handler: Arc<dyn RpcHandler>,
    health_provider: HealthProvider,
    cancel: CancellationToken,
) -> Result<(), IpcError> {
    let mut peek_buf = [0_u8; 256];
    let peeked = tokio::select! {
        () = cancel.cancelled() => return Ok(()),
        res = stream.peek(&mut peek_buf) => res?,
    };
    if is_health_probe(&peek_buf[..peeked]) {
        return serve_health_probe(stream, &health_provider).await;
    }

    let mut header_authed = false;
    let auth_ref = auth_token;
    let ws_stream = accept_hdr_async(stream, |req: &Request, resp: Response| {
        if let Some(auth_hdr) = req.headers().get(AUTHORIZATION) {
            let Ok(raw) = auth_hdr.to_str() else {
                warn!(
                    "rejected WebSocket upgrade from {peer_addr}: non-UTF-8 Authorization header"
                );
                return Err(unauthorized_http_response());
            };
            let Some(candidate) = parse_bearer_token(raw) else {
                warn!("rejected WebSocket upgrade from {peer_addr}: malformed Bearer header");
                return Err(unauthorized_http_response());
            };
            if !auth_ref.verify(candidate) {
                warn!("rejected WebSocket upgrade from {peer_addr}: invalid bearer token");
                return Err(unauthorized_http_response());
            }
            header_authed = true;
        }
        Ok(resp)
    })
    .await
    .map_err(|err| IpcError::Transport(format!("WebSocket upgrade failed: {err}")))?;

    let (mut ws_sink, mut ws_source) = ws_stream.split();
    let mut client_kind = ClientKind::Desktop;

    if !header_authed {
        // Require `daemon.hello` authentication in the very first frame before any RPC dispatch.
        let first = tokio::select! {
            () = cancel.cancelled() => return Ok(()),
            msg = ws_source.next() => msg,
        };
        let Some(first_res) = first else {
            return Ok(());
        };
        let first_msg = first_res
            .map_err(|err| IpcError::Transport(format!("WebSocket handshake read error: {err}")))?;
        let text = match first_msg {
            Message::Text(t) => t,
            Message::Close(_) => return Ok(()),
            _ => {
                let err_resp = JsonRpcResponse::err(
                    None,
                    JsonRpcError::new(
                        error_codes::INVALID_REQUEST,
                        "first WebSocket message must be a daemon.hello text frame",
                        None,
                    ),
                );
                let _ = send_ws_json(&mut ws_sink, &err_resp).await;
                let _ = ws_sink.send(Message::Close(None)).await;
                return Ok(());
            }
        };

        let parsed: JsonRpcMessage = match serde_json::from_str(text.as_str()) {
            Ok(msg) => msg,
            Err(err) => {
                let err_resp = JsonRpcResponse::err(
                    None,
                    JsonRpcError::new(
                        error_codes::PARSE_ERROR,
                        format!("invalid JSON-RPC frame: {err}"),
                        None,
                    ),
                );
                let _ = send_ws_json(&mut ws_sink, &err_resp).await;
                let _ = ws_sink.send(Message::Close(None)).await;
                return Ok(());
            }
        };

        let req = match parsed {
            JsonRpcMessage::Request(req) => req,
            JsonRpcMessage::Notification(_) | JsonRpcMessage::Response(_) => {
                let err_resp = JsonRpcResponse::err(
                    None,
                    JsonRpcError::new(
                        error_codes::INVALID_REQUEST,
                        "first message must be a daemon.hello request",
                        None,
                    ),
                );
                let _ = send_ws_json(&mut ws_sink, &err_resp).await;
                let _ = ws_sink.send(Message::Close(None)).await;
                return Ok(());
            }
        };

        match validate_hello_request(&req, auth_token, daemon_version, capabilities, false) {
            Ok((kind, hello_resp)) => {
                client_kind = kind;
                send_ws_json(&mut ws_sink, &hello_resp).await?;
            }
            Err(err_resp) => {
                let _ = send_ws_json(&mut ws_sink, err_resp.as_ref()).await;
                let _ = ws_sink.send(Message::Close(None)).await;
                return Ok(());
            }
        }
    }

    let (notify_tx, mut notify_rx) = mpsc::channel::<JsonRpcNotification>(512);
    let (resp_tx, mut resp_rx) = mpsc::channel::<JsonRpcResponse>(128);
    let (pong_tx, mut pong_rx) = mpsc::channel::<Vec<u8>>(16);
    let ctx = ConnectionContext::new(client_kind, notify_tx);

    let conn_cancel = cancel.child_token();
    let writer_cancel = conn_cancel.clone();
    let writer_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                () = writer_cancel.cancelled() => break,
                maybe_pong = pong_rx.recv() => {
                    let Some(payload) = maybe_pong else {
                        break;
                    };
                    if let Err(err) = ws_sink.send(Message::Pong(payload.into())).await {
                        debug!("WebSocket pong write error: {err}");
                        writer_cancel.cancel();
                        break;
                    }
                }
                maybe_resp = resp_rx.recv() => {
                    let Some(resp) = maybe_resp else {
                        break;
                    };
                    if let Err(err) = send_ws_json(&mut ws_sink, &resp).await {
                        debug!("WebSocket response write error: {err}");
                        writer_cancel.cancel();
                        break;
                    }
                }
                maybe_notif = notify_rx.recv() => {
                    let Some(notif) = maybe_notif else {
                        break;
                    };
                    if let Err(err) = send_ws_json(&mut ws_sink, &notif).await {
                        debug!("WebSocket notification write error: {err}");
                        writer_cancel.cancel();
                        break;
                    }
                }
            }
        }
        let _ = ws_sink.close().await;
    });

    let mut read_err: Option<IpcError> = None;
    loop {
        let next_item = tokio::select! {
            () = conn_cancel.cancelled() => break,
            msg = ws_source.next() => msg,
        };
        let Some(frame_res) = next_item else {
            break;
        };
        let frame = match frame_res {
            Ok(msg) => msg,
            Err(err) => {
                read_err = Some(IpcError::Transport(format!(
                    "WebSocket read error from {peer_addr}: {err}"
                )));
                break;
            }
        };

        match frame {
            Message::Text(text) => {
                if text.len() > MAX_FRAME_BYTES {
                    let resp = JsonRpcResponse::err(
                        None,
                        JsonRpcError::new(
                            error_codes::INVALID_REQUEST,
                            format!(
                                "WebSocket frame exceeded max size ({} > {MAX_FRAME_BYTES} bytes)",
                                text.len()
                            ),
                            None,
                        ),
                    );
                    if resp_tx.send(resp).await.is_err() {
                        break;
                    }
                    continue;
                }
                match serde_json::from_str::<JsonRpcMessage>(text.as_str()) {
                    Ok(JsonRpcMessage::Request(req)) => {
                        if req.method == <DaemonHello as RpcMethod>::METHOD {
                            let resp = match validate_hello_request(
                                &req,
                                auth_token,
                                daemon_version,
                                capabilities,
                                header_authed,
                            ) {
                                Ok((_, ok_resp)) => ok_resp,
                                Err(err_resp) => *err_resp,
                            };
                            if resp_tx.send(resp).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        let handler = Arc::clone(&handler);
                        let ctx = ctx.clone();
                        let resp_tx = resp_tx.clone();
                        let req_id = req.id.clone();
                        let req_method = req.method.clone();
                        tokio::spawn(async move {
                            let response = match AssertUnwindSafe(handler.handle(&ctx, req))
                                .catch_unwind()
                                .await
                            {
                                Ok(resp) => resp,
                                Err(payload) => {
                                    let msg = panic_payload_message(payload.as_ref());
                                    error!(
                                        method = %req_method,
                                        panic = %msg,
                                        "WebSocket RPC handler panicked"
                                    );
                                    JsonRpcResponse::err(
                                        Some(req_id),
                                        JsonRpcError::new(
                                            error_codes::INTERNAL_ERROR,
                                            format!("internal RPC panic in '{req_method}': {msg}"),
                                            None,
                                        ),
                                    )
                                }
                            };
                            let _ = resp_tx.send(response).await;
                        });
                    }
                    Ok(JsonRpcMessage::Notification(_)) | Ok(JsonRpcMessage::Response(_)) => {}
                    Err(err) => {
                        let resp = JsonRpcResponse::err(
                            None,
                            JsonRpcError::new(
                                error_codes::PARSE_ERROR,
                                format!("invalid JSON-RPC frame: {err}"),
                                None,
                            ),
                        );
                        if resp_tx.send(resp).await.is_err() {
                            break;
                        }
                    }
                }
            }
            Message::Ping(payload) => {
                let _ = pong_tx.try_send(payload.to_vec());
            }
            Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => {}
            Message::Close(_) => break,
        }
    }

    conn_cancel.cancel();
    drop(resp_tx);
    drop(pong_tx);
    drop(ctx);
    let _ = writer_task.await;

    match read_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn validate_hello_request(
    req: &JsonRpcRequest,
    auth_token: &AuthToken,
    daemon_version: &str,
    capabilities: &[String],
    already_header_authed: bool,
) -> Result<(ClientKind, JsonRpcResponse), Box<JsonRpcResponse>> {
    if req.method != <DaemonHello as RpcMethod>::METHOD {
        return Err(Box::new(JsonRpcResponse::err(
            Some(req.id.clone()),
            JsonRpcError::new(
                error_codes::UNAUTHORIZED,
                "authentication required: send daemon.hello first",
                None,
            ),
        )));
    }

    let params: DaemonHelloParams = match req.params.clone() {
        Some(val) => match serde_json::from_value(val) {
            Ok(parsed) => parsed,
            Err(err) => {
                return Err(Box::new(JsonRpcResponse::err(
                    Some(req.id.clone()),
                    JsonRpcError::new(
                        error_codes::INVALID_PARAMS,
                        format!("invalid daemon.hello params: {err}"),
                        None,
                    ),
                )));
            }
        },
        None => {
            return Err(Box::new(JsonRpcResponse::err(
                Some(req.id.clone()),
                JsonRpcError::new(
                    error_codes::INVALID_PARAMS,
                    "missing daemon.hello params",
                    None,
                ),
            )));
        }
    };

    if params.protocol != PROTOCOL_VERSION {
        return Err(Box::new(JsonRpcResponse::err(
            Some(req.id.clone()),
            JsonRpcError::new(
                error_codes::VERSION_MISMATCH,
                format!(
                    "protocol version mismatch: client={}, daemon={PROTOCOL_VERSION}",
                    params.protocol
                ),
                None,
            ),
        )));
    }

    let token_valid = if already_header_authed && params.token.trim().is_empty() {
        true
    } else {
        auth_token.verify(&params.token)
    };
    if !token_valid {
        return Err(Box::new(JsonRpcResponse::err(
            Some(req.id.clone()),
            JsonRpcError::new(
                error_codes::UNAUTHORIZED,
                "invalid authentication token",
                None,
            ),
        )));
    }

    let hello_result = DaemonHelloResult {
        daemon_version: daemon_version.to_owned(),
        protocol: PROTOCOL_VERSION,
        capabilities: capabilities.to_vec(),
    };
    let hello_val = serde_json::to_value(hello_result).map_err(|err| {
        Box::new(JsonRpcResponse::err(
            Some(req.id.clone()),
            JsonRpcError::new(
                error_codes::INTERNAL_ERROR,
                format!("failed to serialize daemon.hello result: {err}"),
                None,
            ),
        ))
    })?;

    Ok((
        params.client,
        JsonRpcResponse::ok(req.id.clone(), hello_val),
    ))
}

async fn send_ws_json<S, T>(sink: &mut S, value: &T) -> Result<(), IpcError>
where
    S: SinkExt<Message> + Unpin,
    S::Error: std::fmt::Display,
    T: Serialize,
{
    let text = serde_json::to_string(value)?;
    if text.len() > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge {
            size: text.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    sink.send(Message::text(text))
        .await
        .map_err(|err| IpcError::Transport(format!("WebSocket send error: {err}")))
}
