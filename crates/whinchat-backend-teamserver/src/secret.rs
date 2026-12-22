// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where the session token lives: the system keyring, nowhere else. When
//! there is no keyring, it stays in this process's memory and the person
//! signs in again at the next start; it is never written to disk.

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
    /// The server this token belongs to; it is sent nowhere else.
    pub server: String,
    /// The account's id on the server.
    pub user_id: String,
    pub username: String,
    pub display_name: String,
    /// A session token (password sign-in) or a personal access token.
    pub token: Secret,
    /// The token is a personal access token: sign-out only forgets it, the
    /// person revokes it on the server.
    #[serde(default)]
    pub personal_token: bool,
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
    match whinchat_protocol::secrets::Entry::open(&format!("teamserver:{profile}")) {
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
            server: "https://chat.example.invalid".into(),
            user_id: "abc123".into(),
            username: "alice".into(),
            display_name: "Alice".into(),
            token: Secret::new("hunter2-session-token"),
            personal_token: false,
        };
        assert!(!format!("{s:?}").contains("hunter2"));
        assert!(!format!("{:?}", s.token).contains("hunter2"));
        assert!(!format!("{s:?}").contains("alice"));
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
