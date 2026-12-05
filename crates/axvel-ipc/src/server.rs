//! Local IPC JSON-RPC server with mandatory `daemon.hello` token handshake.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use axvel_protocol::PROTOCOL_VERSION;
use axvel_protocol::jsonrpc::{
    JsonRpcError, JsonRpcMessage, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, error_codes,
};
use axvel_protocol::methods::{ClientKind, DaemonHello, DaemonHelloParams, DaemonHelloResult};
use interprocess::local_socket::ListenerOptions;
use interprocess::local_socket::tokio::{Listener, Stream, prelude::*};
use tokio::io::{AsyncRead, AsyncWrite, BufReader, ReadBuf};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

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
    /// Enqueue a JSON-RPC notification (such as `"event"`) to be pushed to this client.
    pub async fn notify(&self, notification: JsonRpcNotification) -> Result<(), IpcError> {
        self.notify_tx
            .send(notification)
            .await
            .map_err(|_| IpcError::ConnectionClosed)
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
                                if let Err(err) = handle_connection(
                                    stream,
                                    &auth,
                                    &version,
                                    &caps,
                                    handler,
                                    conn_cancel,
                                )
                                .await
                                {
                                    debug!("IPC connection ended: {err}");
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

    // Step 2: Authenticated request/notification loop.
    let (notify_tx, mut notify_rx) = mpsc::channel::<JsonRpcNotification>(256);
    let (resp_tx, mut resp_rx) = mpsc::channel::<JsonRpcResponse>(64);
    let ctx = ConnectionContext {
        client: params.client,
        notify_tx,
    };

    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            Some(notif) = notify_rx.recv() => {
                write_json_frame(&mut writer, &notif).await?;
            }
            Some(resp) = resp_rx.recv() => {
                write_json_frame(&mut writer, &resp).await?;
            }
            frame = read_json_frame::<_, JsonRpcMessage>(&mut reader) => {
                match frame {
                    Ok(Some(JsonRpcMessage::Request(req))) => {
                        let handler = Arc::clone(&handler);
                        let ctx = ctx.clone();
                        let resp_tx = resp_tx.clone();
                        tokio::spawn(async move {
                            let response = handler.handle(&ctx, req).await;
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
                        write_json_frame(&mut writer, &resp).await?;
                    }
                    Err(err) => return Err(err),
                }
            }
        }
    }

    Ok(())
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
