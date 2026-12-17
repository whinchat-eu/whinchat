// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The secrets of this backend, and where they come from.
//!
//! * **API id and API hash** (the application's key pair that Telegram gives
//!   to every developer): never in the repository, never in a log. They come
//!   from the environment (`WHINCHAT_TELEGRAM_API_ID`,
//!   `WHINCHAT_TELEGRAM_API_HASH`) or from the system keyring (service
//!   `whinchat`, entry `telegram-api`, a JSON object `{"api_id": 1, "api_hash": ".."}`).
//!   Without them the backend is "not configured" (`docs/telegram.md` says how
//!   to get your own).
//! * **The key of the TDLib database** of one account: 32 random bytes,
//!   base64, in the keyring entry `telegram:<profile>`. Without a keyring the
//!   key lives in memory, the database cannot be opened again and is removed at
//!   the next start: the person signs in again.

use std::fmt;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use whinchat_protocol::{Error, ErrorKind, Result};

const KEYRING_SERVICE: &str = "whinchat";
const API_ENTRY: &str = "telegram-api";

pub const ENV_API_ID: &str = "WHINCHAT_TELEGRAM_API_ID";
pub const ENV_API_HASH: &str = "WHINCHAT_TELEGRAM_API_HASH";

/// A string that never prints.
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

/// The key pair of the application. Debug prints nothing of it.
#[derive(Clone, Deserialize)]
pub struct Credentials {
    pub api_id: i32,
    pub api_hash: Secret,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials(<redacted>)")
    }
}

fn not_configured(why: &str) -> Error {
    Error::new(
        ErrorKind::SignInBlocked,
        format!(
            "Telegram is not configured: {why}. Get your own API id and hash at Telegram and \
             set {ENV_API_ID} and {ENV_API_HASH} (see docs/telegram.md)"
        ),
    )
}

impl Credentials {
    /// Checks the shape (never echoes a value): a positive id and 32 hex digits.
    pub fn new(api_id: i64, api_hash: &str) -> Result<Self> {
        let id = i32::try_from(api_id)
            .ok()
            .filter(|i| *i > 0)
            .ok_or_else(|| not_configured("the API id is not a positive number"))?;
        if api_hash.len() != 32 || !api_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(not_configured("the API hash is not 32 hexadecimal digits"));
        }
        Ok(Self {
            api_id: id,
            api_hash: Secret::new(api_hash),
        })
    }
}

/// Where the credentials are looked up: the environment first, then the keyring.
pub trait CredentialSource: Send + Sync {
    fn credentials(&self) -> Result<Credentials>;
}

/// The real source: environment, then keyring.
pub struct SystemCredentials;

impl CredentialSource for SystemCredentials {
    fn credentials(&self) -> Result<Credentials> {
        let id = std::env::var(ENV_API_ID).ok();
        let hash = std::env::var(ENV_API_HASH).ok();
        match (id, hash) {
            (Some(id), Some(hash)) => {
                let id = id
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| not_configured("the API id is not a number"))?;
                return Credentials::new(id, hash.trim());
            }
            (Some(_), None) | (None, Some(_)) => {
                return Err(not_configured(
                    "only one of the API id and the API hash is set",
                ));
            }
            (None, None) => {}
        }
        let json = open_entry(API_ENTRY).get().ok().flatten().ok_or_else(|| {
            not_configured("no API id and hash in the environment or the keyring")
        })?;
        #[derive(Deserialize)]
        struct Stored {
            api_id: i64,
            api_hash: String,
        }
        let s: Stored = serde_json::from_str(&json)
            .map_err(|_| not_configured("the keyring entry is not readable"))?;
        Credentials::new(s.api_id, &s.api_hash)
    }
}

/// Fixed credentials, for tests (never real ones).
#[cfg(test)]
pub struct FixedCredentials(pub Option<Credentials>);

