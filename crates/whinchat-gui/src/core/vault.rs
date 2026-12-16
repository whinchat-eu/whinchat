//! Drafts: what the person typed and did not send, one per conversation.
//!
//! A draft is private text, so it is stored encrypted: XChaCha20-Poly1305 with a
//! random 256-bit key that lives in the system keyring (entry `whinchat` /
//! `drafts`), never in a file. The file (`drafts.bin`, mode 0600) holds a magic
//! number, a random nonce and the sealed JSON of all drafts; the magic number is
//! the associated data, so a file of another kind does not open.
//!
//! Without a keyring nothing is written: the drafts stay in memory until the
//! program ends (`status` says `memory`). A file whose key is gone, or that was
//! altered, does not open and is replaced by the next save (`status` says
//! `unreadable` until then); it is never read as plain text.
//!
//! Open point: the message cache (`core/cache`, another branch) has the same
//! building blocks (key generation, keyring entry, sealed files). After the two
//! branches meet, this file should use `cache::crypto` and `cache::keystore`
//! instead of its own copies (see `docs/gui-contract.md`, "Drafts").

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::fsutil;
use super::mention::Picked;

/// Identifies the file and is part of what the tag covers.
const MAGIC: &[u8; 8] = b"WCDRAFT1";
const NONCE_BYTES: usize = 24;
/// The most drafts kept; the oldest go first.
pub const MAX_DRAFTS: usize = 200;
/// The longest draft text (bytes).
pub const MAX_DRAFT_BYTES: usize = 64 * 1024;
/// The largest file read.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// One draft.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Draft {
    pub text: String,
    /// The people picked for mentions, see `mention.rs`.
    #[serde(default)]
    pub picked: Vec<Picked>,
    /// The message this draft answers.
    #[serde(default)]
    pub reply_to: Option<String>,
    /// Milliseconds since the epoch of the last change.
    #[serde(default)]
    pub at: i64,
}

#[derive(Serialize, Deserialize, Default)]
struct File {
    v: u32,
    drafts: HashMap<String, Draft>,
}

/// The keyring cannot be used: no keyring, it is locked, or it refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyringDown;

/// Where the key lives. Tests use a fake and never the real keyring.
pub trait KeyStore: Send + Sync {
    fn load(&self) -> Result<Option<Zeroizing<[u8; 32]>>, KeyringDown>;
    fn store(&self, key: &[u8; 32]) -> Result<(), KeyringDown>;
    /// Deleting what is not there is fine.
    fn delete(&self) -> Result<(), KeyringDown>;
}

fn to_hex(key: &[u8; 32]) -> Zeroizing<String> {
    use std::fmt::Write;
    let mut s = Zeroizing::new(String::with_capacity(64));
    for b in key {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn from_hex(s: &str) -> Option<Zeroizing<[u8; 32]>> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = Zeroizing::new([0u8; 32]);
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// The real keyring, through `keyring-core`.
pub struct SystemKeyStore;

impl SystemKeyStore {
    fn entry() -> Result<keyring_core::Entry, KeyringDown> {
        if !init_store() {
            return Err(KeyringDown);
        }
        keyring_core::Entry::new("whinchat", "drafts").map_err(|_| KeyringDown)
    }
}

/// Sets the platform's default credential store when nobody did yet (the
/// backends do the same).
fn init_store() -> bool {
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

impl KeyStore for SystemKeyStore {
    fn load(&self) -> Result<Option<Zeroizing<[u8; 32]>>, KeyringDown> {
        match Self::entry()?.get_password() {
            Ok(text) => Ok(from_hex(&Zeroizing::new(text))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(_) => Err(KeyringDown),
        }
    }

    fn store(&self, key: &[u8; 32]) -> Result<(), KeyringDown> {
        Self::entry()?
            .set_password(&to_hex(key))
            .map_err(|_| KeyringDown)
    }

    fn delete(&self) -> Result<(), KeyringDown> {
        match Self::entry()?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(_) => Err(KeyringDown),
        }
    }
}

/// An in-memory key store for tests, with a switch that makes it unavailable.
#[cfg(test)]
#[derive(Default)]
pub struct MemoryKeyStore {
    key: Mutex<Option<[u8; 32]>>,
    pub down: std::sync::atomic::AtomicBool,
}

#[cfg(test)]
impl MemoryKeyStore {
    fn check(&self) -> Result<(), KeyringDown> {
        if self.down.load(std::sync::atomic::Ordering::SeqCst) {
            Err(KeyringDown)
        } else {
            Ok(())
        }
    }

    pub fn has_key(&self) -> bool {
        self.key
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }
}

#[cfg(test)]
impl KeyStore for MemoryKeyStore {
    fn load(&self) -> Result<Option<Zeroizing<[u8; 32]>>, KeyringDown> {
        self.check()?;
        Ok((*self.key.lock().unwrap_or_else(PoisonError::into_inner)).map(Zeroizing::new))
    }

    fn store(&self, key: &[u8; 32]) -> Result<(), KeyringDown> {
        self.check()?;
        *self.key.lock().unwrap_or_else(PoisonError::into_inner) = Some(*key);
        Ok(())
    }

    fn delete(&self) -> Result<(), KeyringDown> {
        self.check()?;
        *self.key.lock().unwrap_or_else(PoisonError::into_inner) = None;
        Ok(())
    }
}

/// How the drafts are kept, as the interface shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Sealed on disk, the key in the keyring.
    Stored,
    /// In memory only: no keyring (or no place to store) and so nothing on disk.
    Memory,
    /// The file on disk could not be opened (lost key, altered file); it is
    /// replaced by the next save.
    Unreadable,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Memory => "memory",
            Self::Unreadable => "unreadable",
        }
    }
}

