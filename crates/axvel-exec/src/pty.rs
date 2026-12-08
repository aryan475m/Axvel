//! Cross-platform interactive PTY manager backed by `portable-pty` and OS process isolation.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
#[cfg(not(target_os = "windows"))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex as StdMutex};
use std::thread::JoinHandle;
use std::time::Duration;

use axvel_protocol::methods::{IsolationLevel, TerminalSessionDto};
use chrono::{DateTime, Utc};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::mpsc;
use tracing::{debug, warn};
use ulid::Ulid;

use crate::error::ExecError;
use crate::ring::{DEFAULT_SCROLLBACK_BYTES, RingBuffer};
use crate::sandbox::{ProcessGuard, ProcessGuardConfig};

const MAX_RETAINED_EXITED: usize = 20;

/// Events emitted asynchronously by [`PtyManager`] for live terminal streaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyEvent {
    /// Raw byte chunk produced by the PTY master reader.
    Output {
        /// Terminal session identifier.
        id: String,
        /// Raw terminal output bytes.
        data: Vec<u8>,
    },
    /// Terminal shell exited or was terminated.
    Exit {
        /// Terminal session identifier.
        id: String,
        /// Child exit code if reported by the OS.
        exit_code: Option<i32>,
    },
}

/// Launch configuration for spawning an interactive PTY session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtySpawnSpec {
    /// Initial working directory (must exist and be a directory).
    pub cwd: PathBuf,
    /// Optional explicit shell executable override.
    pub shell: Option<String>,
    /// Optional extra arguments passed to the shell (defaults to interactive flags when omitted).
    pub args: Vec<String>,
    /// Initial terminal width in columns.
    pub cols: u16,
    /// Initial terminal height in rows.
    pub rows: u16,
    /// Additional environment variables.
    pub env: Vec<(String, String)>,
    /// Optional Job Object memory cap in bytes (Windows).
    pub max_memory_bytes: Option<usize>,
}

/// Snapshot metadata for an active or recently exited PTY session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSessionInfo {
    /// Terminal identifier (`term_<ULID>`).
    pub id: String,
    /// Shell executable name or path.
    pub shell: String,
    /// Working directory.
    pub cwd: PathBuf,
    /// OS process ID if known.
    pub pid: Option<u32>,
    /// Current columns.
    pub cols: u16,
    /// Current rows.
    pub rows: u16,
    /// Active OS process isolation level.
    pub isolation: IsolationLevel,
    /// Whether the shell is still running.
    pub running: bool,
    /// Process exit code once exited.
    pub exit_code: Option<i32>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Exit timestamp if terminated.
    pub exited_at: Option<DateTime<Utc>>,
}

impl From<TerminalSessionInfo> for TerminalSessionDto {
    fn from(info: TerminalSessionInfo) -> Self {
        Self {
            id: info.id,
            shell: info.shell,
            cwd: info.cwd,
            pid: info.pid,
            cols: info.cols,
            rows: info.rows,
            isolation: info.isolation,
            running: info.running,
            exit_code: info.exit_code,
            created_at: info.created_at,
            exited_at: info.exited_at,
        }
    }
}

#[derive(Debug, Clone)]
struct PtySessionState {
    id: String,
    shell: String,
    cwd: PathBuf,
    pid: Option<u32>,
    cols: u16,
    rows: u16,
    isolation: IsolationLevel,
    running: bool,
    exit_code: Option<i32>,
    created_at: DateTime<Utc>,
    exited_at: Option<DateTime<Utc>>,
}

impl PtySessionState {
    fn snapshot(&self) -> TerminalSessionInfo {
        TerminalSessionInfo {
            id: self.id.clone(),
            shell: self.shell.clone(),
            cwd: self.cwd.clone(),
            pid: self.pid,
            cols: self.cols,
            rows: self.rows,
            isolation: self.isolation,
            running: self.running,
            exit_code: self.exit_code,
            created_at: self.created_at,
            exited_at: self.exited_at,
        }
    }
}

struct PtySessionHandle {
    state: StdMutex<PtySessionState>,
    ring: Arc<StdMutex<RingBuffer>>,
    writer: StdMutex<Option<Box<dyn Write + Send>>>,
    master: StdMutex<Option<Box<dyn MasterPty + Send>>>,
    killer: StdMutex<Option<Box<dyn ChildKiller + Send + Sync>>>,
    guard: StdMutex<Option<ProcessGuard>>,
    exit_emitted: AtomicBool,
    terminated: AtomicBool,
    reaped: (StdMutex<bool>, Condvar),
}

