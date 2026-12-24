//! The direct system keyring as a [`SecretStore`]: Secret Service through
//! libdbus on Linux and the other Unixes (no Tokio or zbus involved, so a call
//! from a Tokio worker cannot wait on itself), the Keychain on macOS, the
//! Credential Manager on Windows.
//!
//! Used by the interface (which serves the hosts' secret requests with it), the
//! command line, the in-process debug mode and the tests. A backend host never
//! links it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use keyring_core::{CredentialStore, Entry, Error as KeyringError};
use whinchat_protocol::secrets::{
    MAX_VALUE_BYTES, SERVICE, SecretError, SecretErrorKind, SecretStore, SecretValue, valid_key,
};

/// How long a keyring that did not open is left alone before the next try.
pub const OPEN_RETRY: Duration = Duration::from_secs(60);

/// Keeps what opened; a failed open is tried again after a pause. A keyring
/// that starts after Whinchat (`KeePassXC`, a late login keyring) or a D-Bus
/// timeout must not leave the whole run without it.
pub struct Reopen<T> {
    retry: Duration,
    state: Mutex<(Option<T>, Option<Instant>)>,
}

impl<T: Clone> Reopen<T> {
    #[must_use]
    pub const fn new(retry: Duration) -> Self {
        Self {
            retry,
            state: Mutex::new((None, None)),
        }
    }

    /// The opened value, or `open`'s answer when nothing opened yet and the
    /// last failed try is older than the pause.
    pub fn get(&self, open: impl FnOnce() -> Option<T>) -> Option<T> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(v) = &state.0 {
            return Some(v.clone());
        }
        if state.1.is_some_and(|failed| failed.elapsed() < self.retry) {
            return None;
        }
        state.0 = open();
        state.1 = state.0.is_none().then(Instant::now);
        state.0.clone()
    }
}

/// The platform's credential store, opened on first use.
pub struct DirectStore {
    store: Reopen<Arc<CredentialStore>>,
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
            store: Reopen::new(OPEN_RETRY),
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
        let store = self.store.get(Self::open).ok_or_else(unavailable)?;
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
        self.store.get(Self::open).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_open_is_tried_again_after_the_pause_and_a_success_is_kept() {
        let calls = std::cell::Cell::new(0);
        let open = |ok: bool| {
            calls.set(calls.get() + 1);
            ok.then_some(7)
        };
        let now = Reopen::new(Duration::ZERO);
        assert_eq!(now.get(|| open(false)), None);
        assert_eq!(now.get(|| open(true)), Some(7));
        assert_eq!(now.get(|| open(false)), Some(7));
        assert_eq!(calls.get(), 2);

        let later = Reopen::new(Duration::from_secs(3600));
        assert_eq!(later.get(|| open(false)), None);
        assert_eq!(later.get(|| open(true)), None, "within the pause");
        assert_eq!(calls.get(), 3);
    }
}
