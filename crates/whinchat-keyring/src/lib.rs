//! The direct system keyring as a [`SecretStore`]: Secret Service through
//! libdbus on Linux and the other Unixes (no Tokio or zbus involved, so a call
//! from a Tokio worker cannot wait on itself), the Keychain on macOS, the
//! Credential Manager on Windows.
//!
//! Used by the interface (which serves the hosts' secret requests with it), the
//! command line, the in-process debug mode and the tests. A backend host never
//! links it.

use std::sync::{Arc, OnceLock};

use keyring_core::{CredentialStore, Entry, Error as KeyringError};
use whinchat_protocol::secrets::{
    MAX_VALUE_BYTES, SERVICE, SecretError, SecretErrorKind, SecretStore, SecretValue, valid_key,
};

/// The platform's credential store, opened on first use.
pub struct DirectStore {
    store: OnceLock<Option<Arc<CredentialStore>>>,
}

impl Default for DirectStore {
    fn default() -> Self {
        Self::new()
    }
}

impl DirectStore {
    #[must_use]
    pub fn new() -> Self {
        Self {
            store: OnceLock::new(),
        }
    }

    /// Installs a store for this process in `whinchat_protocol::secrets`.
    pub fn install() -> Arc<Self> {
        let store = Arc::new(Self::new());
        whinchat_protocol::secrets::install(Some(store.clone()));
        store
    }

    fn open() -> Option<Arc<CredentialStore>> {
        #[cfg(target_os = "macos")]
        let store = apple_native_keyring_store::keychain::Store::new();
        #[cfg(target_os = "windows")]
        let store = windows_native_keyring_store::Store::new();
        #[cfg(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ))]
        let store = dbus_secret_service_keyring_store::Store::new();
        #[cfg(all(any(unix, windows), not(any(target_os = "ios", target_os = "android"))))]
        {
            if let Ok(store) = store {
                let store: Arc<CredentialStore> = store;
                Some(store)
            } else {
                tracing::debug!("the keyring's credential store did not open");
                None
            }
        }
        #[cfg(not(all(any(unix, windows), not(any(target_os = "ios", target_os = "android")))))]
        None
    }

    fn entry(&self, key: &str) -> Result<Entry, SecretError> {
        check_key(key)?;
        let store = self
            .store
            .get_or_init(Self::open)
            .as_ref()
            .ok_or_else(unavailable)?;
        store.build(SERVICE, key, None).map_err(|e| failed(&e))
    }
}

fn check_key(key: &str) -> Result<(), SecretError> {
    if valid_key(key) {
        Ok(())
    } else {
        Err(SecretError::new(
            SecretErrorKind::TooLarge,
            "The secret key is not valid",
        ))
    }
}

fn unavailable() -> SecretError {
    SecretError::new(SecretErrorKind::Unavailable, "There is no system keyring")
}

fn failed(e: &KeyringError) -> SecretError {
    // The error text of the keyring names no value.
    SecretError::new(SecretErrorKind::Failed, e.to_string())
}

impl SecretStore for DirectStore {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretError> {
        match self.entry(key)?.get_password() {
            Ok(v) => Ok(Some(SecretValue::new(v))),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(e) => Err(failed(&e)),
        }
    }

    fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretError> {
        if value.expose().len() > MAX_VALUE_BYTES {
            return Err(SecretError::new(
                SecretErrorKind::TooLarge,
                "The secret is too large",
            ));
        }
        self.entry(key)?
            .set_password(value.expose())
            .map_err(|e| failed(&e))
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(e) => Err(failed(&e)),
        }
    }

    fn available(&self) -> bool {
        self.store.get_or_init(Self::open).is_some()
    }
}