fn random_bytes<const N: usize>() -> Option<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).ok()?;
    Some(b)
}

/// Seals `plain` as the file content: magic, nonce, ciphertext with tag.
fn seal(key: &[u8; 32], plain: &[u8]) -> Option<Vec<u8>> {
    let nonce: [u8; NONCE_BYTES] = random_bytes()?;
    let cipher = XChaCha20Poly1305::new(key.into());
    let sealed = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plain,
                aad: MAGIC,
            },
        )
        .ok()?;
    let mut out = Vec::with_capacity(MAGIC.len() + NONCE_BYTES + sealed.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Some(out)
}

/// The opposite of [`seal`]; `None` for anything that does not open.
fn open(key: &[u8; 32], bytes: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let rest = bytes.strip_prefix(MAGIC.as_slice())?;
    if rest.len() < NONCE_BYTES + 16 {
        return None;
    }
    let (nonce, sealed) = rest.split_at(NONCE_BYTES);
    let nonce: [u8; NONCE_BYTES] = nonce.try_into().ok()?;
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: sealed,
                aad: MAGIC,
            },
        )
        .ok()
        .map(Zeroizing::new)
}

struct Inner {
    drafts: HashMap<String, Draft>,
    /// Changed since the last write.
    dirty: bool,
    key: Option<Zeroizing<[u8; 32]>>,
    status: Status,
}

