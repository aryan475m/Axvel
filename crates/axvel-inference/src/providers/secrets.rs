//! OS keychain (`keyring`) and in-memory secret storage for provider API keys.

use std::collections::HashMap;
use std::sync::RwLock;

use crate::providers::error::ProviderError;

const SERVICE_NAME: &str = "axvel";

/// Abstraction over API key storage (OS keychain in production, memory in tests).
pub trait SecretStore: Send + Sync {
    /// Retrieve a secret by logical `key_ref`, returning `Ok(None)` if absent.
    fn get_secret(&self, key_ref: &str) -> Result<Option<String>, ProviderError>;

    /// Persist a secret under `key_ref`.
    fn set_secret(&self, key_ref: &str, value: &str) -> Result<(), ProviderError>;

    /// Delete a stored secret if present.
    fn delete_secret(&self, key_ref: &str) -> Result<(), ProviderError>;
}

/// OS keychain secret store backed by the `keyring` crate.
#[derive(Debug, Default)]
pub struct KeyringSecretStore {
    service: String,
}

impl KeyringSecretStore {
    /// Create a keychain store scoped to the `"axvel"` service namespace.
    #[must_use]
    pub fn new() -> Self {
        Self {
            service: SERVICE_NAME.to_owned(),
        }
    }

    /// Create a keychain store with a custom service namespace.
    #[must_use]
    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }
}

impl SecretStore for KeyringSecretStore {
    fn get_secret(&self, key_ref: &str) -> Result<Option<String>, ProviderError> {
        let entry = keyring::Entry::new(&self.service, key_ref)
            .map_err(|err| ProviderError::Secret(err.to_string()))?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(ProviderError::Secret(err.to_string())),
        }
    }

    fn set_secret(&self, key_ref: &str, value: &str) -> Result<(), ProviderError> {
        let entry = keyring::Entry::new(&self.service, key_ref)
            .map_err(|err| ProviderError::Secret(err.to_string()))?;
        entry
            .set_password(value)
            .map_err(|err| ProviderError::Secret(err.to_string()))
    }

    fn delete_secret(&self, key_ref: &str) -> Result<(), ProviderError> {
        let entry = keyring::Entry::new(&self.service, key_ref)
            .map_err(|err| ProviderError::Secret(err.to_string()))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(ProviderError::Secret(err.to_string())),
        }
    }
}

/// Thread-safe in-memory secret store for tests and ephemeral sessions.
#[derive(Debug, Default)]
pub struct MemorySecretStore {
    entries: RwLock<HashMap<String, String>>,
}

impl MemorySecretStore {
    /// Construct an empty in-memory secret store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecretStore {
    fn get_secret(&self, key_ref: &str) -> Result<Option<String>, ProviderError> {
        let guard = self
            .entries
            .read()
            .map_err(|_| ProviderError::Secret("secret store lock poisoned".into()))?;
        Ok(guard.get(key_ref).cloned())
    }

    fn set_secret(&self, key_ref: &str, value: &str) -> Result<(), ProviderError> {
        let mut guard = self
            .entries
            .write()
            .map_err(|_| ProviderError::Secret("secret store lock poisoned".into()))?;
        guard.insert(key_ref.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete_secret(&self, key_ref: &str) -> Result<(), ProviderError> {
        let mut guard = self
            .entries
            .write()
            .map_err(|_| ProviderError::Secret("secret store lock poisoned".into()))?;
        guard.remove(key_ref);
        Ok(())
    }
}
