//! Where a backend keeps its secrets (tokens, passwords, database keys).
//!
//! A backend never talks to the system keyring itself. It asks a
//! [`SecretStore`], which the program installs once with [`install`]:
//!
//! * the interface, the command line and tests install the direct keyring store
//!   (crate `whinchat-keyring`);
//! * a backend host process installs a client that asks the interface over its
//!   own channel (`whinchat_ipc::secrets`). The host's sandbox has no access to
//!   the session bus, so a compromised host cannot read any other secret of the
//!   user's keyring: the interface answers only for the keys of the host's own
//!   account ([`Namespace`]).
//!
//! Key names are the "user" part of the keyring entry (the service is always
//! [`SERVICE`]); they are the same names the backends always used, so what is
//! stored already keeps working.

use std::fmt;
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

/// The keyring service of every entry.
pub const SERVICE: &str = "whinchat";

/// The longest key name in bytes.
pub const MAX_KEY_BYTES: usize = 128;

/// The longest secret value in bytes (64 KiB).
pub const MAX_VALUE_BYTES: usize = 64 * 1024;

/// A secret value. `Debug` prints nothing of it and the memory is overwritten
/// when the value is dropped.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretValue(String);

impl SecretValue {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The secret itself. Keep the reference short-lived and out of logs.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Takes the secret out; the caller owns (and should zero) the string.
    #[must_use]
    pub fn into_string(mut self) -> String {
        std::mem::take(&mut self.0)
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue(<redacted>)")
    }
}

impl Drop for SecretValue {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// Why a secret call failed. The text names no key and no value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecretErrorKind {
    /// The key is not one this caller may use.
    Denied,
    /// The key or the value is above its limit, or the key is not well formed.
    TooLarge,
    /// Too many requests; try again later.
    RateLimited,
    /// There is no keyring, or it did not answer.
    Unavailable,
    /// The keyring failed.
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretError {
    pub kind: SecretErrorKind,
    pub message: String,
}

impl SecretError {
    #[must_use]
    pub fn new(kind: SecretErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SecretError {}

impl From<SecretError> for String {
    fn from(e: SecretError) -> Self {
        e.message
    }
}

/// A keyed secret store (the system keyring, or a client that asks for it).
///
/// Calls block (the keyring does); call them from a thread that may block.
pub trait SecretStore: Send + Sync {
    /// The value of `key`, `None` when there is none.
    ///
    /// # Errors
    /// [`SecretError`] when the keyring cannot be used or the key is refused.
    fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretError>;

    /// Stores `value` under `key`.
    ///
    /// # Errors
    /// As [`SecretStore::get`].
    fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretError>;

    /// Removes `key`; a key that is not there is not an error.
    ///
    /// # Errors
    /// As [`SecretStore::get`].
    fn delete(&self, key: &str) -> Result<(), SecretError>;

    /// Whether there is a working keyring behind this store (a backend keeps
    /// its secret in memory when there is none).
    fn available(&self) -> bool {
        true
    }

    /// Whether the keyring is on the other side of a process boundary (a
    /// backend host). Such a process has no session bus.
    fn is_brokered(&self) -> bool {
        false
    }
}

/// What a caller does with a key (the namespace allows reads where it does
/// not allow writes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretOp {
    Get,
    Set,
    Delete,
}

/// A key name is short and plain: letters, digits and `: _ @ . -`.
#[must_use]
pub fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY_BYTES
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":_@.-".contains(&b))
}

/// The keys one account of one backend may use. The supervisor makes it from
/// what it started (the backend id and the profile it passed to the host),
/// never from anything the host says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Namespace {
    backend: String,
    profile: String,
}

impl Namespace {
    #[must_use]
    pub fn new(backend: &str, profile: &str) -> Self {
        Self {
            backend: backend.to_string(),
            profile: profile.to_string(),
        }
    }