/// The drafts of all conversations, by conversation key.
pub struct Drafts {
    path: Option<PathBuf>,
    keys: Arc<dyn KeyStore>,
    inner: Mutex<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Drafts {
    /// Opens the drafts at `path` (`None`: memory only). A file that does not
    /// open leaves the drafts empty and `status` at `Unreadable`.
    pub fn open(path: Option<PathBuf>, keys: Arc<dyn KeyStore>) -> Self {
        let mut inner = Inner {
            drafts: HashMap::new(),
            dirty: false,
            key: None,
            status: Status::Memory,
        };
        if let Some(p) = &path {
            match keys.load() {
                Ok(key) => {
                    inner.status = Status::Stored;
                    if let Some(bytes) = fsutil::read_bytes_bounded(p, MAX_FILE_BYTES) {
                        let opened = key
                            .as_ref()
                            .and_then(|k| open(k, &bytes))
                            .and_then(|plain| serde_json::from_slice::<File>(&plain).ok())
                            .filter(|f| f.v == 1);
                        match opened {
                            Some(f) => {
                                inner.drafts = f.drafts.into_iter().take(MAX_DRAFTS).collect();
                            }
                            None => inner.status = Status::Unreadable,
                        }
                    }
                    inner.key = key;
                }
                Err(KeyringDown) => inner.status = Status::Memory,
            }
        }
        Self {
            path,
            keys,
            inner: Mutex::new(inner),
        }
    }

    pub fn status(&self) -> Status {
        lock(&self.inner).status
    }

    pub fn get(&self, key: &str) -> Option<Draft> {
        lock(&self.inner).drafts.get(key).cloned()
    }

    /// Keeps `draft` for `key`; an empty one removes it. Returns whether
    /// anything changed.
    pub fn set(&self, key: &str, mut draft: Draft) -> bool {
        let mut inner = lock(&self.inner);
        if draft.text.trim().is_empty() && draft.picked.is_empty() {
            let had = inner.drafts.remove(key).is_some();
            inner.dirty |= had;
            return had;
        }
        if draft.text.len() > MAX_DRAFT_BYTES {
            let mut cut = MAX_DRAFT_BYTES;
            while !draft.text.is_char_boundary(cut) {
                cut -= 1;
            }
            draft.text.truncate(cut);
        }
        draft.picked.truncate(super::mention::MAX_MENTIONS);
        if inner.drafts.get(key).is_some_and(|d| {
            d.text == draft.text && d.picked == draft.picked && d.reply_to == draft.reply_to
        }) {
            return false;
        }
        inner.drafts.insert(key.to_string(), draft);
        while inner.drafts.len() > MAX_DRAFTS {
            let oldest = inner
                .drafts
                .iter()
                .filter(|(k, _)| k.as_str() != key)
                .min_by_key(|(_, d)| d.at)
                .map(|(k, _)| k.clone());
            match oldest {
                Some(k) => inner.drafts.remove(&k),
                None => break,
            };
        }
        inner.dirty = true;
        true
    }

    pub fn remove(&self, key: &str) -> bool {
        let mut inner = lock(&self.inner);
        let had = inner.drafts.remove(key).is_some();
        inner.dirty |= had;
        had
    }

    /// Removes the drafts of the conversations of an account (keys
    /// `<account>|<conversation>`).
    pub fn remove_account(&self, account: &str) {
        let prefix = format!("{account}|");
        let mut inner = lock(&self.inner);
        let before = inner.drafts.len();
        inner.drafts.retain(|k, _| !k.starts_with(&prefix));
        inner.dirty |= inner.drafts.len() != before;
    }

    /// Writes the drafts when they changed. A failure keeps them in memory
    /// (`Status::Memory`); nothing readable is ever written.
    pub fn flush(&self) {
        let Some(path) = &self.path else { return };
        let mut inner = lock(&self.inner);
        if !inner.dirty {
            return;
        }
        if inner.key.is_none() {
            match self.keys.load() {
                Ok(Some(k)) => inner.key = Some(k),
                Ok(None) => {
                    let Some(fresh) = random_bytes::<32>() else {
                        inner.status = Status::Memory;
                        return;
                    };
                    if self.keys.store(&fresh).is_err() {
                        inner.status = Status::Memory;
                        return;
                    }
                    inner.key = Some(Zeroizing::new(fresh));
                }
                Err(KeyringDown) => {
                    inner.status = Status::Memory;
                    return;
                }
            }
        }
        let Some(key) = inner.key.clone() else { return };
        if inner.drafts.is_empty() {
            // Nothing to keep: no file either.
            let _ = std::fs::remove_file(path);
            inner.dirty = false;
            inner.status = Status::Stored;
            return;
        }
        let file = File {
            v: 1,
            drafts: inner.drafts.clone(),
        };
        let plain = Zeroizing::new(serde_json::to_vec(&file).unwrap_or_default());
        let written = seal(&key, &plain)
            .is_some_and(|bytes| fsutil::write_private_atomic(path, &bytes).is_ok());
        if written {
            inner.dirty = false;
            inner.status = Status::Stored;
        } else {
            inner.status = Status::Memory;
        }
    }

    /// Forgets everything: the drafts, the file and the key in the keyring.
    pub fn destroy(&self) {
        let mut inner = lock(&self.inner);
        inner.drafts.clear();
        inner.dirty = false;
        inner.key = None;
        if let Some(p) = &self.path {
            let _ = std::fs::remove_file(p);
            let _ = self.keys.delete();
        }
    }

    pub fn len(&self) -> usize {
        lock(&self.inner).drafts.len()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("whinchat-vault-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn draft(text: &str) -> Draft {
        Draft {
            text: text.into(),
            at: 1,
            ..Draft::default()
        }
    }

    #[test]
    fn a_draft_survives_a_restart_and_the_file_holds_no_plain_text() {
        let d = dir("roundtrip");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), keys.clone());
        assert_eq!(a.status(), Status::Stored);
        assert!(a.set("acct|c1", draft("secret plan about the demo")));
        a.flush();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(MAGIC));
        assert!(!String::from_utf8_lossy(&bytes).contains("secret"));
        assert!(!String::from_utf8_lossy(&bytes).contains("acct"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let b = Drafts::open(Some(path), keys);
        assert_eq!(b.get("acct|c1").unwrap().text, "secret plan about the demo");
        assert_eq!(b.status(), Status::Stored);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn without_a_keyring_nothing_reaches_the_disk() {
        let d = dir("nokeyring");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        keys.down.store(true, Ordering::SeqCst);
        let a = Drafts::open(Some(path.clone()), keys.clone());
        assert_eq!(a.status(), Status::Memory);
        a.set("a|c", draft("kept in memory"));
        a.flush();
        assert!(!path.exists());
        assert_eq!(a.get("a|c").unwrap().text, "kept in memory");
        // The keyring comes back: the next flush writes, sealed.
        keys.down.store(false, Ordering::SeqCst);
        a.set("a|c", draft("kept in memory, longer"));
        a.flush();
        assert!(path.exists());
        assert_eq!(a.status(), Status::Stored);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_altered_file_a_foreign_file_and_a_lost_key_do_not_open() {
        let d = dir("tamper");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), keys.clone());
        a.set("a|c", draft("text"));
        a.flush();
        let good = std::fs::read(&path).unwrap();
        // One flipped bit.
        let mut bad = good.clone();
        *bad.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &bad).unwrap();
        let b = Drafts::open(Some(path.clone()), keys.clone());
        assert_eq!((b.status(), b.len()), (Status::Unreadable, 0));
        // Plain JSON where the sealed file should be.
        std::fs::write(&path, br#"{"v":1,"drafts":{"a|c":{"text":"x"}}}"#).unwrap();
        assert_eq!(Drafts::open(Some(path.clone()), keys.clone()).len(), 0);
        // A key that is not the one the file was sealed with.
        std::fs::write(&path, &good).unwrap();
        let other = Arc::new(MemoryKeyStore::default());
        other.store(&[7u8; 32]).unwrap();
        assert_eq!(
            Drafts::open(Some(path.clone()), other).status(),
            Status::Unreadable
        );
        // The next save replaces the file that did not open.
        b.set("a|d", draft("new"));
        b.flush();
        assert_eq!(b.status(), Status::Stored);
        assert_eq!(Drafts::open(Some(path), keys).len(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn empty_drafts_are_removed_and_the_file_goes_with_the_last_one() {
        let d = dir("empty");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), keys);
        a.set("a|c", draft("x"));
        a.flush();
        assert!(path.exists());
        assert!(a.set("a|c", draft("   ")));
        a.flush();
        assert!(!path.exists());
        assert!(!a.set("a|c", draft("")));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_limits_hold_and_an_account_can_be_forgotten() {
        let a = Drafts::open(None, Arc::new(MemoryKeyStore::default()));
        for i in 0..MAX_DRAFTS + 20 {
            let mut d = draft("x");
            d.at = i64::try_from(i).unwrap();
            a.set(&format!("acct|c{i}"), d);
        }
        assert_eq!(a.len(), MAX_DRAFTS);
        assert!(a.get("acct|c0").is_none());
        assert!(a.get(&format!("acct|c{}", MAX_DRAFTS + 19)).is_some());
        a.set("big|c", draft(&"é".repeat(MAX_DRAFT_BYTES)));
        let t = a.get("big|c").unwrap().text;
        assert!(t.len() <= MAX_DRAFT_BYTES && t.is_char_boundary(t.len()));
        a.remove_account("acct");
        assert_eq!(a.len(), 1);
        assert_eq!(a.status(), Status::Memory);
    }

    #[test]
    fn destroy_removes_the_file_and_the_key() {
        let d = dir("destroy");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), keys.clone());
        a.set("a|c", draft("x"));
        a.flush();
        assert!(keys.has_key() && path.exists());
        a.destroy();
        assert!(!keys.has_key() && !path.exists());
        assert!(a.get("a|c").is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_key_text_round_trips_and_rejects_garbage() {
        let k = [0xabu8; 32];
        assert_eq!(*from_hex(&to_hex(&k)).unwrap(), k);
        for bad in ["", "zz", &"g".repeat(64), &"a".repeat(63), &"é".repeat(32)] {
            assert!(from_hex(bad).is_none(), "{bad}");
        }
    }
}
