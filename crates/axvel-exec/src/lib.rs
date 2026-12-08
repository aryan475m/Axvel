//! Cross-platform PTY management and OS process isolation for Axvel.

pub mod error;
pub mod pty;
pub mod ring;
pub mod sandbox;

pub use error::ExecError;
pub use pty::{PtyEvent, PtyManager, PtySpawnSpec, TerminalSessionInfo, resolve_default_shell};
pub use ring::{DEFAULT_SCROLLBACK_BYTES, RingBuffer};
pub use sandbox::{
    CommandSpec, FsNetPolicy, IsolationLevel, NativeSandbox, ProcessGuard, ProcessGuardConfig,
    Sandbox, SandboxedChild, default_isolation_level, default_sandbox,
};

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use tempfile::TempDir;
    use tokio::sync::mpsc;

    use super::*;

    fn is_pid_alive(pid: u32) -> bool {
        #[cfg(target_os = "windows")]
        {
            let out = std::process::Command::new("tasklist")
                .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
                .output();
            match out {
                Ok(o) => {
                    let stdout = String::from_utf8_lossy(&o.stdout);
                    stdout.contains(&format!("\"{pid}\""))
                }
                Err(_) => false,
            }
        }
        #[cfg(target_os = "linux")]
        {
            match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Ok(raw) => crate::sandbox::proc_stat_is_alive(&raw),
                Err(_) => false,
            }
        }
        #[cfg(all(unix, not(target_os = "linux")))]
        {
            std::process::Command::new("kill")
                .args(["-0", &pid.to_string()])
                .status()
                .is_ok_and(|s| s.success())
        }
    }

    fn wait_for_pid_exit(pid: u32, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if !is_pid_alive(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(75));
        }
        !is_pid_alive(pid)
    }

    #[tokio::test]
    async fn pty_spawn_execute_capture_output_and_exit_code() {
        let tmp = TempDir::new().expect("tempdir");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let manager = PtyManager::new(tx);

        let session = manager
            .spawn(PtySpawnSpec {
                cwd: tmp.path().to_path_buf(),
                shell: None,
                args: Vec::new(),
                cols: 100,
                rows: 30,
                env: Vec::new(),
                max_memory_bytes: None,
            })
            .expect("spawn PTY");

        assert_eq!(session.isolation, default_isolation_level());
        assert!(session.running);
        assert!(session.pid.is_some());

        #[cfg(target_os = "windows")]
        let cmd = "Write-Output 'AXVEL_PTY_OK'; exit 7\r\n";
        #[cfg(not(target_os = "windows"))]
        let cmd = "echo AXVEL_PTY_OK; exit 7\n";

        let mut captured = Vec::new();
        let mut command_sent = false;
        let got_exit: Option<Option<i32>>;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let ev = match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(ev)) => ev,
                Ok(None) => panic!(
                    "PTY event channel closed; captured={:?}",
                    String::from_utf8_lossy(&captured)
                ),
                Err(_) => panic!(
                    "timed out waiting for PTY events; captured={:?}",
                    String::from_utf8_lossy(&captured)
                ),
            };
            match ev {
                PtyEvent::Output { id, data } if id == session.id => {
                    captured.extend_from_slice(&data);
                    if data.windows(4).any(|w| w == b"\x1b[6n") {
                        let _ = manager.write(&session.id, b"\x1b[1;1R");
                    }
                    if !command_sent
                        && (String::from_utf8_lossy(&captured).contains("PS ")
                            || String::from_utf8_lossy(&captured).contains("$ ")
                            || String::from_utf8_lossy(&captured).contains("> "))
                    {
                        command_sent = true;
                        manager
                            .write(&session.id, cmd.as_bytes())
                            .expect("write command");
                    }
                }
                PtyEvent::Exit { id, exit_code } if id == session.id => {
                    got_exit = Some(exit_code);
                    break;
                }
                _ => {}
            }
        }

        let text = String::from_utf8_lossy(&captured);
        assert!(
            text.contains("AXVEL_PTY_OK"),
            "expected AXVEL_PTY_OK in PTY output, got: {text:?}"
        );
        assert_eq!(got_exit, Some(Some(7)));

        let history = manager.history(&session.id).expect("history");
        assert_eq!(history, captured);

        let listed = manager.list();
        let entry = listed
            .iter()
            .find(|s| s.id == session.id)
            .expect("listed session");
        assert!(!entry.running);
        assert_eq!(entry.exit_code, Some(7));
    }

    #[tokio::test]
    async fn pty_dynamic_resize_updates_dimensions_and_rejects_zero() {
        let tmp = TempDir::new().expect("tempdir");
        let (tx, _rx) = mpsc::unbounded_channel();
        let manager = PtyManager::new(tx);

        let session = manager
            .spawn(PtySpawnSpec {
                cwd: tmp.path().to_path_buf(),
                shell: None,
                args: Vec::new(),
                cols: 80,
                rows: 24,
                env: Vec::new(),
                max_memory_bytes: None,
            })
            .expect("spawn PTY");

        assert!(matches!(
            manager.resize(&session.id, 0, 24),
            Err(ExecError::InvalidDimensions { cols: 0, rows: 24 })
        ));
        assert!(matches!(
            manager.resize(&session.id, 80, 0),
            Err(ExecError::InvalidDimensions { cols: 80, rows: 0 })
        ));

        manager.resize(&session.id, 132, 42).expect("resize PTY");
        let listed = manager.list();
        let entry = listed
            .iter()
            .find(|s| s.id == session.id)
            .expect("listed session");
        assert_eq!(entry.cols, 132);
        assert_eq!(entry.rows, 42);

        assert!(manager.close(&session.id).expect("close PTY"));
        assert!(!manager.close(&session.id).expect("second close"));
    }

    #[tokio::test]
    async fn pty_close_and_drop_kill_entire_child_process_tree() {
        let tmp = TempDir::new().expect("tempdir");

        // Case 1: explicit close() terminates both shell and grandchild process.
        {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let manager = PtyManager::new(tx);
            let marker = tmp.path().join("grandchild1.pid");
            let child_pid =
                spawn_long_lived_grandchild(&manager, &mut rx, tmp.path(), &marker).await;
            assert!(
                is_pid_alive(child_pid),
                "expected grandchild PID {child_pid} to be alive before close()"
            );

            let sessions = manager.list();
            assert_eq!(sessions.len(), 1);
            assert_eq!(
                sessions[0].isolation,
                default_isolation_level(),
                "expected active JobObject/ProcessGroup isolation"
            );
            let shell_pid = sessions[0].pid.expect("shell pid");
            assert!(manager.close(&sessions[0].id).expect("close PTY"));

            assert!(
                wait_for_pid_exit(child_pid, Duration::from_secs(5)),
                "grandchild PID {child_pid} survived PTY close"
            );
            assert!(
                wait_for_pid_exit(shell_pid, Duration::from_secs(5)),
                "shell PID {shell_pid} survived PTY close"
            );
        }

        // Case 2: dropping PtyManager terminates both shell and grandchild process.
        let marker2 = tmp.path().join("grandchild2.pid");
        let (shell_pid2, child_pid2) = {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let manager = PtyManager::new(tx);
            let child_pid =
                spawn_long_lived_grandchild(&manager, &mut rx, tmp.path(), &marker2).await;
            let shell_pid = manager.list()[0].pid.expect("shell pid");
            (shell_pid, child_pid)
        };

        assert!(
            wait_for_pid_exit(child_pid2, Duration::from_secs(5)),
            "grandchild PID {child_pid2} survived PtyManager drop"
        );
        assert!(
            wait_for_pid_exit(shell_pid2, Duration::from_secs(5)),
            "shell PID {shell_pid2} survived PtyManager drop"
        );
    }

    async fn spawn_long_lived_grandchild(
        manager: &PtyManager,
        rx: &mut mpsc::UnboundedReceiver<PtyEvent>,
        cwd: &Path,
        marker_path: &Path,
    ) -> u32 {
        let session = manager
            .spawn(PtySpawnSpec {
                cwd: cwd.to_path_buf(),
                shell: None,
                args: Vec::new(),
                cols: 100,
                rows: 30,
                env: Vec::new(),
                max_memory_bytes: None,
            })
            .expect("spawn PTY for tree termination test");

        #[cfg(target_os = "windows")]
        let cmd = format!(
            "$p = Start-Process -FilePath 'powershell.exe' -ArgumentList '-NoProfile','-Command','Start-Sleep -Seconds 60' -NoNewWindow -PassThru; Set-Content -Path '{}' -Value $p.Id\r\n",
            marker_path.display()
        );
        #[cfg(not(target_os = "windows"))]
        let cmd = format!("sleep 60 & echo $! > '{}'\n", marker_path.display());

        let mut command_sent = false;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(raw) = std::fs::read_to_string(marker_path)
                && let Ok(pid) = raw.trim().parse::<u32>()
            {
                return pid;
            }
            if !command_sent {
                // On non-Windows shells that emit immediately without a PS prompt, send after first
                // output or brief delay; on Windows, answer DSR (`\x1b[6n`) so PSReadLine unblocks.
                if let Ok(Some(PtyEvent::Output { id, data })) =
                    tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
                    && id == session.id
                {
                    if data.windows(4).any(|w| w == b"\x1b[6n") {
                        let _ = manager.write(&session.id, b"\x1b[1;1R");
                    }
                    let txt = String::from_utf8_lossy(&data);
                    if txt.contains("PS ")
                        || txt.contains("$ ")
                        || txt.contains("> ")
                        || !cfg!(windows)
                    {
                        command_sent = true;
                        manager
                            .write(&session.id, cmd.as_bytes())
                            .expect("write grandchild spawn command");
                    }
                } else if !cfg!(windows) {
                    command_sent = true;
                    manager
                        .write(&session.id, cmd.as_bytes())
                        .expect("write grandchild spawn command");
                }
            } else {
                while let Ok(ev) = rx.try_recv() {
                    if let PtyEvent::Output { id, data } = ev
                        && id == session.id
                        && data.windows(4).any(|w| w == b"\x1b[6n")
                    {
                        let _ = manager.write(&session.id, b"\x1b[1;1R");
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for grandchild PID file {}",
                marker_path.display()
            );
        }
    }
}
