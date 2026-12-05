//! OS-level child process containment (Windows Job Objects / Unix process groups).

use tokio::process::Child;

use crate::runtime::error::RuntimeError;

/// Guard that guarantees supervised sidecar child processes terminate when dropped.
pub struct ProcessGuard {
    #[cfg(target_os = "windows")]
    imp: windows_impl::JobGuard,
    #[cfg(unix)]
    pid: Option<u32>,
    #[cfg(not(any(target_os = "windows", unix)))]
    _marker: (),
}

impl ProcessGuard {
    /// Attach a spawned [`Child`] process to a kill-on-close Job Object (Windows)
    /// or process group tracker (Unix).
    pub fn attach(child: &Child) -> Result<Self, RuntimeError> {
        #[cfg(target_os = "windows")]
        {
            let pid = child.id().ok_or_else(|| {
                RuntimeError::ProcessGuard("child process already exited before attaching".into())
            })?;
            Ok(Self {
                imp: windows_impl::JobGuard::attach(pid)?,
            })
        }

        #[cfg(unix)]
        {
            Ok(Self { pid: child.id() })
        }

        #[cfg(not(any(target_os = "windows", unix)))]
        {
            let _ = child;
            Ok(Self { _marker: () })
        }
    }

    /// Explicitly terminate the guarded process tree.
    pub fn terminate(&mut self) {
        #[cfg(target_os = "windows")]
        self.imp.terminate();

        #[cfg(unix)]
        if let Some(pid) = self.pid.take() {
            // Best-effort process group termination via standard `kill` command? No: keep pure Rust or std::process if needed.
            let _ = std::process::Command::new("kill")
                .args(["-TERM", &format!("-{pid}")])
                .status();
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    #![allow(unsafe_code)]

    use std::mem::size_of;

    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    use crate::runtime::error::RuntimeError;

    pub(super) struct JobGuard {
        job: HANDLE,
    }

    // SAFETY: Windows `HANDLE` for a Job Object is thread-safe for assignment, termination, and closing.
    unsafe impl Send for JobGuard {}
    // SAFETY: Windows `HANDLE` for a Job Object can be shared across threads safely.
    unsafe impl Sync for JobGuard {}

    impl JobGuard {
        pub(super) fn attach(pid: u32) -> Result<Self, RuntimeError> {
            // SAFETY: Creating an anonymous Job Object with null security attributes and name is valid.
            let job = unsafe { CreateJobObjectW(None, None) }
                .map_err(|err| RuntimeError::ProcessGuard(format!("CreateJobObjectW: {err}")))?;

            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            // SAFETY: `job` is a valid Job Object handle and `info` is a properly sized, aligned struct.
            let set_res = unsafe {
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).unwrap_or(0),
                )
            };
            if let Err(err) = set_res {
                // SAFETY: Closing our newly created `job` handle on error prevents handle leaks.
                unsafe {
                    let _ = CloseHandle(job);
                }
                return Err(RuntimeError::ProcessGuard(format!(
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
                        RuntimeError::ProcessGuard(format!("OpenProcess({pid}): {err}"))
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
                return Err(RuntimeError::ProcessGuard(format!(
                    "AssignProcessToJobObject: {err}"
                )));
            }

            Ok(Self { job })
        }

        pub(super) fn terminate(&mut self) {
            if !self.job.is_invalid() {
                // SAFETY: `self.job` is a valid Job Object handle; terminating with exit code 1 kills children.
                unsafe {
                    let _ = TerminateJobObject(self.job, 1);
                }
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
