use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axvel_agent::{ApprovePolicy, PolicyConfig};
use axvel_core::{AxvelConfig, AxvelPaths};
use axvel_daemon::{DaemonError, DaemonOptions, DaemonService};
use axvel_inference::providers::{MemorySecretStore, ProviderRouter, RoutingPolicy};
use axvel_ipc::{AuthToken, IpcClient, IpcError};
use axvel_protocol::PROTOCOL_VERSION;
use axvel_protocol::events::EventTopic;
use axvel_protocol::jsonrpc::{JsonRpcMessage, JsonRpcRequest, RpcMethod, error_codes};
use axvel_protocol::methods::{
    ClientKind, DaemonHello, DaemonHelloParams, DaemonPing, DaemonPingResult, EmptyParams,
    EventsSubscribe, EventsSubscribeParams, SessionCreate, SessionCreateParams, SessionList,
    SessionListParams, SessionMode,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

async fn test_service(root: &std::path::Path) -> Arc<DaemonService> {
    let paths = AxvelPaths::from_root(root.to_path_buf());
    paths.ensure_dirs().expect("ensure dirs");
    let config = AxvelConfig::load(&paths, None, None).unwrap_or_default();
    Arc::new(
        DaemonService::new(
            paths,
            config,
            DaemonOptions {
                router: Some(Arc::new(ProviderRouter::new(RoutingPolicy::PreferLocal))),
                secrets: Some(Arc::new(MemorySecretStore::new())),
                policy: PolicyConfig {
                    approve_policy: ApprovePolicy::Strict,
                    rules: Vec::new(),
                },
                workspace: None,
                socket_name: None,
                in_memory_store: true,
            },
        )
        .await
        .expect("init daemon service"),
    )
}

#[tokio::test]
async fn refuses_non_loopback_bind_without_allow_remote() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = test_service(tmp.path()).await;
    let token = AuthToken::generate();
    let non_loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);

    let res = service.bind_ws(non_loopback, token, false).await;
    match res {
        Err(DaemonError::Ipc(IpcError::RemoteBindForbidden(msg))) => {
            assert!(msg.contains("--allow-remote"));
        }
        Ok(_) => panic!("expected non-loopback bind without --allow-remote to fail"),
        Err(other) => panic!("unexpected error variant: {other}"),
    }

    service.shutdown().await;
}

#[tokio::test]
async fn unauthenticated_health_endpoint_returns_metadata_without_secrets_or_paths() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = test_service(tmp.path()).await;
    let token = AuthToken::generate();
    let token_str = token.as_str().to_owned();

    let (server, addr) = service
        .bind_ws(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            token,
            false,
        )
        .await
        .expect("bind loopback ws");
    let cancel = CancellationToken::new();
    let srv_cancel = cancel.clone();
    let srv_task = tokio::spawn(async move { server.serve(srv_cancel).await });

    let mut tcp = TcpStream::connect(addr).await.expect("connect /health");
    tcp.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .expect("write /health request");
    let mut raw = String::new();
    tcp.read_to_string(&mut raw).await.expect("read /health");

    assert!(raw.starts_with("HTTP/1.1 200 OK"));
    let (_, body) = raw.split_once("\r\n\r\n").expect("http body");
    assert!(!body.contains(&token_str));
    assert!(!body.contains(&tmp.path().to_string_lossy().to_string()));
    let json_body: serde_json::Value = serde_json::from_str(body).expect("parse health json");
    assert_eq!(json_body["ok"], serde_json::Value::Bool(true));
    assert_eq!(json_body["host_os"].as_str(), Some(std::env::consts::OS));
    assert_eq!(
        json_body["daemon_version"].as_str(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(env!("CARGO_PKG_VERSION"), "1.0.0");
    assert!(json_body["uptime_secs"].is_u64());

    cancel.cancel();
    let _ = srv_task.await;
    service.shutdown().await;
}

#[tokio::test]
async fn rejects_unauthenticated_and_wrong_token_websocket_connections() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = test_service(tmp.path()).await;
    let token = AuthToken::generate();

    let (server, addr) = service
        .bind_ws(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            token,
            false,
        )
        .await
        .expect("bind loopback ws");
    let cancel = CancellationToken::new();
    let srv_cancel = cancel.clone();
    let srv_task = tokio::spawn(async move { server.serve(srv_cancel).await });

    let ws_url = format!("ws://{addr}");

    // 1. Wrong Authorization header is rejected at WebSocket HTTP upgrade (401 -> AuthFailed).
    let wrong_token = AuthToken::generate();
    let err = match IpcClient::connect_ws(&ws_url, &wrong_token, ClientKind::Desktop).await {
        Ok(_) => panic!("wrong bearer token must be rejected"),
        Err(err) => err,
    };
    assert!(
        matches!(err, IpcError::AuthFailed(_)),
        "expected AuthFailed, got {err:?}"
    );

    // 2. Unauthenticated upgrade (no Authorization header) cannot dispatch RPC before daemon.hello.
    let (mut ws_stream, _) = connect_async(&ws_url)
        .await
        .expect("upgrade without header waits for daemon.hello");
    let ping_req = JsonRpcRequest::new(1_i64, DaemonPing::METHOD, Some(json!({})));
    ws_stream
        .send(Message::text(
            serde_json::to_string(&ping_req).expect("serialize ping"),
        ))
        .await
        .expect("send unauthenticated ping");
    let resp_frame = ws_stream
        .next()
        .await
        .expect("expect error frame")
        .expect("valid ws frame");
    let Message::Text(resp_text) = resp_frame else {
        panic!("expected text error response");
    };
    let msg: JsonRpcMessage = serde_json::from_str(resp_text.as_str()).expect("parse rpc error");
    match msg {
        JsonRpcMessage::Response(resp) => {
            let rpc_err = resp.error.expect("expected error");
            assert_eq!(rpc_err.code, error_codes::UNAUTHORIZED);
        }
        other => panic!("expected JsonRpcResponse, got {other:?}"),
    }
    // Server closes the connection immediately after rejecting.
    assert!(
        matches!(ws_stream.next().await, None | Some(Ok(Message::Close(_)))),
        "unauthenticated connection should close"
    );

    // 3. Wrong token in daemon.hello frame is also rejected with UNAUTHORIZED.
    let (mut ws_stream2, _) = connect_async(&ws_url)
        .await
        .expect("upgrade without header");
    let bad_hello = JsonRpcRequest::new(
        1_i64,
        DaemonHello::METHOD,
        Some(
            serde_json::to_value(DaemonHelloParams {
                protocol: PROTOCOL_VERSION,
                client: ClientKind::Desktop,
                token: "wrong-token".to_owned(),
            })
            .expect("serialize hello"),
        ),
    );
    ws_stream2
        .send(Message::text(
            serde_json::to_string(&bad_hello).expect("serialize bad hello"),
        ))
        .await
        .expect("send bad hello");
    let resp_frame2 = ws_stream2
        .next()
        .await
        .expect("expect error frame")
        .expect("valid ws frame");
    let Message::Text(resp_text2) = resp_frame2 else {
        panic!("expected text error response");
    };
    let msg2: JsonRpcMessage = serde_json::from_str(resp_text2.as_str()).expect("parse rpc error");
    match msg2 {
        JsonRpcMessage::Response(resp) => {
            let rpc_err = resp.error.expect("expected error");
            assert_eq!(rpc_err.code, error_codes::UNAUTHORIZED);
        }
        other => panic!("expected JsonRpcResponse, got {other:?}"),
    }

    cancel.cancel();
    let _ = srv_task.await;
    service.shutdown().await;
}

