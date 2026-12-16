//! OS-native secret storage backed by `keyring 4.2.0` (never plaintext JSON).

use std::collections::BTreeMap;
use std::sync::Mutex;

use keyring::Entry;

use crate::StorageError;

const KEYRING_SERVICE: &str = "arccode";

/// Abstraction over secret persistence (OS Keyring in production, in-memory in tests).
pub trait SecretStore: Send + Sync {
    /// Stores `value` under logical secret `key`.
    fn set_secret(&self, key: &str, value: &str) -> Result<(), StorageError>;

    /// Retrieves the stored secret for `key`, returning `None` if absent.
    fn get_secret(&self, key: &str) -> Result<Option<String>, StorageError>;

    /// Deletes the secret for `key` if it exists.
    fn delete_secret(&self, key: &str) -> Result<(), StorageError>;
}

/// Production secret store backed by Windows Credential Manager / macOS Keychain / Linux Secret Service.
#[derive(Debug, Default)]
pub struct OsKeyringStore;

impl SecretStore for OsKeyringStore {
    fn set_secret(&self, key: &str, value: &str) -> Result<(), StorageError> {
        let entry =
            Entry::new(KEYRING_SERVICE, key).map_err(|e| StorageError::Keyring(e.to_string()))?;
        entry
            .set_password(value)
            .map_err(|e| StorageError::Keyring(e.to_string()))
    }

    fn get_secret(&self, key: &str) -> Result<Option<String>, StorageError> {
        let entry =
            Entry::new(KEYRING_SERVICE, key).map_err(|e| StorageError::Keyring(e.to_string()))?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(StorageError::Keyring(err.to_string())),
        }
    }

    fn delete_secret(&self, key: &str) -> Result<(), StorageError> {
        let entry =
            Entry::new(KEYRING_SERVICE, key).map_err(|e| StorageError::Keyring(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(StorageError::Keyring(err.to_string())),
        }
    }
}

/// Deterministic in-memory secret store for tests (zero OS keychain side effects).
#[derive(Debug, Default)]
pub struct InMemorySecretStore {
    entries: Mutex<BTreeMap<String, String>>,
}

impl SecretStore for InMemorySecretStore {
    fn set_secret(&self, key: &str, value: &str) -> Result<(), StorageError> {
        let mut guard = self
            .entries
            .lock()
            .map_err(|e| StorageError::Keyring(format!("lock poisoned: {e}")))?;
        guard.insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn get_secret(&self, key: &str) -> Result<Option<String>, StorageError> {
        let guard = self
            .entries
            .lock()
            .map_err(|e| StorageError::Keyring(format!("lock poisoned: {e}")))?;
        Ok(guard.get(key).cloned())
    }

    fn delete_secret(&self, key: &str) -> Result<(), StorageError> {
        let mut guard = self
            .entries
            .lock()
            .map_err(|e| StorageError::Keyring(format!("lock poisoned: {e}")))?;
        guard.remove(key);
        Ok(())
    }
}
