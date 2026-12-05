use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axvel_ipc::framing::{read_json_frame, write_json_frame};
use axvel_ipc::{
    AuthToken, ConnectionContext, IpcClient, IpcEndpoint, IpcError, IpcServer, RpcHandler,
    load_or_create_token,
};
use axvel_protocol::PROTOCOL_VERSION;
use axvel_protocol::events::{EventEnvelope, EventTopic, MessageDeltaData};
use axvel_protocol::ids::SessionId;
use axvel_protocol::jsonrpc::{
    JsonRpcError, JsonRpcMessage, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, error_codes,
};
use axvel_protocol::methods::{
    ClientKind, DaemonDoctor, DaemonDoctorResult, DoctorCheck, EmptyParams,
};
use chrono::Utc;
use serde_json::json;
use tempfile::TempDir;
use tokio::io::BufReader;
use tokio_util::sync::CancellationToken;

struct EchoHandler;

impl RpcHandler for EchoHandler {
    fn handle<'a>(
        &'a self,
        ctx: &'a ConnectionContext,
        req: JsonRpcRequest,
    ) -> Pin<Box<dyn Future<Output = JsonRpcResponse> + Send + 'a>> {
        Box::pin(async move {
            match req.method.as_str() {
                "daemon.doctor" => {
                    let result = DaemonDoctorResult {
                        healthy: true,
                        checks: vec![DoctorCheck {
                            name: "ipc".into(),
                            ok: true,
                            message: "connected".into(),
                        }],
                    };
                    JsonRpcResponse::ok(
                        req.id,
                        serde_json::to_value(result).expect("serialize doctor"),
                    )
                }
                "test.echo" => JsonRpcResponse::ok(req.id, req.params.unwrap_or(json!(null))),
                "test.emit_event" => {
                    let env = EventEnvelope {
                        seq: 42,
                        ts: Utc::now(),
                        session_id: Some(SessionId::new()),
                        topic: EventTopic::MessageDelta,
                        data: serde_json::to_value(MessageDeltaData {
                            text: "hello-stream".into(),
                        })
                        .expect("serialize delta"),
                    };
                    let notif = JsonRpcNotification::new(
                        "event",
                        Some(serde_json::to_value(&env).expect("serialize envelope")),
                    );
                    let _ = ctx.notify(notif).await;
                    JsonRpcResponse::ok(req.id, json!({"emitted": true}))
                }
                "test.panic" => {
                    panic!("simulated handler panic");
                }
                "test.flood_events" => {
                    let count = req
                        .params
                        .as_ref()
                        .and_then(|v| v.get("count"))
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(650);
                    let mut sent = 0_u64;
                    for seq in 1..=count {
                        let env = EventEnvelope {
                            seq,
                            ts: Utc::now(),
                            session_id: None,
                            topic: EventTopic::RuntimeLog,
                            data: json!({ "runtime_id": "test", "line": format!("line-{seq}") }),
                        };
                        let notif = JsonRpcNotification::new(
                            "event",
                            Some(serde_json::to_value(&env).expect("serialize envelope")),
                        );
                        if ctx.try_notify(notif).unwrap_or(false) {
                            sent += 1;
                        }
                    }
                    JsonRpcResponse::ok(req.id, json!({ "sent": sent }))
                }
                other => JsonRpcResponse::err(
                    Some(req.id),
                    JsonRpcError::new(
                        error_codes::METHOD_NOT_FOUND,
                        format!("unknown method: {other}"),
                        None,
                    ),
                ),
            }
        })
    }
}

fn unique_endpoint(dir: &TempDir) -> IpcEndpoint {
    let suffix = format!(
        "test-{}-{}",
        std::process::id(),
        SessionId::new().as_str().to_ascii_lowercase()
    );
    IpcEndpoint::from_runtime_dir(dir.path(), &suffix)
}

