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

#[cfg(any(target_os = "linux", test))]
mod linux_proc {
    use std::collections::{HashMap, HashSet, VecDeque};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct ProcStat {
        pub(super) pid: i32,
        pub(super) state: char,
        pub(super) ppid: i32,
        pub(super) pgrp: i32,
        pub(super) sid: i32,
    }

    /// Parse `/proc/<pid>/stat` using the last `')'` so process names containing
    /// spaces or parentheses do not shift subsequent fields.
    pub(super) fn parse_proc_stat(pid: i32, raw: &str) -> Option<ProcStat> {
        let rparen = raw.rfind(')')?;
        let rest = raw.get(rparen + 1..)?.trim_start();
        let mut fields = rest.split_ascii_whitespace();
        let state = fields.next()?.chars().next()?;
        let ppid = fields.next()?.parse::<i32>().ok()?;
        let pgrp = fields.next()?.parse::<i32>().ok()?;
        let sid = fields.next()?.parse::<i32>().ok()?;
        Some(ProcStat {
            pid,
            state,
            ppid,
            pgrp,
            sid,
        })
    }

    pub(super) fn is_stat_alive(state: char) -> bool {
        !matches!(state, 'Z' | 'X' | 'x')
    }

    pub(super) fn collect_tree_and_session_targets(
        procs: &[ProcStat],
        root_pid: i32,
        root_pgid: i32,
        self_pid: i32,
        self_pgid: i32,
    ) -> (Vec<i32>, Vec<i32>) {
        let mut children_by_ppid: HashMap<i32, Vec<i32>> = HashMap::new();
        let mut by_pid: HashMap<i32, ProcStat> = HashMap::with_capacity(procs.len());
        let mut queue = VecDeque::new();
        let mut visited = HashSet::new();

        for &proc_stat in procs {
            if proc_stat.pid <= 1 || proc_stat.pid == self_pid {
                continue;
            }
            children_by_ppid
                .entry(proc_stat.ppid)
                .or_default()
                .push(proc_stat.pid);
            by_pid.insert(proc_stat.pid, proc_stat);

            let same_session_or_group = proc_stat.sid == root_pid
                || proc_stat.pgrp == root_pid
                || (root_pgid > 1 && root_pgid != self_pgid && proc_stat.pgrp == root_pgid);
            if same_session_or_group && visited.insert(proc_stat.pid) {
                queue.push_back(proc_stat.pid);
            }
        }

        if root_pid > 1 && root_pid != self_pid && visited.insert(root_pid) {
            queue.push_back(root_pid);
        }

        while let Some(curr) = queue.pop_front() {
            if let Some(children) = children_by_ppid.get(&curr) {
                for &child in children {
                    if visited.insert(child) {
                        queue.push_back(child);
                    }
                }
            }
        }

        let mut pids = Vec::new();
        let mut pgrps_set = HashSet::new();
        for pid in visited {
            if pid <= 1 || pid == self_pid || pid == root_pid {
                continue;
            }
            if let Some(proc_stat) = by_pid.get(&pid)
                && is_stat_alive(proc_stat.state)
            {
                pids.push(pid);
                if proc_stat.pgrp > 1
                    && proc_stat.pgrp != self_pgid
                    && proc_stat.pgrp != root_pgid
                    && proc_stat.pgrp != root_pid
                {
                    pgrps_set.insert(proc_stat.pgrp);
                }
            }
        }

        pids.sort_unstable();
        let mut pgrps: Vec<i32> = pgrps_set.into_iter().collect();
        pgrps.sort_unstable();
        (pids, pgrps)
    }

    pub(super) fn collect_session_and_pgrp_targets(
        procs: &[ProcStat],
        root_pid: i32,
        root_pgid: i32,
        self_pid: i32,
        self_pgid: i32,
    ) -> (Vec<i32>, Vec<i32>) {
        let mut pids = Vec::new();
        let mut pgrps_set = HashSet::new();

        for &proc_stat in procs {
            if proc_stat.pid <= 1 || proc_stat.pid == self_pid || proc_stat.pid == root_pid {
                continue;
            }
            if !is_stat_alive(proc_stat.state) {
                continue;
            }
            let matches = proc_stat.sid == root_pid
                || proc_stat.pgrp == root_pid
                || proc_stat.ppid == root_pid
                || (root_pgid > 1 && root_pgid != self_pgid && proc_stat.pgrp == root_pgid);
            if matches {
                pids.push(proc_stat.pid);
                if proc_stat.pgrp > 1
                    && proc_stat.pgrp != self_pgid
                    && proc_stat.pgrp != root_pgid
                    && proc_stat.pgrp != root_pid
                {
                    pgrps_set.insert(proc_stat.pgrp);
                }
            }
        }

        pids.sort_unstable();
        let mut pgrps: Vec<i32> = pgrps_set.into_iter().collect();
        pgrps.sort_unstable();
        (pids, pgrps)
    }
}

