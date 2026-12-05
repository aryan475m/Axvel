//! Shared-secret bearer token management for local IPC authentication.

use std::fs;
use std::path::Path;

use rand::Rng;

use crate::error::IpcError;

const TOKEN_BYTES: usize = 32;

/// Hex-encoded 256-bit local IPC authentication token.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthToken(String);

impl AuthToken {
    /// Generate a fresh random 256-bit token.
    #[must_use]
    pub fn generate() -> Self {
        let mut bytes = [0_u8; TOKEN_BYTES];
        rand::rng().fill_bytes(&mut bytes);
        let mut hex = String::with_capacity(TOKEN_BYTES * 2);
        for byte in bytes {
            hex.push_str(&format!("{byte:02x}"));
        }
        Self(hex)
    }

    /// Construct a token from an existing string (trimming trailing newlines/spaces).
    pub fn from_raw(raw: impl Into<String>) -> Result<Self, IpcError> {
        let trimmed = raw.into().trim().to_owned();
        if trimmed.is_empty() {
            return Err(IpcError::AuthFailed("auth token cannot be empty".into()));
        }
        Ok(Self(trimmed))
    }

    /// Borrow the raw token string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Constant-time string comparison against a candidate token.
    #[must_use]
    pub fn verify(&self, candidate: &str) -> bool {
        let a = self.0.as_bytes();
        let b = candidate.as_bytes();
        let max_len = a.len().max(b.len());
        let mut diff: u8 = u8::from(a.len() != b.len());
        for i in 0..max_len {
            let ca = a.get(i).copied().unwrap_or(0);
            let cb = b.get(i).copied().unwrap_or(0);
            diff |= ca ^ cb;
        }
        diff == 0
    }
}

impl std::fmt::Debug for AuthToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AuthToken([REDACTED])")
    }
}

/// Read an existing auth token from `path`, or generate and persist one if absent.
pub fn load_or_create_token(path: &Path) -> Result<AuthToken, IpcError> {
    if path.exists() {
        return read_token(path);
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let token = AuthToken::generate();
    write_secret_file(path, token.as_str())?;
    Ok(token)
}

/// Read an existing auth token from `path`.
pub fn read_token(path: &Path) -> Result<AuthToken, IpcError> {
    let raw = fs::read_to_string(path).map_err(|err| {
        IpcError::AuthFailed(format!(
            "failed to read auth token '{}': {err}",
            path.display()
        ))
    })?;
    AuthToken::from_raw(raw)
}

fn write_secret_file(path: &Path, contents: &str) -> Result<(), IpcError> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        Ok(())
    }

    #[cfg(not(unix))]
    {
        fs::write(path, contents)?;
        Ok(())
    }
}