#[cfg(test)]
impl CredentialSource for FixedCredentials {
    fn credentials(&self) -> Result<Credentials> {
        self.0
            .clone()
            .ok_or_else(|| not_configured("no API id and hash"))
    }
}

/// Where one string secret is kept.
pub trait SecretStore: Send + Sync {
    fn get(&self) -> std::result::Result<Option<String>, String>;
    fn set(&self, value: &str) -> std::result::Result<(), String>;
    fn delete(&self) -> std::result::Result<(), String>;
    /// Whether this is the system keyring (not the fallback in memory).
    fn is_keyring(&self) -> bool;
}

/// The process's memory: the fallback without a keyring, and the tests' store.
#[derive(Default)]
pub struct MemoryStore(Mutex<Option<String>>);

impl MemoryStore {
    fn slot(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl SecretStore for MemoryStore {
    fn get(&self) -> std::result::Result<Option<String>, String> {
        Ok(self.slot().clone())
    }
    fn set(&self, value: &str) -> std::result::Result<(), String> {
        *self.slot() = Some(value.to_string());
        Ok(())
    }
    fn delete(&self) -> std::result::Result<(), String> {
        *self.slot() = None;
        Ok(())
    }
    fn is_keyring(&self) -> bool {
        false
    }
}

struct KeyringStore(keyring_core::Entry);

impl SecretStore for KeyringStore {
    fn get(&self) -> std::result::Result<Option<String>, String> {
        match self.0.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn set(&self, value: &str) -> std::result::Result<(), String> {
        self.0.set_password(value).map_err(|e| e.to_string())
    }
    fn delete(&self) -> std::result::Result<(), String> {
        match self.0.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
    fn is_keyring(&self) -> bool {
        true
    }
}

fn open_entry(name: &str) -> Box<dyn SecretStore> {
    if init_keyring_store()
        && let Ok(entry) = keyring_core::Entry::new(KEYRING_SERVICE, name)
    {
        return Box::new(KeyringStore(entry));
    }
    Box::new(MemoryStore::default())
}

/// The store of the database key of `profile`: its keyring entry, or memory.
pub fn database_key_store(profile: &str) -> Arc<dyn SecretStore> {
    Arc::from(open_entry(&format!("telegram:{profile}")))
}

/// 32 random bytes from the system, base64.
pub fn new_database_key() -> Result<String> {
    use base64::Engine as _;
    use std::io::Read as _;
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|_| Error::new(ErrorKind::Service, "no source of random numbers"))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Sets keyring-core's default credential store for the platform, once (the
/// same stores as the other backends).
fn init_keyring_store() -> bool {
    static STORE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *STORE.get_or_init(|| {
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
    fn credentials_are_checked_and_never_printed() {
        let hash = "0123456789abcdef0123456789abcdef";
        let c = Credentials::new(12345, hash).unwrap();
        assert!(!format!("{c:?}").contains("12345") && !format!("{c:?}").contains(hash));
        assert!(!format!("{:?}", c.api_hash).contains("0123"));
        for (id, h) in [
            (0, hash),
            (-1, hash),
            (1 << 40, hash),
            (1, "short"),
            (1, &"g".repeat(32)),
        ] {
            let e = Credentials::new(id, h).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::SignInBlocked);
            assert!(e.message().contains("docs/telegram.md"));
            // The refusal never echoes the value.
            assert!(!e.message().contains(h) || h.is_empty());
        }
    }

    #[test]
    fn the_memory_store_round_trips() {
        let m = MemoryStore::default();
        assert_eq!(m.get().unwrap(), None);
        m.set("x").unwrap();
        assert_eq!(m.get().unwrap().as_deref(), Some("x"));
        m.delete().unwrap();
        assert_eq!(m.get().unwrap(), None);
        assert!(!m.is_keyring());
    }

    #[test]
    fn database_keys_are_random_and_long() {
        let (a, b) = (new_database_key().unwrap(), new_database_key().unwrap());
        assert_ne!(a, b);
        assert!(a.len() >= 43);
    }
}
