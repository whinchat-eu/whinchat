//! Where the data keys live: only in the OS keyring (Secret Service on Linux,
//! Keychain on macOS, Credential Manager on Windows). The trait exists so tests
//! use an in-memory fake and never the real keyring.

#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::sync::Mutex;

use super::crypto::DataKey;

/// What the keyring holds for one account: the data key and the highest
/// sequence number the cache had written at the last checkpoint (the rollback
/// check, see `docs/cache.md`).
#[derive(Debug, Clone)]
pub struct KeyRecord {
    pub key: DataKey,
    pub counter: u64,
}

/// Why the keyring could not be used. No detail on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStoreError {
    /// No keyring, it is locked, or it refused. There is no fallback: the cache
    /// of this account stays off.
    Unavailable,
}

pub trait KeyStore: Send + Sync {
    fn load(&self, account: &str) -> Result<Option<KeyRecord>, KeyStoreError>;
    fn store(&self, account: &str, record: &KeyRecord) -> Result<(), KeyStoreError>;
    /// Deleting what is not there is fine.
    fn delete(&self, account: &str) -> Result<(), KeyStoreError>;
}

fn encode(r: &KeyRecord) -> zeroize::Zeroizing<String> {
    zeroize::Zeroizing::new(format!("v1:{}:{}", *r.key.to_hex(), r.counter))
}

fn decode(text: &str) -> Option<KeyRecord> {
    let mut parts = text.split(':');
    let (v, key, counter) = (parts.next()?, parts.next()?, parts.next()?);
    if v != "v1" || parts.next().is_some() {
        return None;
    }
    Some(KeyRecord {
        key: DataKey::from_hex(key)?,
        counter: counter.parse().ok()?,
    })
}

/// The real keyring, through `keyring-core`. Entry `whinchat:cache:<account><ns>`.
pub struct SystemKeyStore {
    /// Keeps the entries of profiles apart that share the desktop keyring but not the
    /// instance lock: empty for the standard profile (the entries it always had).
    ns: String,
}

impl SystemKeyStore {
    /// `settings`: the settings file of a `--settings` run (`None`: the standard profile).
    pub fn new(settings: Option<&std::path::Path>) -> Self {
        Self {
            ns: namespace(settings, std::env::var("FLATPAK_ID").ok().as_deref()),
        }
    }

    fn entry(&self, account: &str) -> Result<keyring_core::Entry, KeyStoreError> {
        if !init_store() {
            return Err(KeyStoreError::Unavailable);
        }
        keyring_core::Entry::new("whinchat", &format!("cache:{account}{}", self.ns))
            .map_err(|_| KeyStoreError::Unavailable)
    }
}

/// `@<app id>` in a Flatpak (its folders are its own, the keyring is the host's, as for the
/// Corp tokens), and `#<hash of the folder>` for a run with its own settings file.
fn namespace(settings: Option<&std::path::Path>, flatpak_id: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let mut ns = String::new();
    if let Some(id) = flatpak_id.map(str::trim).filter(|id| !id.is_empty()) {
        let _ = write!(ns, "@{id}");
    }
    if let Some(file) = settings {
        let dir = file.parent().unwrap_or(file);
        let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let hash = Sha256::digest(dir.as_os_str().as_encoded_bytes());
        ns.push('#');
        for b in &hash[..8] {
            let _ = write!(ns, "{b:02x}");
        }
    }
    ns
}

/// Sets the platform's default credential store when nobody did yet (the
/// backends do the same).
pub(crate) fn init_store() -> bool {
    static STORE: whinchat_keyring::Reopen<()> =
        whinchat_keyring::Reopen::new(whinchat_keyring::OPEN_RETRY);
    STORE.get(open_default_store).is_some()
}

fn open_default_store() -> Option<()> {
    if keyring_core::get_default_store().is_some() {
        return Some(());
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
        Some(())
    } else {
        None
    }
    #[cfg(not(all(any(unix, windows), not(any(target_os = "ios", target_os = "android")))))]
    None
}

