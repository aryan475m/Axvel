//! OS-level process isolation (`Sandbox` trait and `ProcessGuard` backends).

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

pub use axvel_protocol::methods::IsolationLevel;

use crate::error::ExecError;

/// Configuration applied when attaching an OS [`ProcessGuard`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessGuardConfig {
    /// Optional per-Job-Object memory cap in bytes (Windows).
    pub max_memory_bytes: Option<usize>,
}

/// Filesystem, network, and resource policy passed to a [`Sandbox`] backend.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FsNetPolicy {
    /// Workspace root allowed for read/write execution.
    pub workspace_root: Option<PathBuf>,
    /// Whether outbound network access is permitted.
    pub allow_network: bool,
    /// Optional memory cap in bytes enforced at the OS containment boundary.
    pub max_memory_bytes: Option<usize>,
}

/// Non-PTY command specification spawned via [`Sandbox::spawn`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    /// Program name or path.
    pub program: String,
    /// Command-line arguments.
    pub args: Vec<String>,
    /// Optional working directory.
    pub cwd: Option<PathBuf>,
    /// Environment variable overrides.
    pub env: Vec<(String, String)>,
}

/// OS process containment guard that terminates the entire child process tree
/// when explicitly terminated or dropped.
pub struct ProcessGuard {
    #[cfg(target_os = "windows")]
    imp: windows_impl::JobGuard,
    #[cfg(unix)]
    imp: unix_impl::GroupGuard,
    #[cfg(not(any(target_os = "windows", unix)))]
    _marker: (),
}

impl ProcessGuard {
    /// Attach an existing child process (by OS PID) to a kill-on-close containment guard.
    pub fn attach_pid(pid: u32, config: ProcessGuardConfig) -> Result<Self, ExecError> {
        #[cfg(target_os = "windows")]
        {
            Ok(Self {
                imp: windows_impl::JobGuard::attach(pid, config)?,
            })
        }

        #[cfg(unix)]
        {
            let _ = config;
            Ok(Self {
                imp: unix_impl::GroupGuard::attach(pid)?,
            })
        }

        #[cfg(not(any(target_os = "windows", unix)))]
        {
            let _ = (pid, config);
            Ok(Self { _marker: () })
        }
    }

    /// Report the [`IsolationLevel`] enforced by this guard.
    #[must_use]
    pub const fn isolation_level(&self) -> IsolationLevel {
        default_isolation_level()
    }

    /// Immediately terminate the entire guarded process tree.
    pub fn terminate(&mut self) {
        #[cfg(target_os = "windows")]
        self.imp.terminate();

        #[cfg(unix)]
        self.imp.terminate();
    }
}

/// Report the host OS's default process isolation level.
#[must_use]
pub const fn default_isolation_level() -> IsolationLevel {
    #[cfg(target_os = "windows")]
    {
        IsolationLevel::JobObject
    }
    #[cfg(all(unix, not(target_os = "windows")))]
    {
        IsolationLevel::ProcessGroup
    }
    #[cfg(not(any(target_os = "windows", unix)))]
    {
        IsolationLevel::Unsandboxed
    }
}

/// Spawned child process wrapped with its OS [`ProcessGuard`].
pub struct SandboxedChild {
    child: Child,
    guard: Option<ProcessGuard>,
    isolation: IsolationLevel,
}

impl SandboxedChild {
    /// Return the child OS process ID.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Return the active [`IsolationLevel`] for this child.
    #[must_use]
    pub const fn isolation(&self) -> IsolationLevel {
        self.isolation
    }