#[tokio::test]
async fn rpc_roundtrip_events_and_multiplexing() {
    let dir = TempDir::new().expect("tempdir");
    let token = load_or_create_token(&dir.path().join("auth")).expect("create token");
    let endpoint = unique_endpoint(&dir);

    let server = IpcServer::bind(
        endpoint.clone(),
        token.clone(),
        "0.1.0-test",
        vec!["events".into()],
        Arc::new(EchoHandler),
    )
    .expect("bind server");

    let cancel = CancellationToken::new();
    let server_cancel = cancel.clone();
    let server_task = tokio::spawn(async move { server.serve(server_cancel).await });

    let (client, mut events) = IpcClient::connect(&endpoint, &token, ClientKind::Cli)
        .await
        .expect("connect client");
    assert_eq!(client.hello_result().protocol, PROTOCOL_VERSION);
    assert_eq!(client.hello_result().daemon_version, "0.1.0-test");

    let doctor = client
        .call::<DaemonDoctor>(EmptyParams {})
        .await
        .expect("doctor rpc");
    assert!(doctor.healthy);
    assert_eq!(doctor.checks[0].name, "ipc");

    // Concurrent multiplexed calls.
    let (r1, r2, r3) = tokio::join!(
        client.call_raw("test.echo", Some(json!({"n": 1}))),
        client.call_raw("test.echo", Some(json!({"n": 2}))),
        client.call_raw("test.echo", Some(json!({"n": 3}))),
    );
    assert_eq!(r1.expect("r1"), json!({"n": 1}));
    assert_eq!(r2.expect("r2"), json!({"n": 2}));
    assert_eq!(r3.expect("r3"), json!({"n": 3}));

    // Server-pushed event notification.
    let emitted = client
        .call_raw("test.emit_event", None)
        .await
        .expect("emit event");
    assert_eq!(emitted, json!({"emitted": true}));

    let ev = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .expect("timed out waiting for event")
        .expect("event channel closed");
    assert_eq!(ev.seq, 42);
    assert_eq!(ev.topic, EventTopic::MessageDelta);
    let delta: MessageDeltaData = serde_json::from_value(ev.data).expect("parse delta");
    assert_eq!(delta.text, "hello-stream");

    cancel.cancel();
    let _ = server_task.await;
}

#[tokio::test]
async fn rejects_bad_token_unauth_method_and_version_mismatch() {
    let dir = TempDir::new().expect("tempdir");
    let token = load_or_create_token(&dir.path().join("auth")).expect("create token");
    let endpoint = unique_endpoint(&dir);

    let server = IpcServer::bind(
        endpoint.clone(),
        token.clone(),
        "0.1.0-test",
        vec![],
        Arc::new(EchoHandler),
    )
    .expect("bind server");

    let cancel = CancellationToken::new();
    let server_cancel = cancel.clone();
    let server_task = tokio::spawn(async move { server.serve(server_cancel).await });

    // 1. Wrong auth token.
    let wrong_token = AuthToken::generate();
    let err = IpcClient::connect(&endpoint, &wrong_token, ClientKind::Exec)
        .await
        .err()
        .expect("wrong token must fail");
    assert!(matches!(err, IpcError::AuthFailed(_)));

    // 2. Protocol version mismatch.
    let err = IpcClient::connect_with_protocol(&endpoint, &token, ClientKind::Cli, 999)
        .await
        .err()
        .expect("version mismatch must fail");
    assert!(matches!(
        err,
        IpcError::VersionMismatch {
            client: 999,
            daemon: PROTOCOL_VERSION
        }
    ));

    // 3. Raw client attempting another RPC before daemon.hello is rejected with UNAUTHORIZED (-32016).
    use interprocess::local_socket::{Name, tokio::Stream, tokio::prelude::*};
    let name: Name<'_> = {
        #[cfg(windows)]
        {
            use interprocess::local_socket::{GenericNamespaced, ToNsName};
            endpoint
                .display_name()
                .strip_prefix(r"\\.\pipe\")
                .expect("pipe prefix")
                .to_ns_name::<GenericNamespaced>()
                .expect("ns name")
        }
        #[cfg(unix)]
        {
            use interprocess::local_socket::{GenericFilePath, ToFsName};
            endpoint
                .socket_path()
                .expect("unix socket path")
                .as_os_str()
                .to_fs_name::<GenericFilePath>()
                .expect("fs name")
        }
    };
    let mut stream = Stream::connect(name).await.expect("raw connect");
    let (rh, mut wh) = tokio::io::split(&mut stream);
    let mut reader = BufReader::new(rh);
    write_json_frame(&mut wh, &JsonRpcRequest::new(1_i64, "daemon.doctor", None))
        .await
        .expect("write unauthenticated request");
    let resp = read_json_frame::<_, JsonRpcMessage>(&mut reader)
        .await
        .expect("read frame")
        .expect("non-eof");
    match resp {
        JsonRpcMessage::Response(r) => {
            let e = r.error.expect("expected error");
            assert_eq!(e.code, error_codes::UNAUTHORIZED);
        }
        other => panic!("unexpected frame: {other:?}"),
    }

    cancel.cancel();
    let _ = server_task.await;
}