impl KeyStore for SystemKeyStore {
    fn load(&self, account: &str) -> Result<Option<KeyRecord>, KeyStoreError> {
        match self.entry(account)?.get_password() {
            Ok(text) => Ok(decode(&zeroize::Zeroizing::new(text))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(_) => Err(KeyStoreError::Unavailable),
        }
    }

    fn store(&self, account: &str, record: &KeyRecord) -> Result<(), KeyStoreError> {
        self.entry(account)?
            .set_password(&encode(record))
            .map_err(|_| KeyStoreError::Unavailable)
    }

    fn delete(&self, account: &str) -> Result<(), KeyStoreError> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(_) => Err(KeyStoreError::Unavailable),
        }
    }
}

/// An in-memory key store for tests, with a switch that makes it unavailable.
#[cfg(test)]
#[derive(Default)]
pub struct MemoryKeyStore {
    keys: Mutex<HashMap<String, KeyRecord>>,
    pub down: std::sync::atomic::AtomicBool,
    /// How often a key was asked for (the panic lock tests).
    loads: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl MemoryKeyStore {
    fn check(&self) -> Result<(), KeyStoreError> {
        if self.down.load(std::sync::atomic::Ordering::SeqCst) {
            Err(KeyStoreError::Unavailable)
        } else {
            Ok(())
        }
    }

    /// The accounts that have a key (tests of the wipe).
    pub fn accounts(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        v.sort();
        v
    }

    pub fn loads(&self) -> usize {
        self.loads.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn counter(&self, account: &str) -> Option<u64> {
        self.keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(account)
            .map(|r| r.counter)
    }
}

#[cfg(test)]
impl KeyStore for MemoryKeyStore {
    fn load(&self, account: &str) -> Result<Option<KeyRecord>, KeyStoreError> {
        self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.check()?;
        Ok(self
            .keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(account)
            .cloned())
    }

    fn store(&self, account: &str, record: &KeyRecord) -> Result<(), KeyStoreError> {
        self.check()?;
        self.keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(account.to_string(), record.clone());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), KeyStoreError> {
        self.check()?;
        self.keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(account);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyring_text_round_trips_and_rejects_garbage() {
        let r = KeyRecord {
            key: DataKey::generate().unwrap(),
            counter: 42,
        };
        let back = decode(&encode(&r)).unwrap();
        assert_eq!(back.counter, 42);
        assert_eq!(&*back.key.to_hex(), &*r.key.to_hex());
        for bad in [
            "",
            "v2:00:1",
            "v1:zz:1",
            "v1",
            "v1::1",
            &format!("v1:{}:x", "0".repeat(64)),
        ] {
            assert!(decode(bad).is_none(), "{bad}");
        }
        assert!(decode(&format!("v1:{}:1:extra", "0".repeat(64))).is_none());
    }

    #[test]
    fn profiles_that_share_the_keyring_get_entries_of_their_own() {
        let a = std::path::Path::new("/nonexistent/a/gui.json");
        let b = std::path::Path::new("/nonexistent/b/gui.json");
        let names = [
            namespace(None, None),
            namespace(None, Some("eu.whinchat.Whinchat")),
            namespace(Some(a), None),
            namespace(Some(b), None),
            namespace(Some(a), Some("eu.whinchat.Whinchat")),
        ];
        // The standard profile keeps the entries it always had.
        assert_eq!(names[0], "");
        assert_eq!(names[1], "@eu.whinchat.Whinchat");
        let unique: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "{names:?}");
        assert_eq!(namespace(Some(a), None), names[2]);
        assert_eq!(namespace(None, Some("  ")), "");
    }

    #[test]
    fn the_fake_stores_loads_deletes_and_can_go_down() {
        let s = MemoryKeyStore::default();
        assert!(s.load("a").unwrap().is_none());
        let r = KeyRecord {
            key: DataKey::generate().unwrap(),
            counter: 1,
        };
        s.store("a", &r).unwrap();
        assert_eq!(s.load("a").unwrap().unwrap().counter, 1);
        s.down.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(s.load("a").unwrap_err(), KeyStoreError::Unavailable);
        s.down.store(false, std::sync::atomic::Ordering::SeqCst);
        s.delete("a").unwrap();
        s.delete("a").unwrap();
        assert!(s.load("a").unwrap().is_none());
    }
}
