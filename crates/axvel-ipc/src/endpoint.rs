//! Cross-platform local socket endpoint resolution (Named Pipes on Windows, UDS on Unix).

use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

use interprocess::local_socket::Name;

use crate::error::IpcError;

/// Platform-agnostic local IPC endpoint descriptor.
#[derive(Debug, Clone)]
pub struct IpcEndpoint {
    display: String,
    #[cfg(unix)]
    socket_path: PathBuf,
    #[cfg(windows)]
    pipe_name: String,
}

impl IpcEndpoint {
    /// Build an endpoint scoped to a runtime directory and logical instance name.
    ///
    /// - On Unix: `<runtime_dir>/<name>.sock`
    /// - On Windows: Named Pipe `axvel-<name>` (`\\.\pipe\axvel-<name>`)
    #[must_use]
    pub fn from_runtime_dir(runtime_dir: &Path, name: &str) -> Self {
        let sanitized: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();

        #[cfg(unix)]
        {
            let socket_path = runtime_dir.join(format!("{sanitized}.sock"));
            let display = socket_path.display().to_string();
            Self {
                display,
                socket_path,
            }
        }

        #[cfg(windows)]
        {
            let _ = runtime_dir;
            let pipe_name = format!("axvel-{sanitized}");
            let display = format!(r"\\.\pipe\{pipe_name}");
            Self { display, pipe_name }
        }
    }

    /// Return the human-readable endpoint address (pipe path or socket file path).
    #[must_use]
    pub fn display_name(&self) -> &str {
        &self.display
    }

    /// Optional filesystem socket path (Unix only).
    #[must_use]
    pub fn socket_path(&self) -> Option<&Path> {
        #[cfg(unix)]
        {
            Some(&self.socket_path)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// Prepare parent directories / remove stale socket files prior to binding.
    pub(crate) fn prepare_for_bind(&self) -> Result<(), IpcError> {
        #[cfg(unix)]
        {
            if let Some(parent) = self.socket_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if self.socket_path.exists() {
                std::fs::remove_file(&self.socket_path)?;
            }
        }
        Ok(())
    }

    /// Apply restrictive permissions (`0600` on Unix) after binding.
    pub(crate) fn restrict_permissions(&self) -> Result<(), IpcError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(&self.socket_path, perms)?;
        }
        Ok(())
    }

    /// Convert to an `interprocess` local socket `Name`.
    pub(crate) fn to_socket_name(&self) -> Result<Name<'_>, IpcError> {
        #[cfg(unix)]
        {
            use interprocess::local_socket::{GenericFilePath, ToFsName};
            self.socket_path
                .as_os_str()
                .to_fs_name::<GenericFilePath>()
                .map_err(|err| IpcError::InvalidEndpoint {
                    endpoint: self.display.clone(),
                    reason: err.to_string(),
                })
        }

        #[cfg(windows)]
        {
            use interprocess::local_socket::{GenericNamespaced, ToNsName};
            self.pipe_name
                .as_str()
                .to_ns_name::<GenericNamespaced>()
                .map_err(|err| IpcError::InvalidEndpoint {
                    endpoint: self.display.clone(),
                    reason: err.to_string(),
                })
        }
    }
}