#[tokio::test]
async fn isolates_handler_panic_without_killing_connection() {
    let dir = TempDir::new().expect("tempdir");
    let token = load_or_create_token(&dir.path().join("auth")).expect("create token");
    let endpoint = unique_endpoint(&dir);

    let server = IpcServer::bind(
        endpoint.clone(),
        token.clone(),
        "0.1.0-test",
        vec![],
        Arc::new(EchoHandler),
    )
    .expect("bind server");

    let cancel = CancellationToken::new();
    let server_cancel = cancel.clone();
    let server_task = tokio::spawn(async move { server.serve(server_cancel).await });

    let (client, _events) = IpcClient::connect(&endpoint, &token, ClientKind::Desktop)
        .await
        .expect("connect client");

    let panic_err = client
        .call_raw("test.panic", None)
        .await
        .expect_err("panicking RPC must return structured error");
    assert!(matches!(
        panic_err,
        IpcError::Rpc {
            code: error_codes::INTERNAL_ERROR,
            ..
        }
    ));

    let echo = client
        .call_raw("test.echo", Some(json!({ "ok": true })))
        .await
        .expect("connection must remain usable after handler panic");
    assert_eq!(echo, json!({ "ok": true }));

    cancel.cancel();
    let _ = server_task.await;
}

#[tokio::test]
async fn slow_event_consumer_does_not_block_or_kill_rpc() {
    let dir = TempDir::new().expect("tempdir");
    let token = load_or_create_token(&dir.path().join("auth")).expect("create token");
    let endpoint = unique_endpoint(&dir);

    let server = IpcServer::bind(
        endpoint.clone(),
        token.clone(),
        "0.1.0-test",
        vec!["events".into()],
        Arc::new(EchoHandler),
    )
    .expect("bind server");

    let cancel = CancellationToken::new();
    let server_cancel = cancel.clone();
    let server_task = tokio::spawn(async move { server.serve(server_cancel).await });

    let (client, _slow_events_unpolled) =
        IpcClient::connect(&endpoint, &token, ClientKind::Desktop)
            .await
            .expect("connect client");

    let flood = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        client.call_raw("test.flood_events", Some(json!({ "count": 700 }))),
    )
    .await
    .expect("flood_events should not stall")
    .expect("flood_events rpc");
    assert!(
        flood
            .get("sent")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
            > 0
    );

    let echo = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        client.call_raw("test.echo", Some(json!({ "after_flood": 1 }))),
    )
    .await
    .expect("echo should remain responsive")
    .expect("echo after flood");
    assert_eq!(echo, json!({ "after_flood": 1 }));
    assert!(!client.is_closed());

    cancel.cancel();
    let _ = server_task.await;
}