    /// Whether `op` on `key` belongs to this account.
    ///
    /// The names are the ones the backends use: `talk:<profile>`,
    /// `matrix:<profile>`, `teamserver:<profile>`, `telegram:<profile>` (and the read-only
    /// `telegram-api`, the application's own key pair) and `teams-tokens[:<profile>]`
    /// with an optional `@<flatpak id>` for the corporate backend. Another
    /// backend id has no keys at all.
    #[must_use]
    pub fn allows(&self, op: SecretOp, key: &str) -> bool {
        let profile_ok = self.profile.len() <= 64
            && self
                .profile
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !valid_key(key) || !profile_ok {
            return false;
        }
        // The proxy credentials of the network settings: every account's host
        // may read them (to connect), none may change them.
        if op == SecretOp::Get
            && key == "net-proxy-auth"
            && matches!(
                self.backend.as_str(),
                "talk" | "matrix" | "corp" | "teamserver"
            )
        {
            return true;
        }
        match self.backend.as_str() {
            "talk" | "matrix" | "telegram" | "teamserver" => {
                key == format!("{}:{}", self.backend, self.profile)
                    || (self.backend == "telegram" && op == SecretOp::Get && key == "telegram-api")
            }
            "corp" => {
                let base = if self.profile.is_empty() {
                    "teams-tokens".to_string()
                } else {
                    format!("teams-tokens:{}", self.profile)
                };
                key == base
                    || key
                        .strip_prefix(&base)
                        .is_some_and(|rest| rest.len() > 1 && rest.starts_with('@'))
            }
            _ => false,
        }
    }
}

static GLOBAL: RwLock<Option<Arc<dyn SecretStore>>> = RwLock::new(None);

/// Installs the store of this process (replacing an earlier one). The program
/// does it once at start, before a backend is created.
pub fn install(store: Option<Arc<dyn SecretStore>>) {
    *GLOBAL
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = store;
}