#[cfg(test)]
pub(crate) fn proc_stat_is_alive(raw: &str) -> bool {
    linux_proc::parse_proc_stat(0, raw).is_some_and(|s| linux_proc::is_stat_alive(s.state))
}

#[cfg(unix)]
mod unix_impl {
    #![allow(unsafe_code)]

    use crate::error::ExecError;

    pub(super) struct GroupGuard {
        child_pid: Option<i32>,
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
            // SAFETY: `getpgid` and `getpgrp` are safe to call with a validated positive PID.
            let (pgid, self_pgid) = unsafe { (libc::getpgid(pid_i32), libc::getpgrp()) };
            let resolved = if pgid > 1 && pgid != self_pgid {
                pgid
            } else {
                pid_i32
            };
            Ok(Self {
                child_pid: Some(pid_i32),
                pgid: Some(resolved),
            })
        }

        pub(super) fn terminate(&mut self) {
            let Some(child_pid) = self.child_pid.take() else {
                return;
            };
            let pgid = self.pgid.take().unwrap_or(child_pid);
            let self_pid = i32::try_from(std::process::id()).unwrap_or(0);
            // SAFETY: `getpgrp` has no preconditions and returns the caller's process group ID.
            let self_pgid = unsafe { libc::getpgrp() };

            #[cfg(target_os = "linux")]
            {
                let procs = read_linux_proc_table();
                let (pids, pgrps) = super::linux_proc::collect_tree_and_session_targets(
                    &procs, child_pid, pgid, self_pid, self_pgid,
                );
                signal_targets(
                    &pids,
                    &pgrps,
                    child_pid,
                    pgid,
                    self_pid,
                    self_pgid,
                    libc::SIGTERM,
                    true,
                );
                signal_targets(
                    &pids,
                    &pgrps,
                    child_pid,
                    pgid,
                    self_pid,
                    self_pgid,
                    libc::SIGKILL,
                    true,
                );

                // Brief second `/proc` sweep catches grandchildren spawned right as the shell exited.
                std::thread::sleep(std::time::Duration::from_millis(15));
                let remaining_procs = read_linux_proc_table();
                let (rem_pids, rem_pgrps) = super::linux_proc::collect_session_and_pgrp_targets(
                    &remaining_procs,
                    child_pid,
                    pgid,
                    self_pid,
                    self_pgid,
                );
                if !rem_pids.is_empty() || !rem_pgrps.is_empty() {
                    signal_targets(
                        &rem_pids,
                        &rem_pgrps,
                        child_pid,
                        pgid,
                        self_pid,
                        self_pgid,
                        libc::SIGKILL,
                        false,
                    );
                }
            }

            #[cfg(not(target_os = "linux"))]
            {
                signal_targets(
                    &[],
                    &[],
                    child_pid,
                    pgid,
                    self_pid,
                    self_pgid,
                    libc::SIGTERM,
                    true,
                );
                signal_targets(
                    &[],
                    &[],
                    child_pid,
                    pgid,
                    self_pid,
                    self_pgid,
                    libc::SIGKILL,
                    true,
                );
            }
        }
    }

    impl Drop for GroupGuard {
        fn drop(&mut self) {
            self.terminate();
        }
    }

    #[cfg(target_os = "linux")]
    fn read_linux_proc_table() -> Vec<super::linux_proc::ProcStat> {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        let mut procs = Vec::new();
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(pid) = name.parse::<i32>() else {
                continue;
            };
            if pid <= 1 {
                continue;
            }
            let stat_path = entry.path().join("stat");
            if let Ok(raw) = std::fs::read_to_string(stat_path)
                && let Some(stat) = super::linux_proc::parse_proc_stat(pid, &raw)
            {
                procs.push(stat);
            }
        }
        procs
    }

    #[allow(clippy::too_many_arguments)]
    fn signal_targets(
        pids: &[i32],
        pgrps: &[i32],
        child_pid: i32,
        pgid: i32,
        self_pid: i32,
        self_pgid: i32,
        sig: libc::c_int,
        include_root: bool,
    ) {
        let send_pgrp = |target_pgrp: i32| {
            if target_pgrp > 1 && target_pgrp != self_pgid {
                // SAFETY: `target_pgrp` is validated `> 1` and distinct from our own process group.
                unsafe {
                    let _ = libc::kill(-target_pgrp, sig);
                }
            }
        };
        let send_pid = |target_pid: i32| {
            if target_pid > 1 && target_pid != self_pid {
                // SAFETY: `target_pid` is validated `> 1` and distinct from our own PID.
                unsafe {
                    let _ = libc::kill(target_pid, sig);
                }
            }
        };

        if include_root {
            send_pgrp(pgid);
            if child_pid != pgid {
                send_pgrp(child_pid);
            }
        }
        for &target_pgrp in pgrps {
            send_pgrp(target_pgrp);
        }
        for &pid in pids {
            send_pid(pid);
        }
        if include_root {
            send_pid(child_pid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::linux_proc::{
        ProcStat, collect_session_and_pgrp_targets, collect_tree_and_session_targets,
        parse_proc_stat,
    };
    use super::proc_stat_is_alive;

    #[test]
    fn parse_proc_stat_handles_spaces_and_parens_in_comm() {
        let line = "24036 (my (weird) proc name) S 24000 24036 24000 0 -1 4194304 10 0 0 0 0 0 0 0 20 0 1 0 123 0 0";
        let parsed = parse_proc_stat(24036, line).expect("parse stat");
        assert_eq!(
            parsed,
            ProcStat {
                pid: 24036,
                state: 'S',
                ppid: 24000,
                pgrp: 24036,
                sid: 24000,
            }
        );
        assert!(proc_stat_is_alive(line));

        let zombie = "24036 (sleep) Z 24000 24036 24000 0 -1 4194304";
        assert!(!proc_stat_is_alive(zombie));

        let dead_upper = "24036 (sleep) X 1 24036 24000";
        assert!(!proc_stat_is_alive(dead_upper));

        let dead_lower = "24036 (sleep) x 1 24036 24000";
        assert!(!proc_stat_is_alive(dead_lower));
    }

    #[test]
    fn collect_tree_and_session_targets_finds_descendants_and_session_peers() {
        let procs = vec![
            ProcStat {
                pid: 1,
                state: 'S',
                ppid: 0,
                pgrp: 1,
                sid: 1,
            },
            // Test runner (self)
            ProcStat {
                pid: 500,
                state: 'R',
                ppid: 1,
                pgrp: 500,
                sid: 500,
            },
            // Unrelated process
            ProcStat {
                pid: 999,
                state: 'S',
                ppid: 1,
                pgrp: 999,
                sid: 999,
            },
            // PTY shell root
            ProcStat {
                pid: 1000,
                state: 'S',
                ppid: 500,
                pgrp: 1000,
                sid: 1000,
            },
            // Background job in its own process group, same session
            ProcStat {
                pid: 1001,
                state: 'S',
                ppid: 1000,
                pgrp: 1001,
                sid: 1000,
            },
            // Grandchild that called setsid() (new sid, still child of 1001)
            ProcStat {
                pid: 1002,
                state: 'S',
                ppid: 1001,
                pgrp: 1002,
                sid: 1002,
            },
            // Great-grandchild under 1002
            ProcStat {
                pid: 1003,
                state: 'S',
                ppid: 1002,
                pgrp: 1003,
                sid: 1002,
            },
            // Orphaned peer reparented to PID 1, still in PTY session
            ProcStat {
                pid: 1004,
                state: 'S',
                ppid: 1,
                pgrp: 1004,
                sid: 1000,
            },
            // Zombie grandchild should not be targeted
            ProcStat {
                pid: 1005,
                state: 'Z',
                ppid: 1000,
                pgrp: 1005,
                sid: 1000,
            },
        ];

        let (pids, pgrps) = collect_tree_and_session_targets(&procs, 1000, 1000, 500, 500);
        assert_eq!(pids, vec![1001, 1002, 1003, 1004]);
        assert_eq!(pgrps, vec![1001, 1002, 1003, 1004]);

        let (rem_pids, rem_pgrps) = collect_session_and_pgrp_targets(&procs, 1000, 1000, 500, 500);
        assert_eq!(rem_pids, vec![1001, 1004]);
        assert_eq!(rem_pgrps, vec![1001, 1004]);
    }
}
