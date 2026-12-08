//! Tauri v2 desktop application shell for Axvel.

pub mod bridge;
pub mod commands;
pub mod embedded_browser;

use tauri::{Emitter, Manager};
use tracing::warn;

use crate::bridge::DaemonBridge;
use crate::embedded_browser::EmbeddedBrowserState;

/// Build and run the Tauri v2 desktop application.
pub fn run() {
    let filter = axvel_core::build_env_filter("info").unwrap_or_else(|_| {
        tracing_subscriber::EnvFilter::new("info,chromiumoxide::handler=error")
    });
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();

    let bridge = DaemonBridge::new();
    let embedded_browser_state = EmbeddedBrowserState::new();

    let builder = tauri::Builder::default().plugin(tauri_plugin_dialog::init());
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init());

    let app = builder
        .manage(bridge)
        .manage(embedded_browser_state)
        .setup(|app| {
            let status_handle = app.handle().clone();
            let bridge_state = status_handle.state::<DaemonBridge>();
            let mut status_rx = bridge_state.subscribe_status();
            bridge_state.start_watchdog();

            tauri::async_runtime::spawn(async move {
                while status_rx.changed().await.is_ok() {
                    let snapshot = status_rx.borrow().clone();
                    let _ = status_handle.emit("axvel://connection-status", snapshot);
                }
            });

            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<DaemonBridge>();
                if let Err(err) = state.connect_or_reconnect().await {
                    warn!("initial daemon bridge connection failed: {err}");
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Focused(true) = event {
                let bridge = window.state::<DaemonBridge>().inner().clone();
                tauri::async_runtime::spawn(async move {
                    bridge.recover_on_focus().await;
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::daemon_status,
            commands::daemon_reconnect,
            commands::rpc_call,
            commands::subscribe_events,
            commands::default_workspace_dir,
            commands::workspace_git_branch,
            commands::toggle_devtools,
            commands::embedded_browser_open,
            commands::embedded_browser_set_bounds,
            commands::embedded_browser_set_visible,
            commands::embedded_browser_nav,
            commands::embedded_browser_close,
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