impl PtySessionHandle {
    fn terminate_and_cleanup(&self) {
        self.terminated.store(true, Ordering::SeqCst);
        if let Some(mut guard) = lock_unpoison(&self.guard).take() {
            guard.terminate();
        }
        if let Some(mut killer) = lock_unpoison(&self.killer).take() {
            let _ = killer.kill();
        }
        *lock_unpoison(&self.writer) = None;
        *lock_unpoison(&self.master) = None;

        // Wait briefly for the waiter thread's `child.wait()` to reap the direct PTY child so
        // zombies are cleared immediately before close()/drop() returns.
        let (lock, cvar) = &self.reaped;
        let guard = lock_unpoison(lock);
        let _ = cvar.wait_timeout_while(guard, Duration::from_millis(200), |reaped| !*reaped);

        let mut st = lock_unpoison(&self.state);
        st.running = false;
        if st.exited_at.is_none() {
            st.exited_at = Some(Utc::now());
        }
    }
}

/// Manages interactive PTY sessions, scrollback ring buffers, and process-tree guards.
pub struct PtyManager {
    sessions: Arc<StdMutex<HashMap<String, Arc<PtySessionHandle>>>>,
    event_tx: mpsc::UnboundedSender<PtyEvent>,
    scrollback_bytes: usize,
}

impl PtyManager {
    /// Create a [`PtyManager`] with the default 256 KiB per-session scrollback buffer.
    #[must_use]
    pub fn new(event_tx: mpsc::UnboundedSender<PtyEvent>) -> Self {
        Self::with_scrollback(event_tx, DEFAULT_SCROLLBACK_BYTES)
    }

    /// Create a [`PtyManager`] with an explicit scrollback capacity in bytes.
    #[must_use]
    pub fn with_scrollback(
        event_tx: mpsc::UnboundedSender<PtyEvent>,
        scrollback_bytes: usize,
    ) -> Self {
        Self {
            sessions: Arc::new(StdMutex::new(HashMap::new())),
            event_tx,
            scrollback_bytes: scrollback_bytes.max(1024),
        }
    }

    /// Spawn a new interactive PTY session and attach an OS [`ProcessGuard`].
    pub fn spawn(&self, spec: PtySpawnSpec) -> Result<TerminalSessionInfo, ExecError> {
        if spec.cols == 0 || spec.rows == 0 {
            return Err(ExecError::InvalidDimensions {
                cols: spec.cols,
                rows: spec.rows,
            });
        }
        if !spec.cwd.is_dir() {
            return Err(ExecError::InvalidCwd(spec.cwd));
        }

        let (shell, default_args) = resolve_default_shell(spec.shell.as_deref());
        let args = if spec.args.is_empty() && spec.shell.is_none() {
            default_args
        } else {
            spec.args
        };

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: spec.rows,
                cols: spec.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| ExecError::Pty(format!("openpty failed: {err}")))?;

        let mut cmd = CommandBuilder::new(&shell);
        if !args.is_empty() {
            cmd.args(&args);
        }
        cmd.cwd(&spec.cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|err| ExecError::Pty(format!("spawn '{shell}' failed: {err}")))?;

        // Close slave side in the parent immediately so EOF propagates cleanly on exit.
        drop(pair.slave);