#[tokio::test]
async fn authenticated_ws_roundtrip_event_stream_and_since_seq_replay() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = test_service(tmp.path()).await;
    let token = AuthToken::generate();

    let (server, addr) = service
        .bind_ws(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            token.clone(),
            false,
        )
        .await
        .expect("bind loopback ws");
    let cancel = CancellationToken::new();
    let srv_cancel = cancel.clone();
    let srv_task = tokio::spawn(async move { server.serve(srv_cancel).await });

    let ws_url = format!("ws://{addr}");
    let (client, mut event_rx) = IpcClient::connect_ws(&ws_url, &token, ClientKind::Desktop)
        .await
        .expect("connect authenticated ws client");

    let ping: DaemonPingResult = client
        .call::<DaemonPing>(EmptyParams {})
        .await
        .expect("daemon.ping");
    assert_eq!(ping.host_os, std::env::consts::OS);
    assert_eq!(ping.host_arch, std::env::consts::ARCH);

    client
        .call::<EventsSubscribe>(EventsSubscribeParams::default())
        .await
        .expect("events.subscribe");

    let created = client
        .call::<SessionCreate>(SessionCreateParams {
            workspace: tmp.path().to_path_buf(),
            mode: SessionMode::Direct,
            title: Some("remote ws session".to_owned()),
            profile: None,
        })
        .await
        .expect("session.create");
    assert_eq!(created.title, "remote ws session");

    let listed = client
        .call::<SessionList>(SessionListParams { workspace: None })
        .await
        .expect("session.list");
    assert!(listed.sessions.iter().any(|s| s.id == created.id));

    let ev1 = service
        .event_bus()
        .publish(
            None,
            EventTopic::RuntimeLog,
            json!({ "runtime_id": "ws-test", "line": "live-1" }),
        )
        .await
        .expect("publish ev1");
    let got1 = tokio::time::timeout(Duration::from_secs(2), event_rx.recv())
        .await
        .expect("ev1 timeout")
        .expect("ev1 payload");
    assert_eq!(got1.seq, ev1.seq);

    // Drop first client and publish an event while disconnected.
    drop(client);
    drop(event_rx);

    let ev2 = service
        .event_bus()
        .publish(
            None,
            EventTopic::RuntimeLog,
            json!({ "runtime_id": "ws-test", "line": "missed-2" }),
        )
        .await
        .expect("publish ev2");

    // Reconnect and replay from ev1.seq.
    let (client2, mut event_rx2) = IpcClient::connect_ws(&ws_url, &token, ClientKind::Desktop)
        .await
        .expect("reconnect ws client");
    client2
        .call::<EventsSubscribe>(EventsSubscribeParams {
            topics: Vec::new(),
            session_id: None,
            since_seq: Some(ev1.seq),
        })
        .await
        .expect("resubscribe since_seq");

    let mut replayed = None;
    for _ in 0..5 {
        if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(2), event_rx2.recv()).await
            && ev.seq == ev2.seq
        {
            replayed = Some(ev);
            break;
        }
    }
    let replayed = replayed.expect("missed event #2 should be replayed via since_seq");
    assert_eq!(
        replayed
            .data
            .get("line")
            .and_then(serde_json::Value::as_str),
        Some("missed-2")
    );

    drop(client2);
    cancel.cancel();
    let _ = srv_task.await;
    service.shutdown().await;
}
