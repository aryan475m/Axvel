//! Remote daemon profile storage keeping metadata in JSON and bearer tokens in OS keyring.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axvel_core::AxvelPaths;
use axvel_inference::providers::{KeyringSecretStore, SecretStore};
use axvel_ipc::{AuthToken, validate_ws_url};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use ulid::Ulid;

/// Persisted remote daemon metadata (never stores raw bearer tokens).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDaemonProfile {
    /// Stable profile ID (`rem_<ulid>`).
    pub id: String,
    /// Human-readable label shown in the switcher pill and modal.
    pub name: String,
    /// WebSocket endpoint URL (`ws://...` or `wss://...`).
    pub url: String,
    /// Logical key reference inside [`SecretStore`] (`remote_daemon:<id>`).
    pub token_key_ref: String,
    /// ISO-8601 timestamp of the last successful connection.
    #[serde(default)]
    pub last_connected_at: Option<String>,
}

/// Sanitized remote profile DTO returned to the desktop UI (never includes raw tokens).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDaemonProfileDto {
    /// Stable profile ID.
    pub id: String,
    /// Human-readable label.
    pub name: String,
    /// WebSocket endpoint URL.
    pub url: String,
    /// Whether a bearer token is currently stored in the OS keyring for this profile.
    pub has_token: bool,
    /// ISO-8601 timestamp of the last successful connection.
    pub last_connected_at: Option<String>,
}

/// Input payload for creating or updating a remote daemon profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDaemonProfileUpsert {
    /// Existing profile ID when editing; `None` creates a new profile.
    #[serde(default)]
    pub id: Option<String>,
    /// Human-readable label.
    pub name: String,
    /// WebSocket endpoint URL (`ws://` or `wss://`).
    pub url: String,
    /// Optional bearer token (required on create; if omitted on edit, keeps existing keyring token).
    #[serde(default)]
    pub token: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct RemoteProfilesFile {
    #[serde(default)]
    profiles: Vec<RemoteDaemonProfile>,
}

/// Thread-safe store managing saved remote daemon profiles and OS keyring tokens.
#[derive(Clone)]
pub struct RemoteProfileStore {
    path: PathBuf,
    secrets: Arc<dyn SecretStore>,
    io_lock: Arc<Mutex<()>>,
}

impl RemoteProfileStore {
    /// Construct a store backed by `~/.axvel/remote_daemons.json` and the OS keyring.
    pub fn new_default() -> Result<Self, String> {
        let paths = AxvelPaths::resolve().map_err(|e| e.to_string())?;
        paths.ensure_dirs().map_err(|e| e.to_string())?;
        Ok(Self {
            path: paths.root().join("remote_daemons.json"),
            secrets: Arc::new(KeyringSecretStore::new()),
            io_lock: Arc::new(Mutex::new(())),
        })
    }