    /// Borrow the underlying [`std::process::Child`].
    #[must_use]
    pub fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    /// Terminate the entire guarded process tree and reap the child handle.
    pub fn terminate(&mut self) {
        if let Some(guard) = self.guard.as_mut() {
            guard.terminate();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for SandboxedChild {
    fn drop(&mut self) {
        if let Some(mut guard) = self.guard.take() {
            guard.terminate();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Cross-platform sandbox abstraction (ADR 013).
pub trait Sandbox: Send + Sync {
    /// Report the [`IsolationLevel`] this sandbox backend enforces.
    fn level(&self) -> IsolationLevel;

    /// Spawn `cmd` under `policy` and return a guarded [`SandboxedChild`].
    fn spawn(&self, cmd: CommandSpec, policy: &FsNetPolicy) -> Result<SandboxedChild, ExecError>;
}

/// Native host isolation backend (Windows Job Objects / Unix process groups).
#[derive(Debug, Default)]
pub struct NativeSandbox;

impl Sandbox for NativeSandbox {
    fn level(&self) -> IsolationLevel {
        default_isolation_level()
    }

    fn spawn(&self, spec: CommandSpec, policy: &FsNetPolicy) -> Result<SandboxedChild, ExecError> {
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(ref cwd) = spec.cwd {
            cmd.current_dir(cwd);
        } else if let Some(ref ws) = policy.workspace_root {
            cmd.current_dir(ws);
        }

        for (k, v) in &spec.env {
            cmd.env(k, v);
        }

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let child = cmd.spawn().map_err(|err| {
            ExecError::Sandbox(format!("failed to spawn '{}': {err}", spec.program))
        })?;

        let pid = child.id();
        let guard = ProcessGuard::attach_pid(
            pid,
            ProcessGuardConfig {
                max_memory_bytes: policy.max_memory_bytes,
            },
        )?;
        let isolation = guard.isolation_level();

        Ok(SandboxedChild {
            child,
            guard: Some(guard),
            isolation,
        })
    }
}

/// Construct the default host [`Sandbox`] implementation.
#[must_use]
pub fn default_sandbox() -> Arc<dyn Sandbox> {
    Arc::new(NativeSandbox)
}

#[cfg(target_os = "windows")]
mod windows_impl {
    #![allow(unsafe_code)]

    use std::mem::size_of;

    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_JOB_MEMORY,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    use crate::error::ExecError;
    use crate::sandbox::ProcessGuardConfig;

    pub(super) struct JobGuard {
        job: HANDLE,
    }

    // SAFETY: Windows `HANDLE` for a Job Object is thread-safe for assignment, termination, and closing.
    unsafe impl Send for JobGuard {}
    // SAFETY: Windows `HANDLE` for a Job Object can be shared across threads safely.
    unsafe impl Sync for JobGuard {}

    impl JobGuard {
        pub(super) fn attach(pid: u32, config: ProcessGuardConfig) -> Result<Self, ExecError> {
            // SAFETY: Creating an anonymous Job Object with null security attributes and name is valid.
            let job = unsafe { CreateJobObjectW(None, None) }
                .map_err(|err| ExecError::ProcessGuard(format!("CreateJobObjectW: {err}")))?;

            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            if let Some(limit_bytes) = config.max_memory_bytes.filter(|&b| b > 0) {
                info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
                info.JobMemoryLimit = limit_bytes;
            }

            let info_len = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                .map_err(|err| ExecError::ProcessGuard(format!("limit struct size: {err}")))?;

            // SAFETY: `job` is a valid Job Object handle and `info` is a properly sized, aligned struct.
            let set_res = unsafe {
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    info_len,
                )
            };
            if let Err(err) = set_res {
                // SAFETY: Closing our newly created `job` handle on error prevents handle leaks.
                unsafe {
                    let _ = CloseHandle(job);
                }
                return Err(ExecError::ProcessGuard(format!(
                    "SetInformationJobObject: {err}"
                )));
            }

            // SAFETY: `OpenProcess` requests `PROCESS_SET_QUOTA | PROCESS_TERMINATE` required by
            // `AssignProcessToJobObject` for the live child `pid`.
            let proc_handle =
                unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) }.map_err(
                    |err| {
                        // SAFETY: Clean up `job` handle on failure.
                        unsafe {
                            let _ = CloseHandle(job);
                        }
                        ExecError::ProcessGuard(format!("OpenProcess({pid}): {err}"))
                    },
                )?;

            // SAFETY: Both `job` and `proc_handle` are valid Win32 handles.
            let assign_res = unsafe { AssignProcessToJobObject(job, proc_handle) };
            // SAFETY: `proc_handle` is no longer needed once assigned (or failed).
            unsafe {
                let _ = CloseHandle(proc_handle);
            }

            if let Err(err) = assign_res {
                // SAFETY: Close `job` handle on assignment error.
                unsafe {
                    let _ = CloseHandle(job);
                }
                return Err(ExecError::ProcessGuard(format!(
                    "AssignProcessToJobObject: {err}"
                )));
            }

            Ok(Self { job })
        }

        pub(super) fn terminate(&mut self) {
            if !self.job.is_invalid() {
                // SAFETY: `self.job` is a valid Job Object handle owned by this guard.
                unsafe {
                    let _ = TerminateJobObject(self.job, 1);
                    let _ = CloseHandle(self.job);
                }
                self.job = HANDLE::default();
            }
        }
    }

    impl Drop for JobGuard {
        fn drop(&mut self) {
            if !self.job.is_invalid() {
                // SAFETY: `self.job` is owned solely by this `JobGuard` and `KILL_ON_JOB_CLOSE` is set.
                unsafe {
                    let _ = CloseHandle(self.job);
                }
                self.job = HANDLE::default();
            }
        }
    }
}

#[cfg(unix)]
mod unix_impl {
    #![allow(unsafe_code)]

    use crate::error::ExecError;

    pub(super) struct GroupGuard {
        pgid: Option<i32>,
    }

    impl GroupGuard {
        pub(super) fn attach(pid: u32) -> Result<Self, ExecError> {
            let pid_i32 = i32::try_from(pid)
                .map_err(|err| ExecError::ProcessGuard(format!("invalid unix pid {pid}: {err}")))?;
            if pid_i32 <= 0 {
                return Err(ExecError::ProcessGuard(format!(
                    "invalid unix pid {pid_i32}"
                )));
            }
            // SAFETY: `getpgid` is safe to call with a valid PID; fallback to `pid_i32` if querying fails.
            let pgid = unsafe { libc::getpgid(pid_i32) };
            let resolved = if pgid > 0 { pgid } else { pid_i32 };
            Ok(Self {
                pgid: Some(resolved),
            })
        }

        pub(super) fn terminate(&mut self) {
            if let Some(pgid) = self.pgid.take() {
                // SAFETY: Sending SIGTERM then SIGKILL to negative `pgid` signals that process group.
                unsafe {
                    let _ = libc::kill(-pgid, libc::SIGTERM);
                    let _ = libc::kill(-pgid, libc::SIGKILL);
                }
            }
        }
    }

    impl Drop for GroupGuard {
        fn drop(&mut self) {
            self.terminate();
        }
    }
}
