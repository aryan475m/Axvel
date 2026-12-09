//! Local IPC JSON-RPC server with mandatory `daemon.hello` token handshake.

use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axvel_protocol::PROTOCOL_VERSION;
use axvel_protocol::jsonrpc::{
    JsonRpcError, JsonRpcMessage, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, error_codes,
};
use axvel_protocol::methods::{ClientKind, DaemonHello, DaemonHelloParams, DaemonHelloResult};
use futures_util::FutureExt;
use interprocess::local_socket::ListenerOptions;
use interprocess::local_socket::tokio::{Listener, Stream, prelude::*};
use tokio::io::{AsyncRead, AsyncWrite, BufReader, ReadBuf};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, warn};

use crate::auth::AuthToken;
use crate::endpoint::IpcEndpoint;
use crate::error::IpcError;
use crate::framing::{read_json_frame, write_json_frame};

/// Per-connection metadata and notification push channel provided to RPC handlers.
#[derive(Clone)]
pub struct ConnectionContext {
    /// Authenticated client kind negotiated during `daemon.hello`.
    pub client: ClientKind,
    notify_tx: mpsc::Sender<JsonRpcNotification>,
}

impl ConnectionContext {
    /// Construct a new per-connection context (shared between local IPC and WebSocket servers).
    #[must_use]
    pub(crate) fn new(client: ClientKind, notify_tx: mpsc::Sender<JsonRpcNotification>) -> Self {
        Self { client, notify_tx }
    }

    /// Enqueue a JSON-RPC notification (such as `"event"`) to be pushed to this client.
    pub async fn notify(&self, notification: JsonRpcNotification) -> Result<(), IpcError> {
        self.notify_tx
            .send(notification)
            .await
            .map_err(|_| IpcError::ConnectionClosed)
    }

    /// Try to enqueue a JSON-RPC notification without blocking.
    ///
    /// Returns `Ok(true)` if queued, `Ok(false)` if the outbound notification queue is full
    /// (slow consumer), and `Err(IpcError::ConnectionClosed)` if the connection is closed.
    pub fn try_notify(&self, notification: JsonRpcNotification) -> Result<bool, IpcError> {
        match self.notify_tx.try_send(notification) {
            Ok(()) => Ok(true),
            Err(mpsc::error::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(IpcError::ConnectionClosed),
        }
    }

    /// Enqueue a JSON-RPC notification, waiting up to `timeout` if the outbound queue is full.
    ///
    /// Returns `Ok(true)` if queued, `Ok(false)` if the timeout elapsed (slow consumer), and
    /// `Err(IpcError::ConnectionClosed)` if the connection is closed.
    pub async fn notify_with_timeout(
        &self,
        notification: JsonRpcNotification,
        timeout: Duration,
    ) -> Result<bool, IpcError> {
        match tokio::time::timeout(timeout, self.notify_tx.send(notification)).await {
            Ok(Ok(())) => Ok(true),
            Ok(Err(_)) => Err(IpcError::ConnectionClosed),
            Err(_) => Ok(false),
        }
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

/// Async RPC handler invoked for every authenticated JSON-RPC request.
pub trait RpcHandler: Send + Sync + 'static {
    /// Dispatch a single authenticated JSON-RPC request and produce a response.
    fn handle<'a>(
        &'a self,
        ctx: &'a ConnectionContext,
        req: JsonRpcRequest,
    ) -> Pin<Box<dyn Future<Output = JsonRpcResponse> + Send + 'a>>;
}

/// Bound local IPC server listening on a Named Pipe or Unix domain socket.
pub struct IpcServer {
    endpoint: IpcEndpoint,
    listener: Listener,
    auth_token: AuthToken,
    daemon_version: String,
    capabilities: Vec<String>,
    handler: Arc<dyn RpcHandler>,
}

impl IpcServer {
    /// Bind a local IPC listener at `endpoint`.
    pub fn bind(
        endpoint: IpcEndpoint,
        auth_token: AuthToken,
        daemon_version: impl Into<String>,
        capabilities: Vec<String>,
        handler: Arc<dyn RpcHandler>,
    ) -> Result<Self, IpcError> {
        endpoint.prepare_for_bind()?;
        let name = endpoint.to_socket_name()?;
        let listener = ListenerOptions::new().name(name).create_tokio()?;
        endpoint.restrict_permissions()?;

        Ok(Self {
            endpoint,
            listener,
            auth_token,
            daemon_version: daemon_version.into(),
            capabilities,
            handler,
        })
    }

