//! Tauri v2 desktop application shell for Axvel.

pub mod bridge;
pub mod commands;

use tauri::Manager;
use tracing::warn;

use crate::bridge::DaemonBridge;

/// Build and run the Tauri v2 desktop application.
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let bridge = DaemonBridge::new();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(bridge)
        .setup(|app| {
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<DaemonBridge>();
                if let Err(err) = state.connect_or_reconnect().await {
                    warn!("initial daemon bridge connection failed: {err}");
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::daemon_status,
            commands::daemon_reconnect,
            commands::rpc_call,
            commands::subscribe_events,
            commands::default_workspace_dir,
            commands::workspace_git_branch,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Axvel desktop shell");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            let bridge = app_handle.state::<DaemonBridge>().inner().clone();
            tauri::async_runtime::block_on(async move {
                bridge.shutdown().await;
            });
        }
    });
}