        let pid = child.process_id();
        let killer = child.clone_killer();
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|err| ExecError::Pty(format!("try_clone_reader failed: {err}")))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|err| ExecError::Pty(format!("take_writer failed: {err}")))?;

        let (guard, isolation) = match pid {
            Some(child_pid) => match ProcessGuard::attach_pid(
                child_pid,
                ProcessGuardConfig {
                    max_memory_bytes: spec.max_memory_bytes,
                },
            ) {
                Ok(g) => {
                    let lvl = g.isolation_level();
                    (Some(g), lvl)
                }
                Err(err) => {
                    warn!(
                        pid = child_pid,
                        error = %err,
                        "failed to attach OS process guard to PTY child; running unsandboxed"
                    );
                    (None, IsolationLevel::Unsandboxed)
                }
            },
            None => (None, IsolationLevel::Unsandboxed),
        };

        let id = format!("term_{}", Ulid::generate());
        let created_at = Utc::now();
        let ring = Arc::new(StdMutex::new(RingBuffer::new(self.scrollback_bytes)));
        let state = PtySessionState {
            id: id.clone(),
            shell: shell.clone(),
            cwd: spec.cwd,
            pid,
            cols: spec.cols,
            rows: spec.rows,
            isolation,
            running: true,
            exit_code: None,
            created_at,
            exited_at: None,
        };
        let initial_info = state.snapshot();

        let handle = Arc::new(PtySessionHandle {
            state: StdMutex::new(state),
            ring: Arc::clone(&ring),
            writer: StdMutex::new(Some(writer)),
            master: StdMutex::new(Some(pair.master)),
            killer: StdMutex::new(Some(killer)),
            guard: StdMutex::new(guard),
            exit_emitted: AtomicBool::new(false),
            terminated: AtomicBool::new(false),
            reaped: (StdMutex::new(false), Condvar::new()),
        });

        {
            let mut map = lock_unpoison(&self.sessions);
            map.insert(id.clone(), Arc::clone(&handle));
            prune_exited_sessions(&mut map);
        }

        let reader_handle =
            spawn_reader_thread(id.clone(), reader, Arc::clone(&ring), self.event_tx.clone())?;

        spawn_waiter_thread(
            id,
            child,
            handle,
            reader_handle,
            Arc::clone(&self.sessions),
            self.event_tx.clone(),
        )?;

        Ok(initial_info)
    }

    /// Write raw stdin bytes into an active PTY session.
    pub fn write(&self, id: &str, data: &[u8]) -> Result<(), ExecError> {
        let handle = self.get_handle(id)?;
        let mut writer_guard = lock_unpoison(&handle.writer);
        let Some(writer) = writer_guard.as_mut() else {
            return Err(ExecError::Closed(id.to_owned()));
        };
        writer.write_all(data)?;
        writer.flush()?;
        Ok(())
    }

    /// Resize the PTY grid (`cols` x `rows`).
    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<(), ExecError> {
        if cols == 0 || rows == 0 {
            return Err(ExecError::InvalidDimensions { cols, rows });
        }
        let handle = self.get_handle(id)?;
        {
            let master_guard = lock_unpoison(&handle.master);
            let Some(master) = master_guard.as_ref() else {
                return Err(ExecError::Closed(id.to_owned()));
            };
            master
                .resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|err| ExecError::Pty(format!("resize failed: {err}")))?;
        }
        let mut st = lock_unpoison(&handle.state);
        st.cols = cols;
        st.rows = rows;
        Ok(())
    }

    /// Return a snapshot of the bounded scrollback ring buffer for `id`.
    pub fn history(&self, id: &str) -> Result<Vec<u8>, ExecError> {
        let handle = self.get_handle(id)?;
        let ring = lock_unpoison(&handle.ring);
        Ok(ring.snapshot())
    }

    /// Return metadata for all active and recently exited sessions sorted by creation time.
    #[must_use]
    pub fn list(&self) -> Vec<TerminalSessionInfo> {
        let map = lock_unpoison(&self.sessions);
        let mut out: Vec<TerminalSessionInfo> = map
            .values()
            .map(|h| lock_unpoison(&h.state).snapshot())
            .collect();
        out.sort_by_key(|s| s.created_at);
        out
    }

    /// Terminate and remove terminal session `id`. Returns `false` if no such session existed.
    pub fn close(&self, id: &str) -> Result<bool, ExecError> {
        let maybe_handle = {
            let mut map = lock_unpoison(&self.sessions);
            map.remove(id)
        };
        let Some(handle) = maybe_handle else {
            return Ok(false);
        };
        handle.terminate_and_cleanup();
        if !handle.exit_emitted.swap(true, Ordering::SeqCst) {
            let exit_code = lock_unpoison(&handle.state).exit_code;
            let _ = self.event_tx.send(PtyEvent::Exit {
                id: id.to_owned(),
                exit_code,
            });
        }
        Ok(true)
    }

    /// Terminate all active PTY sessions and release their OS process guards.
    pub fn close_all(&self) {
        let drained: Vec<(String, Arc<PtySessionHandle>)> = {
            let mut map = lock_unpoison(&self.sessions);
            map.drain().collect()
        };
        for (id, handle) in drained {
            handle.terminate_and_cleanup();
            if !handle.exit_emitted.swap(true, Ordering::SeqCst) {
                let exit_code = lock_unpoison(&handle.state).exit_code;
                let _ = self.event_tx.send(PtyEvent::Exit { id, exit_code });
            }
        }
    }

    fn get_handle(&self, id: &str) -> Result<Arc<PtySessionHandle>, ExecError> {
        let map = lock_unpoison(&self.sessions);
        map.get(id)
            .cloned()
            .ok_or_else(|| ExecError::NotFound(id.to_owned()))
    }
}

impl Drop for PtyManager {
    fn drop(&mut self) {
        self.close_all();
    }
}