    /// Return the bound endpoint descriptor.
    #[must_use]
    pub fn endpoint(&self) -> &IpcEndpoint {
        &self.endpoint
    }

    /// Accept incoming connections until `cancel` is triggered.
    pub async fn serve(self, cancel: CancellationToken) -> Result<(), IpcError> {
        let auth_token = Arc::new(self.auth_token);
        let daemon_version = Arc::new(self.daemon_version);
        let capabilities = Arc::new(self.capabilities);
        let handler = self.handler;

        loop {
            tokio::select! {
                () = cancel.cancelled() => {
                    debug!("IPC server shutting down: {}", self.endpoint.display_name());
                    break;
                }
                accept_res = self.listener.accept() => {
                    match accept_res {
                        Ok(stream) => {
                            let auth = Arc::clone(&auth_token);
                            let version = Arc::clone(&daemon_version);
                            let caps = Arc::clone(&capabilities);
                            let handler = Arc::clone(&handler);
                            let conn_cancel = cancel.child_token();
                            tokio::spawn(async move {
                                let res = AssertUnwindSafe(handle_connection(
                                    stream,
                                    &auth,
                                    &version,
                                    &caps,
                                    handler,
                                    conn_cancel,
                                ))
                                .catch_unwind()
                                .await;
                                match res {
                                    Ok(Err(err)) => {
                                        debug!("IPC connection ended: {err}");
                                    }
                                    Err(payload) => {
                                        let msg = panic_payload_message(payload.as_ref());
                                        error!("IPC connection task panicked: {msg}");
                                    }
                                    Ok(Ok(())) => {}
                                }
                            });
                        }
                        Err(err) => {
                            warn!("IPC accept error: {err}");
                        }
                    }
                }
            }
        }

        #[cfg(unix)]
        if let Some(path) = self.endpoint.socket_path() {
            let _ = std::fs::remove_file(path);
        }

        Ok(())
    }
}

async fn handle_connection(
    stream: Stream,
    auth_token: &AuthToken,
    daemon_version: &str,
    capabilities: &[String],
    handler: Arc<dyn RpcHandler>,
    cancel: CancellationToken,
) -> Result<(), IpcError> {
    let shared = Arc::new(stream);
    let mut reader = BufReader::new(SharedStream(Arc::clone(&shared)));
    let mut writer = SharedStream(Arc::clone(&shared));

    // Step 1: Enforce `daemon.hello` authentication & protocol handshake before any other RPC.
    let first = tokio::select! {
        () = cancel.cancelled() => return Ok(()),
        res = read_json_frame::<_, JsonRpcMessage>(&mut reader) => res?,
    };

    let Some(first_msg) = first else {
        return Ok(());
    };

    let req = match first_msg {
        JsonRpcMessage::Request(req) => req,
        JsonRpcMessage::Notification(_) | JsonRpcMessage::Response(_) => {
            let resp = JsonRpcResponse::err(
                None,
                JsonRpcError::new(
                    error_codes::INVALID_REQUEST,
                    "first message must be a daemon.hello request",
                    None,
                ),
            );
            let _ = write_json_frame(&mut writer, &resp).await;
            return Ok(());
        }
    };

    if req.method != <DaemonHello as axvel_protocol::jsonrpc::RpcMethod>::METHOD {
        let resp = JsonRpcResponse::err(
            Some(req.id),
            JsonRpcError::new(
                error_codes::UNAUTHORIZED,
                "authentication required: send daemon.hello first",
                None,
            ),
        );
        let _ = write_json_frame(&mut writer, &resp).await;
        return Ok(());
    }

    let params: DaemonHelloParams = match req.params {
        Some(val) => match serde_json::from_value(val) {
            Ok(parsed) => parsed,
            Err(err) => {
                let resp = JsonRpcResponse::err(
                    Some(req.id),
                    JsonRpcError::new(
                        error_codes::INVALID_PARAMS,
                        format!("invalid daemon.hello params: {err}"),
                        None,
                    ),
                );
                let _ = write_json_frame(&mut writer, &resp).await;
                return Ok(());
            }
        },
        None => {
            let resp = JsonRpcResponse::err(
                Some(req.id),
                JsonRpcError::new(
                    error_codes::INVALID_PARAMS,
                    "missing daemon.hello params",
                    None,
                ),
            );
            let _ = write_json_frame(&mut writer, &resp).await;
            return Ok(());
        }
    };

    if params.protocol != PROTOCOL_VERSION {
        let resp = JsonRpcResponse::err(
            Some(req.id),
            JsonRpcError::new(
                error_codes::VERSION_MISMATCH,
                format!(
                    "protocol version mismatch: client={}, daemon={PROTOCOL_VERSION}",
                    params.protocol
                ),
                None,
            ),
        );
        let _ = write_json_frame(&mut writer, &resp).await;
        return Ok(());
    }

    if !auth_token.verify(&params.token) {
        let resp = JsonRpcResponse::err(
            Some(req.id),
            JsonRpcError::new(
                error_codes::UNAUTHORIZED,
                "invalid authentication token",
                None,
            ),
        );
        let _ = write_json_frame(&mut writer, &resp).await;
        return Ok(());
    }

    let hello_result = DaemonHelloResult {
        daemon_version: daemon_version.to_owned(),
        protocol: PROTOCOL_VERSION,
        capabilities: capabilities.to_vec(),
    };
    let hello_val = serde_json::to_value(hello_result)?;
    write_json_frame(&mut writer, &JsonRpcResponse::ok(req.id, hello_val)).await?;

    // Step 2: Authenticated request/notification loop with separate reader/writer tasks
    // so `read_json_frame` is never cancelled mid-frame and responses are prioritized.
    let (notify_tx, mut notify_rx) = mpsc::channel::<JsonRpcNotification>(512);
    let (resp_tx, mut resp_rx) = mpsc::channel::<JsonRpcResponse>(128);
    let ctx = ConnectionContext {
        client: params.client,
        notify_tx,
    };

    let conn_cancel = cancel.child_token();
    let writer_cancel = conn_cancel.clone();
    let writer_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                () = writer_cancel.cancelled() => break,
                maybe_resp = resp_rx.recv() => {
                    let Some(resp) = maybe_resp else {
                        break;
                    };
                    if let Err(err) = write_json_frame(&mut writer, &resp).await {
                        debug!("IPC server response write error: {err}");
                        writer_cancel.cancel();
                        break;
                    }
                }
                maybe_notif = notify_rx.recv() => {
                    let Some(notif) = maybe_notif else {
                        break;
                    };
                    if let Err(err) = write_json_frame(&mut writer, &notif).await {
                        debug!("IPC server notification write error: {err}");
                        writer_cancel.cancel();
                        break;
                    }
                }
            }
        }
    });

    let mut read_err: Option<IpcError> = None;
    loop {
        let frame = tokio::select! {
            () = conn_cancel.cancelled() => break,
            frame = read_json_frame::<_, JsonRpcMessage>(&mut reader) => frame,
        };
        match frame {
            Ok(Some(JsonRpcMessage::Request(req))) => {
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
                                "IPC RPC handler panicked"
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
            Ok(Some(JsonRpcMessage::Notification(_))) => {
                // Clients do not send notifications in protocol v1; ignore gracefully.
            }
            Ok(Some(JsonRpcMessage::Response(_))) => {
                // Unexpected response frame from client; ignore.
            }
            Ok(None) => break,
            Err(IpcError::Json(err)) => {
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
            Err(err) => {
                read_err = Some(err);
                break;
            }
        }
    }

    conn_cancel.cancel();
    drop(resp_tx);
    drop(ctx);
    let _ = writer_task.await;

    match read_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// Lock-free shared handle wrapper around `interprocess::local_socket::tokio::Stream`.
pub(crate) struct SharedStream(pub(crate) Arc<Stream>);

impl AsyncRead for SharedStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let mut inner: &Stream = &self.0;
        Pin::new(&mut inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for SharedStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let mut inner: &Stream = &self.0;
        Pin::new(&mut inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let mut inner: &Stream = &self.0;
        Pin::new(&mut inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let mut inner: &Stream = &self.0;
        Pin::new(&mut inner).poll_shutdown(cx)
    }
}