/// The installed store, if any. Without one a backend keeps secrets in memory.
#[must_use]
pub fn current() -> Option<Arc<dyn SecretStore>> {
    GLOBAL
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// One key of a store, as the backends use it: the entry of one account.
#[derive(Clone)]
pub struct Entry {
    store: Arc<dyn SecretStore>,
    key: String,
}

impl Entry {
    /// The entry `key` of the installed store; `None` without a working keyring.
    #[must_use]
    pub fn open(key: &str) -> Option<Self> {
        let store = current().filter(|s| s.available())?;
        Some(Self::with_store(store, key))
    }

    #[must_use]
    pub fn with_store(store: Arc<dyn SecretStore>, key: &str) -> Self {
        Self {
            store,
            key: key.to_string(),
        }
    }

    /// # Errors
    /// The text of the keyring's error (never a value).
    pub fn get(&self) -> Result<Option<SecretValue>, String> {
        self.store.get(&self.key).map_err(Into::into)
    }

    /// # Errors
    /// As [`Entry::get`].
    pub fn set(&self, value: &str) -> Result<(), String> {
        self.store
            .set(&self.key, &SecretValue::new(value))
            .map_err(Into::into)
    }

    /// # Errors
    /// As [`Entry::get`].
    pub fn delete(&self) -> Result<(), String> {
        self.store.delete(&self.key).map_err(Into::into)
    }

    /// Whether the store is the broker client (see [`SecretStore::is_brokered`]).
    #[must_use]
    pub fn is_brokered(&self) -> bool {
        self.store.is_brokered()
    }
}

/// A store in memory, for tests and as the fallback.
#[derive(Default)]
pub struct MemoryStore(std::sync::Mutex<std::collections::BTreeMap<String, SecretValue>>);

impl SecretStore for MemoryStore {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretError> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(key)
            .cloned())
    }
    fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretError> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key.to_string(), value.clone());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), SecretError> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_do_not_print() {
        let v = SecretValue::new("hunter2-synthetic");
        assert!(!format!("{v:?}").contains("hunter2"));
        assert_eq!(v.expose(), "hunter2-synthetic");
    }

    #[test]
    fn keys_are_plain() {
        assert!(valid_key("talk:acc-1"));
        assert!(valid_key("teams-tokens:a@eu.whinchat.Whinchat"));
        assert!(!valid_key(""));
        assert!(!valid_key("a b"));
        assert!(!valid_key("a/b"));
        assert!(!valid_key("é"));
        assert!(!valid_key(&"k".repeat(MAX_KEY_BYTES + 1)));
        assert!(valid_key(&"k".repeat(MAX_KEY_BYTES)));
    }

    #[test]
    fn a_namespace_holds_one_account() {
        use SecretOp::{Delete, Get, Set};
        let talk = Namespace::new("talk", "a1");
        assert!(talk.allows(Set, "talk:a1"));
        assert!(!talk.allows(Get, "talk:a2"));
        assert!(!talk.allows(Get, "talk:a1x"));
        assert!(!talk.allows(Get, "talk:"));
        assert!(!talk.allows(Get, "matrix:a1"));
        assert!(!talk.allows(Get, "telegram-api"));
        assert!(!talk.allows(Delete, "teams-tokens"));
        // The first account has the empty profile.
        assert!(Namespace::new("talk", "").allows(Get, "talk:"));
        assert!(!Namespace::new("talk", "").allows(Get, "talk:a1"));

        let tg = Namespace::new("telegram", "t1");
        assert!(tg.allows(Set, "telegram:t1"));
        assert!(tg.allows(Get, "telegram-api"));
        assert!(!tg.allows(Set, "telegram-api"));
        assert!(!tg.allows(Delete, "telegram-api"));

        let ts = Namespace::new("teamserver", "m1");
        assert!(ts.allows(Set, "teamserver:m1") && ts.allows(Delete, "teamserver:m1"));
        assert!(!ts.allows(Get, "teamserver:m2") && !ts.allows(Get, "talk:m1"));
        assert!(!ts.allows(Get, "telegram-api"));

        let corp = Namespace::new("corp", "w1");
        assert!(corp.allows(Get, "teams-tokens:w1"));
        assert!(corp.allows(Get, "teams-tokens:w1@eu.whinchat.Whinchat"));
        assert!(!corp.allows(Get, "teams-tokens"));
        assert!(!corp.allows(Get, "teams-tokens:w2"));
        assert!(!corp.allows(Get, "teams-tokens:w1@"));
        let first = Namespace::new("corp", "");
        assert!(first.allows(Get, "teams-tokens"));
        assert!(first.allows(Get, "teams-tokens@app"));
        assert!(!first.allows(Get, "teams-tokens:w1"));
        assert!(!first.allows(Get, "teams-tokensx"));

        // The proxy credentials are readable by the backends that use the proxy, never
        // writable. Telegram (TDLib) does not use it, so it gets nothing.
        for backend in ["talk", "matrix", "corp", "teamserver"] {
            let ns = Namespace::new(backend, "a1");
            assert!(ns.allows(Get, "net-proxy-auth"));
            assert!(!ns.allows(Set, "net-proxy-auth"));
            assert!(!ns.allows(Delete, "net-proxy-auth"));
        }
        assert!(!Namespace::new("telegram", "a1").allows(Get, "net-proxy-auth"));
        assert!(!Namespace::new("nope", "a").allows(Get, "net-proxy-auth"));
        assert!(!Namespace::new("talk", "a").allows(Get, "net-proxy-auth2"));

        // An unknown backend, or a profile that is no profile name, gets nothing.
        assert!(!Namespace::new("nope", "a").allows(Get, "talk:a"));
        assert!(!Namespace::new("talk", "a b").allows(Get, "talk:a b"));
    }

    #[test]
    fn the_installed_store_serves_entries() {
        let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::default());
        let e = Entry::with_store(store, "talk:x");
        assert_eq!(e.get().unwrap(), None);
        e.set("v").unwrap();
        assert_eq!(e.get().unwrap().unwrap().expose(), "v");
        e.delete().unwrap();
        assert_eq!(e.get().unwrap(), None);
    }
}
