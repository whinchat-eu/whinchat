// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where the sign-in lives: the system keyring, nowhere else (service
//! `whinchat`, account `matrix:<profile>`). What is kept is the access token
//! and device id of the session and the passphrase of the SDK's encrypted
//! store, never the password. When there is no keyring, it stays in this
//! process's memory and the person signs in again at the next start.

use std::fmt;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

const KEYRING_SERVICE: &str = "whinchat";

/// A secret string that never prints.
#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// What is kept in the store for one profile.
#[derive(Clone, Serialize, Deserialize)]
pub struct Stored {
    /// The homeserver this session belongs to; the token is sent nowhere else.
    pub server: String,
    /// The account's Matrix id, for example `@alice:example.org`.
    pub user: String,
    pub display_name: String,
    /// `true` for a work account.
    pub work: bool,
    /// The SDK's session (access token, refresh token, device id) as JSON.
    pub session: Secret,
    /// The passphrase of the SDK's encrypted sqlite store.
    pub passphrase: Secret,
}

impl fmt::Debug for Stored {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stored").finish_non_exhaustive()
    }
}

/// Where a profile's [`Stored`] is kept as one JSON string.
pub trait SecretStore: Send + Sync {
    fn get(&self) -> Result<Option<String>, String>;
    fn set(&self, json: &str) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
    /// Whether this is the system keyring (not the fallback in memory).
    fn is_keyring(&self) -> bool;
}

/// The process's memory: the fallback without a keyring, and the tests'.
#[derive(Default)]
pub struct MemoryStore(Mutex<Option<String>>);

impl SecretStore for MemoryStore {
    fn get(&self) -> Result<Option<String>, String> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }
    fn set(&self, json: &str) -> Result<(), String> {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(json.to_string());
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        Ok(())
    }
    fn is_keyring(&self) -> bool {
        false
    }
}

struct KeyringStore(keyring_core::Entry);

impl SecretStore for KeyringStore {
    fn get(&self) -> Result<Option<String>, String> {
        match self.0.get_password() {
            Ok(j) => Ok(Some(j)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn set(&self, json: &str) -> Result<(), String> {
        self.0.set_password(json).map_err(|e| e.to_string())
    }
    fn delete(&self) -> Result<(), String> {
        match self.0.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
    fn is_keyring(&self) -> bool {
        true
    }
}

/// The keyring entry of `profile`, or a memory store when the platform has
/// no usable keyring.
pub fn open(profile: &str) -> Box<dyn SecretStore> {
    if init_keyring_store()
        && let Ok(entry) = keyring_core::Entry::new(KEYRING_SERVICE, &format!("matrix:{profile}"))
    {
        return Box::new(KeyringStore(entry));
    }
    Box::new(MemoryStore::default())
}

/// Sets keyring-core's default credential store for the platform, once
/// (the same stores as whinchat-backend-corp: Secret Service through libdbus
/// on Linux, the Keychain on macOS, the Credential Manager on Windows).
fn init_keyring_store() -> bool {
    static STORE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *STORE.get_or_init(|| {
        // Another backend of this process may have set one already.
        if keyring_core::get_default_store().is_some() {
            return true;
        }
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
        if let Ok(store) = store {
            keyring_core::set_default_store(store);
            true
        } else {
            false
        }
        #[cfg(not(all(any(unix, windows), not(any(target_os = "ios", target_os = "android")))))]
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_do_not_print() {
        let s = Stored {
            server: "https://matrix.example.invalid".into(),
            user: "@alice:example.invalid".into(),
            display_name: "Alice".into(),
            work: false,
            session: Secret::new("syt_token_value"),
            passphrase: Secret::new("store-passphrase"),
        };
        for text in [format!("{s:?}"), format!("{:?}", s.session)] {
            assert!(
                !text.contains("syt_token") && !text.contains("alice"),
                "{text}"
            );
        }
        assert!(!format!("{:?}", s.passphrase).contains("passphrase"));
    }

    #[test]
    fn memory_store_round_trips() {
        let m = MemoryStore::default();
        assert_eq!(m.get().unwrap(), None);
        m.set("x").unwrap();
        assert_eq!(m.get().unwrap().as_deref(), Some("x"));
        m.delete().unwrap();
        assert_eq!(m.get().unwrap(), None);
    }
}