/// Resolve the default interactive shell executable and initial flags for the current OS.
#[must_use]
pub fn resolve_default_shell(requested: Option<&str>) -> (String, Vec<String>) {
    if let Some(raw) = requested
        && !raw.trim().is_empty()
    {
        return (raw.trim().to_owned(), Vec::new());
    }

    #[cfg(target_os = "windows")]
    {
        if find_in_path("pwsh.exe") {
            return ("pwsh.exe".to_owned(), vec!["-NoLogo".to_owned()]);
        }
        ("powershell.exe".to_owned(), vec!["-NoLogo".to_owned()])
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(shell) = std::env::var("SHELL")
            && !shell.trim().is_empty()
            && Path::new(&shell).exists()
        {
            return (shell, Vec::new());
        }
        ("/bin/sh".to_owned(), Vec::new())
    }
}

#[cfg(target_os = "windows")]
fn find_in_path(binary: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(binary);
        candidate.is_file()
    })
}

fn spawn_reader_thread(
    id: String,
    mut reader: Box<dyn Read + Send>,
    ring: Arc<StdMutex<RingBuffer>>,
    event_tx: mpsc::UnboundedSender<PtyEvent>,
) -> Result<JoinHandle<()>, ExecError> {
    std::thread::Builder::new()
        .name(format!("axvel-pty-read-{id}"))
        .spawn(move || {
            let mut buf = [0_u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let chunk = &buf[..n];
                        {
                            let mut guard = lock_unpoison(&ring);
                            guard.push(chunk);
                        }
                        if event_tx
                            .send(PtyEvent::Output {
                                id: id.clone(),
                                data: chunk.to_vec(),
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    Err(err) => {
                        debug!(terminal_id = %id, error = %err, "PTY reader loop ended");
                        break;
                    }
                }
            }
        })
        .map_err(|err| ExecError::Pty(format!("failed to spawn PTY reader thread: {err}")))
}

fn spawn_waiter_thread(
    id: String,
    mut child: Box<dyn portable_pty::Child + Send + Sync>,
    handle: Arc<PtySessionHandle>,
    reader_handle: JoinHandle<()>,
    sessions: Arc<StdMutex<HashMap<String, Arc<PtySessionHandle>>>>,
    event_tx: mpsc::UnboundedSender<PtyEvent>,
) -> Result<(), ExecError> {
    std::thread::Builder::new()
        .name(format!("axvel-pty-wait-{id}"))
        .spawn(move || {
            let exit_code = match child.wait() {
                Ok(status) => i32::try_from(status.exit_code()).ok(),
                Err(err) => {
                    debug!(terminal_id = %id, error = %err, "PTY child.wait failed");
                    None
                }
            };

            {
                let (lock, cvar) = &handle.reaped;
                *lock_unpoison(lock) = true;
                cvar.notify_all();
            }

            // Give ConPTY / OS pipe buffers a brief window to flush final output bytes before
            // dropping the master handle closes the pseudo-console.
            if !handle.terminated.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(40));
            }

            *lock_unpoison(&handle.writer) = None;
            *lock_unpoison(&handle.master) = None;
            *lock_unpoison(&handle.killer) = None;
            *lock_unpoison(&handle.guard) = None;

            let _ = reader_handle.join();

            {
                let mut st = lock_unpoison(&handle.state);
                st.running = false;
                st.exit_code = exit_code;
                if st.exited_at.is_none() {
                    st.exited_at = Some(Utc::now());
                }
            }

            {
                let mut map = lock_unpoison(&sessions);
                prune_exited_sessions(&mut map);
            }

            if !handle.exit_emitted.swap(true, Ordering::SeqCst) {
                let _ = event_tx.send(PtyEvent::Exit { id, exit_code });
            }
        })
        .map(|_| ())
        .map_err(|err| ExecError::Pty(format!("failed to spawn PTY waiter thread: {err}")))
}

fn prune_exited_sessions(sessions: &mut HashMap<String, Arc<PtySessionHandle>>) {
    let mut exited: Vec<(String, DateTime<Utc>)> = sessions
        .iter()
        .filter_map(|(id, h)| {
            let st = lock_unpoison(&h.state);
            if st.running {
                None
            } else {
                Some((id.clone(), st.exited_at.unwrap_or(st.created_at)))
            }
        })
        .collect();

    if exited.len() <= MAX_RETAINED_EXITED {
        return;
    }

    exited.sort_by_key(|(_, ts)| *ts);
    let remove_count = exited.len() - MAX_RETAINED_EXITED;
    for (id, _) in exited.into_iter().take(remove_count) {
        sessions.remove(&id);
    }
}

fn lock_unpoison<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