    /// Construct a store with an explicit file path and [`SecretStore`] (for tests).
    #[must_use]
    pub fn with_path_and_secrets(path: PathBuf, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            path,
            secrets,
            io_lock: Arc::new(Mutex::new(())),
        }
    }

    /// List all saved remote profiles without ever exposing raw bearer tokens.
    pub fn list(&self) -> Result<Vec<RemoteDaemonProfileDto>, String> {
        let _guard = self
            .io_lock
            .lock()
            .map_err(|_| "remote profile store lock poisoned".to_owned())?;
        let file = self.read_file_locked()?;
        let mut out = Vec::with_capacity(file.profiles.len());
        for p in file.profiles {
            let has_token = self
                .secrets
                .get_secret(&p.token_key_ref)
                .map_err(|e| format!("failed checking keyring token for '{}': {e}", p.name))?
                .is_some_and(|s| !s.trim().is_empty());
            out.push(RemoteDaemonProfileDto {
                id: p.id,
                name: p.name,
                url: p.url,
                has_token,
                last_connected_at: p.last_connected_at,
            });
        }
        Ok(out)
    }

    /// Create or update a remote profile, persisting its bearer token exclusively in [`SecretStore`].
    pub fn upsert(
        &self,
        input: RemoteDaemonProfileUpsert,
    ) -> Result<RemoteDaemonProfileDto, String> {
        let name = input.name.trim().to_owned();
        if name.is_empty() {
            return Err("profile name cannot be empty".to_owned());
        }
        let parsed_url = validate_ws_url(&input.url).map_err(|e| e.to_string())?;
        let normalized_url = parsed_url.as_str().trim_end_matches('/').to_owned();

        let _guard = self
            .io_lock
            .lock()
            .map_err(|_| "remote profile store lock poisoned".to_owned())?;
        let mut file = self.read_file_locked()?;

        let token_opt = input
            .token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let existing_idx = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|id| file.profiles.iter().position(|p| p.id == id));

        let saved = if let Some(idx) = existing_idx {
            let entry = &mut file.profiles[idx];
            entry.name = name;
            entry.url = normalized_url;
            if let Some(ref secret) = token_opt {
                self.secrets
                    .set_secret(&entry.token_key_ref, secret)
                    .map_err(|e| format!("failed saving token in OS keyring: {e}"))?;
            }
            entry.clone()
        } else {
            let secret = token_opt
                .ok_or_else(|| "bearer token is required for a new remote profile".to_owned())?;
            let id = format!("rem_{}", Ulid::generate());
            let token_key_ref = format!("remote_daemon:{id}");
            self.secrets
                .set_secret(&token_key_ref, &secret)
                .map_err(|e| format!("failed saving token in OS keyring: {e}"))?;
            let profile = RemoteDaemonProfile {
                id,
                name,
                url: normalized_url,
                token_key_ref,
                last_connected_at: None,
            };
            file.profiles.push(profile.clone());
            profile
        };

        self.write_file_locked(&file)?;

        let has_token = self
            .secrets
            .get_secret(&saved.token_key_ref)
            .map_err(|e| format!("failed verifying keyring token: {e}"))?
            .is_some_and(|s| !s.trim().is_empty());

        Ok(RemoteDaemonProfileDto {
            id: saved.id,
            name: saved.name,
            url: saved.url,
            has_token,
            last_connected_at: saved.last_connected_at,
        })
    }

    /// Delete a saved remote profile and remove its bearer token from the OS keyring.
    pub fn delete(&self, id: &str) -> Result<bool, String> {
        let _guard = self
            .io_lock
            .lock()
            .map_err(|_| "remote profile store lock poisoned".to_owned())?;
        let mut file = self.read_file_locked()?;
        let Some(pos) = file.profiles.iter().position(|p| p.id == id) else {
            return Ok(false);
        };
        let removed = file.profiles.remove(pos);
        self.write_file_locked(&file)?;
        if let Err(err) = self.secrets.delete_secret(&removed.token_key_ref) {
            tracing::warn!(
                profile_id = %removed.id,
                "failed deleting remote daemon token from keyring: {err}"
            );
        }
        Ok(true)
    }

    /// Load a profile and its [`AuthToken`] from the OS keyring for connecting.
    pub fn load_for_connect(&self, id: &str) -> Result<(RemoteDaemonProfile, AuthToken), String> {
        let _guard = self
            .io_lock
            .lock()
            .map_err(|_| "remote profile store lock poisoned".to_owned())?;
        let file = self.read_file_locked()?;
        let profile = file
            .profiles
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| format!("remote daemon profile '{id}' not found"))?;
        let raw_token = self
            .secrets
            .get_secret(&profile.token_key_ref)
            .map_err(|e| format!("failed reading token from OS keyring: {e}"))?
            .ok_or_else(|| {
                format!(
                    "no bearer token found in OS keyring for remote profile '{}'",
                    profile.name
                )
            })?;
        let token = AuthToken::from_raw(raw_token).map_err(|e| e.to_string())?;
        Ok((profile, token))
    }

    /// Update `last_connected_at` for `id` after a successful remote connection.
    pub fn touch_last_connected(&self, id: &str) -> Result<(), String> {
        let _guard = self
            .io_lock
            .lock()
            .map_err(|_| "remote profile store lock poisoned".to_owned())?;
        let mut file = self.read_file_locked()?;
        if let Some(entry) = file.profiles.iter_mut().find(|p| p.id == id) {
            entry.last_connected_at = Some(Utc::now().to_rfc3339());
            self.write_file_locked(&file)?;
        }
        Ok(())
    }

    fn read_file_locked(&self) -> Result<RemoteProfilesFile, String> {
        if !self.path.exists() {
            return Ok(RemoteProfilesFile::default());
        }
        let raw = fs::read_to_string(&self.path).map_err(|e| {
            format!(
                "failed reading remote profiles '{}': {e}",
                self.path.display()
            )
        })?;
        if raw.trim().is_empty() {
            return Ok(RemoteProfilesFile::default());
        }
        serde_json::from_str(&raw).map_err(|e| {
            format!(
                "failed parsing remote profiles '{}': {e}",
                self.path.display()
            )
        })
    }

    fn write_file_locked(&self, file: &RemoteProfilesFile) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed creating '{}': {e}", parent.display()))?;
        }
        let payload = serde_json::to_string_pretty(file)
            .map_err(|e| format!("failed serializing remote profiles: {e}"))?;
        fs::write(&self.path, payload).map_err(|e| {
            format!(
                "failed writing remote profiles '{}': {e}",
                self.path.display()
            )
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axvel_inference::providers::MemorySecretStore;

    #[test]
    fn list_never_exposes_raw_bearer_tokens_and_delete_clears_secret() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("remote_daemons.json");
        let secrets = Arc::new(MemorySecretStore::new());
        let store = RemoteProfileStore::with_path_and_secrets(path.clone(), secrets.clone());

        let secret_token = "super-secret-bearer-token-9876543210";
        let saved = store
            .upsert(RemoteDaemonProfileUpsert {
                id: None,
                name: "GPU Box".to_owned(),
                url: "ws://127.0.0.1:7744/".to_owned(),
                token: Some(secret_token.to_owned()),
            })
            .expect("upsert remote profile");

        assert!(saved.has_token);
        assert_eq!(saved.url, "ws://127.0.0.1:7744");

        // Verify disk metadata never contains raw bearer token.
        let on_disk = fs::read_to_string(&path).expect("read json");
        assert!(!on_disk.contains(secret_token));

        // Verify list DTO never contains raw bearer token.
        let listed = store.list().expect("list profiles");
        assert_eq!(listed.len(), 1);
        assert!(listed[0].has_token);
        let serialized = serde_json::to_string(&listed).expect("serialize listed DTO");
        assert!(!serialized.contains(secret_token));

        // Verify load_for_connect retrieves the exact token from SecretStore.
        let (loaded, tok) = store.load_for_connect(&saved.id).expect("load_for_connect");
        assert_eq!(loaded.name, "GPU Box");
        assert_eq!(tok.as_str(), secret_token);

        // Verify delete removes both profile metadata and keyring secret.
        assert!(store.delete(&saved.id).expect("delete profile"));
        assert!(store.list().expect("list after delete").is_empty());
        assert_eq!(
            secrets
                .get_secret(&loaded.token_key_ref)
                .expect("read secret"),
            None
        );
    }

    #[test]
    fn upsert_rejects_non_websocket_urls() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let store = RemoteProfileStore::with_path_and_secrets(
            tmp.path().join("remote_daemons.json"),
            Arc::new(MemorySecretStore::new()),
        );

        let err = store
            .upsert(RemoteDaemonProfileUpsert {
                id: None,
                name: "Bad".to_owned(),
                url: "http://127.0.0.1:7744".to_owned(),
                token: Some("tok".to_owned()),
            })
            .expect_err("http:// should be rejected");
        assert!(err.contains("ws://"));
    }
}
