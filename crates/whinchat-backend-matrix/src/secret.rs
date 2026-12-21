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

struct KeyringStore(whinchat_protocol::secrets::Entry);

impl SecretStore for KeyringStore {
    fn get(&self) -> Result<Option<String>, String> {
        self.0
            .get()
            .map(|v| v.map(whinchat_protocol::secrets::SecretValue::into_string))
    }
    fn set(&self, json: &str) -> Result<(), String> {
        self.0.set(json)
    }
    fn delete(&self) -> Result<(), String> {
        self.0.delete()
    }
    fn is_keyring(&self) -> bool {
        true
    }
}

/// The keyring entry of `profile`, or a memory store when there is no usable
/// keyring (none installed in `whinchat_protocol::secrets`, or it does not work).
pub fn open(profile: &str) -> Box<dyn SecretStore> {
    match whinchat_protocol::secrets::Entry::open(&format!("matrix:{profile}")) {
        Some(entry) => Box::new(KeyringStore(entry)),
        None => Box::new(MemoryStore::default()),
    }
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
