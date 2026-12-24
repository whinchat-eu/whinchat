//! Drafts: what the person typed and did not send, one per conversation.
//!
//! A draft is private text, so it is stored encrypted: XChaCha20-Poly1305 with a
//! random 256-bit key that lives in the system keyring (entry `whinchat` /
//! `cache:drafts-v1`), never in a file. The file (`drafts.bin`, mode 0600) holds a magic
//! number, a write counter, a random nonce and the sealed JSON of all drafts; magic number
//! and counter are the associated data, so a file of another kind or with a changed
//! counter does not open.
//!
//! Rollback: every write raises the counter by one, and after the file is written the
//! counter is also stored next to the key in the keyring (as the message cache does).
//! A file whose counter is below the one in the keyring is an older copy: it is not
//! applied (`status` says `rolledback`) and the next save replaces it. The counter never
//! goes down. A file of the first format (`WCDRAFT1`, no counter) is read once and
//! replaced by a counted one with the next save.
//!
//! Without a keyring nothing is written: the drafts stay in memory until the
//! program ends (`status` says `memory`). A file whose key is gone, or that was
//! altered, does not open and is replaced by the next save (`status` says
//! `unreadable` until then); it is never read as plain text.
//!
//! The cipher, the key type and the keyring access are those of the message cache
//! (`cache::DataKey`, `cache::KeyStore`); the drafts have their own keyring entry
//! (`cache:drafts-v1`) and their own file.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::cache::{DataKey, KeyRecord, KeyStore};
use super::fsutil;
use super::mention::Picked;

mod lock;

/// Identifies the file and is part of what the tag covers (format 2, with a counter).
pub(crate) const MAGIC: &[u8; 8] = b"WCDRAFT2";
/// The first format: no counter, the magic alone is the associated data.
const MAGIC_V1: &[u8; 8] = b"WCDRAFT1";
const COUNTER_BYTES: usize = 8;
const NONCE_BYTES: usize = 24;
/// The most drafts kept; the oldest go first.
pub const MAX_DRAFTS: usize = 200;
/// The longest draft text (bytes).
pub const MAX_DRAFT_BYTES: usize = 64 * 1024;
/// The longest quote kept with a draft (bytes): an id with the sender and a short preview.
pub const MAX_REPLY_BYTES: usize = 2048;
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

/// The name of the drafts' entry in the key store.
const KEY_NAME: &str = "drafts-v1";
/// The new key while a rotation is under way (see [`Drafts::rotate_key`]).
const NEXT_KEY_NAME: &str = "drafts-v1-next";

/// Why a key rotation did not happen. The old key and file are then still in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotateError {
    /// Drafts are memory-only here (no file or no keyring).
    NotStored,
    /// The keyring or the disk refused.
    Failed,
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
    /// The file on disk was an older copy (its counter is below the keyring's): it was not
    /// applied. Stays for this run; the next save replaces the file.
    RolledBack,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Memory => "memory",
            Self::Unreadable => "unreadable",
            Self::RolledBack => "rolledback",
        }
    }
}

/// The associated data of format 2: magic and counter.
fn ad(counter: u64) -> [u8; 16] {
    let mut a = [0u8; 16];
    a[..8].copy_from_slice(MAGIC);
    a[8..].copy_from_slice(&counter.to_be_bytes());
    a
}

/// Seals `plain` as the file content: magic, counter, nonce, ciphertext with tag.
fn seal(key: &DataKey, counter: u64, plain: &[u8]) -> Option<Vec<u8>> {
    let (nonce, sealed) = key.seal(&ad(counter), plain)?;
    let mut out = Vec::with_capacity(MAGIC.len() + COUNTER_BYTES + NONCE_BYTES + sealed.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&counter.to_be_bytes());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Some(out)
}

/// The opposite of [`seal`]: the counter and the plain text (format 1: counter 0);
/// `None` for anything that does not open.
fn open(key: &DataKey, bytes: &[u8]) -> Option<(u64, Zeroizing<Vec<u8>>)> {
    if let Some(rest) = bytes.strip_prefix(MAGIC.as_slice()) {
        if rest.len() < COUNTER_BYTES + NONCE_BYTES + 16 {
            return None;
        }
        let (counter, rest) = rest.split_at(COUNTER_BYTES);
        let counter = u64::from_be_bytes(counter.try_into().ok()?);
        let (nonce, sealed) = rest.split_at(NONCE_BYTES);
        let plain = key.open(&ad(counter), &nonce.try_into().ok()?, sealed)?;
        return Some((counter, plain));
    }
    let rest = bytes.strip_prefix(MAGIC_V1.as_slice())?;
    if rest.len() < NONCE_BYTES + 16 {
        return None;
    }
    let (nonce, sealed) = rest.split_at(NONCE_BYTES);
    Some((0, key.open(MAGIC_V1, &nonce.try_into().ok()?, sealed)?))
}

/// Finishes or takes back a key rotation that a crash cut off, before the drafts are read:
/// when the next key is in the keyring and the file opens under it, the key entry is moved
/// to it; otherwise the next key is dropped and the old file and key stay.
fn recover_rotation(path: &std::path::Path, keys: &dyn KeyStore) {
    let Ok(Some(next)) = keys.load(NEXT_KEY_NAME) else {
        return;
    };
    let opens = |p: &std::path::Path| {
        fsutil::read_bytes_bounded(p, MAX_FILE_BYTES)
            .and_then(|b| open(&next.key, &b))
            .is_some_and(|(c, plain)| {
                c == next.counter && serde_json::from_slice::<File>(&plain).is_ok()
            })
    };
    if opens(path) {
        if keys.store(KEY_NAME, &next).is_ok() {
            let _ = keys.delete(NEXT_KEY_NAME);
        }
    } else if !path.exists() && crate::core::profilecheck::asides_of(path).is_empty() {
        // The rotation of an empty set of drafts, or a file that is gone: nothing to move. A
        // set-aside copy keeps the old key: it may still open it.
        if keys.store(KEY_NAME, &next).is_ok() {
            let _ = keys.delete(NEXT_KEY_NAME);
        }
    } else {
        let _ = keys.delete(NEXT_KEY_NAME);
    }
}

struct Inner {
    drafts: HashMap<String, Draft>,
    /// Changed since the last write.
    dirty: bool,
    key: Option<DataKey>,
    status: Status,
    /// The highest write counter seen (file or keyring); the next write is one more.
    counter: u64,
    /// The panic lock is on (`lock.rs`): the key is not asked for again.
    locked: bool,
    /// A file is there that was not read because the keyring did not answer: nothing is written
    /// over it; the next save reads it first.
    blocked: bool,
    /// A file was set aside this run because its key did not open it: no new key is made under
    /// the same name (it would replace the old one, which may only be out of sight).
    set_aside: bool,
}

/// The drafts of all conversations, by conversation key.
pub struct Drafts {
    path: Option<PathBuf>,
    keys: Option<Arc<dyn KeyStore>>,
    inner: Mutex<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Drafts {
    /// Opens the drafts at `path` (`None`: memory only). A file that does not
    /// open leaves the drafts empty and `status` at `Unreadable`.
    pub fn open(path: Option<PathBuf>, keys: Option<Arc<dyn KeyStore>>) -> Self {
        let inner = Self::read_state(path.as_deref(), keys.as_deref());
        Self {
            path,
            keys,
            inner: Mutex::new(inner),
        }
    }

    /// Reads the state from the file and the keyring (see `open`).
    fn read_state(path: Option<&std::path::Path>, keys: Option<&dyn KeyStore>) -> Inner {
        let mut inner = Inner {
            drafts: HashMap::new(),
            dirty: false,
            key: None,
            status: Status::Memory,
            counter: 0,
            locked: false,
            blocked: false,
            set_aside: false,
        };
        if let (Some(p), Some(keys)) = (path, keys) {
            recover_rotation(p, keys);
            if let Ok(record) = keys.load(KEY_NAME) {
                let floor = record.as_ref().map_or(0, |r| r.counter);
                let key = record.map(|r| r.key);
                inner.status = Status::Stored;
                inner.counter = floor;
                if let Some(bytes) = fsutil::read_bytes_bounded(p, MAX_FILE_BYTES) {
                    let opened =
                        key.as_ref()
                            .and_then(|k| open(k, &bytes))
                            .and_then(|(counter, plain)| {
                                serde_json::from_slice::<File>(&plain)
                                    .ok()
                                    .filter(|f| f.v == 1)
                                    .map(|f| (counter, f))
                            });
                    match opened {
                        // An older copy of the file: not applied, not trusted.
                        Some((counter, _)) if counter < floor => {
                            inner.status = Status::RolledBack;
                        }
                        Some((counter, f)) => {
                            inner.counter = counter;
                            inner.drafts = f.drafts.into_iter().take(MAX_DRAFTS).collect();
                        }
                        // Set aside, not written over: the key may only be out of
                        // sight (another keyring database open) and come back.
                        None => {
                            inner.status = Status::Unreadable;
                            inner.set_aside = true;
                            crate::core::profilecheck::move_aside(p);
                        }
                    }
                } else if std::fs::symlink_metadata(p).is_ok() {
                    // There but not readable (no permission, too big): never written over;
                    // a later read (at the next save) may work.
                    inner.status = Status::Unreadable;
                    inner.blocked = true;
                }
                inner.key = key;
            } else {
                inner.status = Status::Memory;
                inner.blocked = p.exists();
            }
        }
        inner
    }

    /// After [`Drafts::forget_memory`]: reads the drafts from the file again. Until then the
    /// drafts are empty and a save would replace the file by what was typed since.
    #[cfg(test)] // the panic lock uses `lock_keys` and `unlock` (vault/lock.rs)
    pub fn reload(&self) {
        let fresh = Self::read_state(self.path.as_deref(), self.keys.as_deref());
        *lock(&self.inner) = fresh;
    }

    /// Replaces the drafts' key: a new random key seals the drafts as they are now, the old
    /// key is overwritten in the keyring and the old file is replaced. Crash-safe: the new
    /// key is stored first as `drafts-v1-next`, the new file is written beside the old one
    /// and renamed over it, then the key entry is replaced and the next key deleted;
    /// `open` finishes or takes back a rotation that was cut off (see `recover_rotation`).
    pub fn rotate_key(&self) -> Result<(), RotateError> {
        let (Some(path), Some(keys)) = (&self.path, &self.keys) else {
            return Err(RotateError::NotStored);
        };
        let mut inner = lock(&self.inner);
        // A file that was not read (or a lock) must not be sealed over with what is in memory.
        if inner.locked || inner.blocked || inner.set_aside {
            return Err(RotateError::Failed);
        }
        let fresh = DataKey::generate().ok_or(RotateError::Failed)?;
        let counter = inner.counter.saturating_add(1);
        let record = KeyRecord {
            key: fresh.clone(),
            counter,
        };
        keys.store(NEXT_KEY_NAME, &record)
            .map_err(|_| RotateError::Failed)?;
        let wrote = if inner.drafts.is_empty() {
            // Nothing to keep: no file, as `flush` does.
            let _ = std::fs::remove_file(path);
            true
        } else {
            let file = File {
                v: 1,
                drafts: inner.drafts.clone(),
            };
            let plain = Zeroizing::new(serde_json::to_vec(&file).unwrap_or_default());
            seal(&fresh, counter, &plain)
                .is_some_and(|bytes| fsutil::write_private_atomic(path, &bytes).is_ok())
        };
        if !wrote {
            let _ = keys.delete(NEXT_KEY_NAME);
            return Err(RotateError::Failed);
        }
        // The file is under the new key now: the key entry must follow, whatever happens.
        if keys.store(KEY_NAME, &record).is_err() {
            // `open` finishes this at the next start (the next key is still there).
            return Err(RotateError::Failed);
        }
        let _ = keys.delete(NEXT_KEY_NAME);
        inner.key = Some(fresh);
        inner.counter = counter;
        inner.dirty = false;
        inner.status = Status::Stored;
        Ok(())
    }

    pub fn status(&self) -> Status {
        lock(&self.inner).status
    }

    pub fn get(&self, key: &str) -> Option<Draft> {
        lock(&self.inner).drafts.get(key).cloned()
    }

    pub fn has(&self, key: &str) -> bool {
        lock(&self.inner).drafts.contains_key(key)
    }

    /// The conversation keys that have a draft (no texts), for the mark in the list.
    pub fn keys(&self) -> Vec<String> {
        lock(&self.inner).drafts.keys().cloned().collect()
    }

    /// Keeps `draft` for `key`; an empty one removes it. Returns whether
    /// anything changed.
    pub fn set(&self, key: &str, mut draft: Draft) -> bool {
        let mut inner = lock(&self.inner);
        // The quote (the composer keeps its sender and preview with the id) is bounded; one
        // that is too long is dropped, a cut one would not read back.
        if draft
            .reply_to
            .as_ref()
            .is_some_and(|r| r.len() > MAX_REPLY_BYTES)
        {
            draft.reply_to = None;
        }
        // A quote alone is a draft too: it survives a switch of the conversation.
        if draft.text.trim().is_empty() && draft.picked.is_empty() && draft.reply_to.is_none() {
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
        let (Some(path), Some(keys)) = (&self.path, &self.keys) else {
            return;
        };
        let mut inner = lock(&self.inner);
        if !inner.dirty || inner.locked {
            return;
        }
        if inner.blocked {
            // The keyring did not answer at the start: read the file now, and what was typed
            // since goes on top of it. Still no answer: write nothing.
            let mut fresh = Self::read_state(Some(path), Some(keys.as_ref()));
            if fresh.blocked {
                return;
            }
            fresh.set_aside |= inner.set_aside;
            for (k, d) in std::mem::take(&mut inner.drafts) {
                fresh.drafts.insert(k, d);
            }
            fresh.dirty = true;
            *inner = fresh;
        }
        if inner.key.is_none() {
            match keys.load(KEY_NAME) {
                Ok(Some(r)) => inner.key = Some(r.key),
                // A new key would replace the set-aside file's key: kept in memory.
                Ok(None) if inner.set_aside => {
                    inner.status = Status::Memory;
                    return;
                }
                Ok(None) => {
                    let Some(fresh) = DataKey::generate() else {
                        inner.status = Status::Memory;
                        return;
                    };
                    let record = KeyRecord {
                        key: fresh.clone(),
                        counter: 0,
                    };
                    if keys.store(KEY_NAME, &record).is_err() {
                        inner.status = Status::Memory;
                        return;
                    }
                    inner.key = Some(fresh);
                }
                Err(_) => {
                    inner.status = Status::Memory;
                    return;
                }
            }
        }
        let Some(key) = inner.key.clone() else { return };
        if inner.drafts.is_empty() {
            // Nothing to keep: no file either.
            let _ = std::fs::remove_file(path);
            // The removal counts as a write: the last file must not come back as "newer".
            inner.counter = inner.counter.saturating_add(1);
            let _ = keys.store(
                KEY_NAME,
                &KeyRecord {
                    key,
                    counter: inner.counter,
                },
            );
            inner.dirty = false;
            if !matches!(inner.status, Status::RolledBack) {
                inner.status = Status::Stored;
            }
            return;
        }
        let file = File {
            v: 1,
            drafts: inner.drafts.clone(),
        };
        let plain = Zeroizing::new(serde_json::to_vec(&file).unwrap_or_default());
        let counter = inner.counter.saturating_add(1);
        let written = seal(&key, counter, &plain)
            .is_some_and(|bytes| fsutil::write_private_atomic(path, &bytes).is_ok());
        if written {
            inner.dirty = false;
            inner.counter = counter;
            // File first, then the counter: a crash in between leaves the file ahead of
            // the keyring, which is fine; the other order would discard a good file.
            let _ = keys.store(KEY_NAME, &KeyRecord { key, counter });
            if inner.status != Status::RolledBack {
                inner.status = Status::Stored;
            }
        } else {
            inner.status = Status::Memory;
        }
    }

    /// Takes the drafts and the key out of memory (the panic lock): what changed is written
    /// first, then the texts are zeroised and the key is dropped. The file and the keyring
    /// entry stay. Call [`Drafts::reload`] before the next save, or the file is replaced by
    /// what is typed afterwards.
    #[cfg(test)] // the panic lock uses `lock_keys` (vault/lock.rs)
    pub fn forget_memory(&self) {
        self.flush();
        let mut inner = lock(&self.inner);
        for (_, d) in inner.drafts.drain() {
            let mut d = d;
            zeroize::Zeroize::zeroize(&mut d.text);
        }
        inner.key = None;
    }

    /// Forgets everything: the drafts, the file and the key in the keyring.
    pub fn destroy(&self) {
        let mut inner = lock(&self.inner);
        for d in inner.drafts.values_mut() {
            zeroize::Zeroize::zeroize(&mut d.text);
        }
        inner.drafts.clear();
        inner.dirty = false;
        inner.key = None;
        inner.set_aside = false;
        if let Some(p) = &self.path {
            let _ = std::fs::remove_file(p);
            // A copy set aside while its key was out of sight holds drafts too.
            for aside in crate::core::profilecheck::asides_of(p) {
                let _ = std::fs::remove_file(aside);
            }
        }
        if let Some(keys) = &self.keys {
            let _ = keys.delete(KEY_NAME);
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        lock(&self.inner).drafts.len()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::super::cache::MemoryKeyStore;
    use super::*;

    fn dir(name: &str) -> crate::core::settings::TempDir {
        crate::core::settings::temp_dir(&format!("vault-{name}"))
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
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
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
        let b = Drafts::open(Some(path), Some(keys));
        assert_eq!(b.get("acct|c1").unwrap().text, "secret plan about the demo");
        assert_eq!(b.status(), Status::Stored);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn drafts_not_read_because_the_keyring_was_down_are_never_written_over() {
        let d = dir("blocked");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert!(a.set("acct|c1", draft("old words")));
        a.flush();
        let stored = std::fs::read(&path).unwrap();
        drop(a);
        keys.down.store(true, Ordering::SeqCst);
        let b = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(b.len(), 0);
        assert!(b.set("acct|c2", draft("new words")));
        b.flush();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            stored,
            "nothing written while down"
        );
        keys.down.store(false, Ordering::SeqCst);
        b.flush();
        let c = Drafts::open(Some(path), Some(keys));
        assert_eq!(c.get("acct|c1").unwrap().text, "old words");
        assert_eq!(c.get("acct|c2").unwrap().text, "new words");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn drafts_whose_key_is_out_of_sight_are_set_aside_not_written_over() {
        let d = dir("out-of-sight");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert!(a.set("acct|c1", draft("old words")));
        a.flush();
        let stored = std::fs::read(&path).unwrap();
        drop(a);
        keys.delete(KEY_NAME).unwrap();
        let b = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(b.status(), Status::Unreadable);
        assert!(b.set("acct|c2", draft("new words")));
        b.flush();
        let aside = crate::core::profilecheck::asides_of(&path);
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read(&aside[0]).unwrap(), stored);
        assert!(b.rotate_key().is_err());
        // No key under the name (it would replace the old one) and no file: kept in memory.
        assert!(keys.load(KEY_NAME).unwrap().is_none() && !path.exists());
        assert_eq!(b.status(), Status::Memory);
        assert_eq!(b.get("acct|c2").unwrap().text, "new words");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_cut_off_rotation_does_not_replace_the_key_of_set_aside_drafts() {
        let d = dir("aside-next");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert!(a.set("acct|c1", draft("old words")));
        a.flush();
        drop(a);
        let old = keys.load(KEY_NAME).unwrap().unwrap();
        keys.delete(KEY_NAME).unwrap();
        drop(Drafts::open(Some(path.clone()), Some(keys.clone())));
        let aside = crate::core::profilecheck::asides_of(&path);
        assert_eq!(aside.len(), 1);
        // The old key comes back with the next key of a rotation cut off earlier.
        keys.store(KEY_NAME, &old).unwrap();
        let next = KeyRecord {
            key: DataKey::generate().unwrap(),
            counter: 1,
        };
        keys.store(NEXT_KEY_NAME, &next).unwrap();
        drop(Drafts::open(Some(path.clone()), Some(keys.clone())));
        // The set-aside copy still opens under the key the keyring holds.
        let copy = std::fs::read(&aside[0]).unwrap();
        assert!(open(&keys.load(KEY_NAME).unwrap().unwrap().key, &copy).is_some());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn destroy_also_removes_a_set_aside_copy() {
        let d = dir("destroy-aside");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert!(a.set("acct|c1", draft("old words")));
        a.flush();
        drop(a);
        // The key is out of sight for a while: the file is set aside, its key may come back.
        let record = keys.load(KEY_NAME).unwrap().unwrap();
        keys.delete(KEY_NAME).unwrap();
        let b = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(crate::core::profilecheck::asides_of(&path).len(), 1);
        keys.store(KEY_NAME, &record).unwrap();
        // The panic lock deletes the drafts, also those of the copy.
        b.destroy();
        assert!(crate::core::profilecheck::asides_of(&path).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn without_a_keyring_nothing_reaches_the_disk() {
        let d = dir("nokeyring");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        keys.down.store(true, Ordering::SeqCst);
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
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
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        a.set("a|c", draft("text"));
        a.flush();
        let good = std::fs::read(&path).unwrap();
        // One flipped bit.
        let mut bad = good.clone();
        *bad.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &bad).unwrap();
        let b = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!((b.status(), b.len()), (Status::Unreadable, 0));
        // Plain JSON where the sealed file should be.
        std::fs::write(&path, br#"{"v":1,"drafts":{"a|c":{"text":"x"}}}"#).unwrap();
        assert_eq!(
            Drafts::open(Some(path.clone()), Some(keys.clone())).len(),
            0
        );
        // A key that is not the one the file was sealed with.
        std::fs::write(&path, &good).unwrap();
        let other = Arc::new(MemoryKeyStore::default());
        other
            .store(
                KEY_NAME,
                &KeyRecord {
                    key: DataKey::generate().unwrap(),
                    counter: 0,
                },
            )
            .unwrap();
        assert_eq!(
            Drafts::open(Some(path.clone()), Some(other)).status(),
            Status::Unreadable
        );
        // The next save replaces the file that did not open.
        b.set("a|d", draft("new"));
        b.flush();
        assert_eq!(b.status(), Status::Stored);
        assert_eq!(Drafts::open(Some(path), Some(keys)).len(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn empty_drafts_are_removed_and_the_file_goes_with_the_last_one() {
        let d = dir("empty");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys));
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
    fn a_quote_and_the_picked_people_survive_a_restart_even_without_text() {
        let d = dir("quote");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        let quote = r#"{"id":"m1","sender":"Demo Alice","preview":"secret preview"}"#;
        let mut with_quote = draft("");
        with_quote.reply_to = Some(quote.into());
        // A quote alone is kept (the person may switch to another chat and come back).
        assert!(a.set("a|c1", with_quote));
        let mut people = draft("hi @Demo Bravo");
        people.picked = vec![Picked {
            label: "@Demo Bravo".into(),
            id: "u1".into(),
        }];
        people.reply_to = Some(quote.into());
        assert!(a.set("a|c2", people));
        a.flush();
        let raw = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("secret preview"));
        let b = Drafts::open(Some(path), Some(keys));
        assert_eq!(b.get("a|c1").unwrap().reply_to.as_deref(), Some(quote));
        let c2 = b.get("a|c2").unwrap();
        assert_eq!((c2.picked.len(), c2.reply_to.as_deref()), (1, Some(quote)));
        // Without text, people or quote the draft is gone.
        assert!(b.set("a|c1", draft("")));
        assert!(b.get("a|c1").is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_quote_that_is_too_long_is_dropped_not_cut() {
        let a = Drafts::open(None, None);
        let mut d = draft("text");
        d.reply_to = Some("x".repeat(MAX_REPLY_BYTES + 1));
        a.set("a|c", d);
        assert_eq!(a.get("a|c").unwrap().reply_to, None);
        let mut d = draft("text");
        d.reply_to = Some("x".repeat(MAX_REPLY_BYTES));
        a.set("a|c", d);
        assert_eq!(
            a.get("a|c").unwrap().reply_to.map(|r| r.len()),
            Some(MAX_REPLY_BYTES)
        );
    }

    #[test]
    fn the_limits_hold_and_an_account_can_be_forgotten() {
        let a = Drafts::open(None, None);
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
    fn an_older_copy_of_the_file_is_not_applied() {
        let d = dir("rollback");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        a.set("a|c", draft("first"));
        a.flush();
        let old = std::fs::read(&path).unwrap();
        a.set("a|c", draft("second"));
        a.flush();
        a.set("a|d", draft("third"));
        a.flush();
        assert_eq!(keys.counter(KEY_NAME), Some(3));
        // Normal restart: the newest file opens, nothing lost.
        let b = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!((b.status(), b.len()), (Status::Stored, 2));
        // The disk goes back to the first write: not applied, neutral status.
        std::fs::write(&path, &old).unwrap();
        let c = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!((c.status(), c.len()), (Status::RolledBack, 0));
        assert_eq!(c.status().name(), "rolledback");
        // The next save replaces the old copy; the counter goes on from the keyring's and the
        // notice stays for this run.
        c.set("a|e", draft("fresh"));
        c.flush();
        assert_eq!(c.status(), Status::RolledBack);
        assert_eq!(keys.counter(KEY_NAME), Some(4));
        let e = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!((e.status(), e.len()), (Status::Stored, 1));
        // Restoring the copy from before that save is a rollback again.
        std::fs::write(&path, &old).unwrap();
        assert_eq!(
            Drafts::open(Some(path), Some(keys)).status(),
            Status::RolledBack
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_last_file_cannot_come_back_after_the_drafts_were_emptied() {
        let d = dir("rollback-empty");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        a.set("a|c", draft("x"));
        a.flush();
        let last = std::fs::read(&path).unwrap();
        a.set("a|c", draft(""));
        a.flush();
        assert!(!path.exists());
        std::fs::write(&path, &last).unwrap();
        assert_eq!(
            Drafts::open(Some(path), Some(keys)).status(),
            Status::RolledBack
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_changed_counter_or_a_newer_looking_file_does_not_open() {
        let d = dir("counter-tamper");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        a.set("a|c", draft("x"));
        a.flush();
        let mut bytes = std::fs::read(&path).unwrap();
        // Raise the counter in the header: the associated data no longer matches.
        bytes[15] = 99;
        std::fs::write(&path, &bytes).unwrap();
        let b = Drafts::open(Some(path), Some(keys));
        assert_eq!((b.status(), b.len()), (Status::Unreadable, 0));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_file_of_the_first_format_is_read_once_and_replaced_by_a_counted_one() {
        let d = dir("migrate");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let key = DataKey::generate().unwrap();
        keys.store(
            KEY_NAME,
            &KeyRecord {
                key: key.clone(),
                counter: 0,
            },
        )
        .unwrap();
        let plain = br#"{"v":1,"drafts":{"a|c":{"text":"old format"}}}"#;
        let (nonce, sealed) = key.seal(MAGIC_V1, plain).unwrap();
        let mut file = MAGIC_V1.to_vec();
        file.extend_from_slice(&nonce);
        file.extend_from_slice(&sealed);
        std::fs::write(&path, &file).unwrap();
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(
            (a.status(), a.get("a|c").unwrap().text.as_str()),
            (Status::Stored, "old format")
        );
        a.set("a|d", draft("new"));
        a.flush();
        assert!(std::fs::read(&path).unwrap().starts_with(MAGIC));
        assert_eq!(keys.counter(KEY_NAME), Some(1));
        assert_eq!(
            Drafts::open(Some(path.clone()), Some(keys.clone())).len(),
            2
        );
        // The old file put back after the migration is an older copy.
        std::fs::write(&path, &file).unwrap();
        assert_eq!(
            Drafts::open(Some(path), Some(keys)).status(),
            Status::RolledBack
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_rotation_gives_a_new_key_and_the_old_one_opens_nothing() {
        let d = dir("rotate");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        a.set("a|c", draft("rotate me, secret"));
        a.flush();
        let old_file = std::fs::read(&path).unwrap();
        let old_key = keys.load(KEY_NAME).unwrap().unwrap();
        a.rotate_key().unwrap();
        let new_key = keys.load(KEY_NAME).unwrap().unwrap();
        assert_ne!(old_key.key.to_hex().as_str(), new_key.key.to_hex().as_str());
        assert!(keys.load(NEXT_KEY_NAME).unwrap().is_none());
        assert_eq!(new_key.counter, 2);
        let new_file = std::fs::read(&path).unwrap();
        assert_ne!(old_file, new_file);
        assert!(
            open(&old_key.key, &new_file).is_none(),
            "the old key opens nothing"
        );
        assert!(open(&new_key.key, &new_file).is_some());
        assert!(!String::from_utf8_lossy(&new_file).contains("secret"));
        // The old file does not come back: its counter is below the keyring's (and the old
        // key is gone anyway).
        std::fs::write(&path, &old_file).unwrap();
        assert_ne!(
            Drafts::open(Some(path.clone()), Some(keys.clone())).status(),
            Status::Stored
        );
        std::fs::write(&path, &new_file).unwrap();
        // A normal restart and a further save work.
        let b = Drafts::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(b.get("a|c").unwrap().text, "rotate me, secret");
        b.set("a|d", draft("more"));
        b.flush();
        assert_eq!(Drafts::open(Some(path), Some(keys)).len(), 2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_rotation_cut_off_at_any_point_is_finished_or_taken_back_at_the_next_start() {
        // State 1: only the next key exists. State 2: the file is under the new key, the key
        // entry is still the old one. State 3: done except the next key's removal.
        for state in 1..=3 {
            let d = dir(&format!("rotate-crash-{state}"));
            let path = d.join("drafts.bin");
            let keys = Arc::new(MemoryKeyStore::default());
            let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
            a.set("a|c", draft("keep"));
            a.flush();
            let old = keys.load(KEY_NAME).unwrap().unwrap();
            let fresh = KeyRecord {
                key: DataKey::generate().unwrap(),
                counter: old.counter + 1,
            };
            keys.store(NEXT_KEY_NAME, &fresh).unwrap();
            if state >= 2 {
                let plain = br#"{"v":1,"drafts":{"a|c":{"text":"keep"}}}"#;
                std::fs::write(&path, seal(&fresh.key, fresh.counter, plain).unwrap()).unwrap();
            }
            if state == 3 {
                keys.store(KEY_NAME, &fresh).unwrap();
            }
            let b = Drafts::open(Some(path.clone()), Some(keys.clone()));
            assert_eq!(b.get("a|c").unwrap().text, "keep", "state {state}");
            assert_eq!(b.status(), Status::Stored, "state {state}");
            assert!(keys.load(NEXT_KEY_NAME).unwrap().is_none(), "state {state}");
            let now = keys.load(KEY_NAME).unwrap().unwrap();
            assert_eq!(
                now.key.to_hex().as_str() == fresh.key.to_hex().as_str(),
                state >= 2,
                "state {state}"
            );
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn rotation_needs_a_keyring_and_a_place_to_store() {
        let a = Drafts::open(None, None);
        assert_eq!(a.rotate_key(), Err(RotateError::NotStored));
        let d = dir("rotate-down");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        a.set("a|c", draft("x"));
        a.flush();
        let before = std::fs::read(&path).unwrap();
        keys.down.store(true, Ordering::SeqCst);
        assert_eq!(a.rotate_key(), Err(RotateError::Failed));
        keys.down.store(false, Ordering::SeqCst);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // With no drafts the rotation removes the file and still renews the key.
        a.set("a|c", draft(""));
        a.flush();
        a.rotate_key().unwrap();
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn forgetting_the_memory_keeps_the_file_and_the_next_start_reads_it() {
        let d = dir("forget");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        a.set("a|c", draft("kept"));
        a.forget_memory();
        assert_eq!(a.len(), 0);
        assert!(path.exists());
        assert_eq!(
            Drafts::open(Some(path), Some(keys))
                .get("a|c")
                .unwrap()
                .text,
            "kept"
        );
        a.reload();
        assert_eq!(a.get("a|c").unwrap().text, "kept");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn destroy_removes_the_file_and_the_key() {
        let d = dir("destroy");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        a.set("a|c", draft("x"));
        a.flush();
        assert!(keys.counter(KEY_NAME).is_some() && path.exists());
        a.destroy();
        assert!(keys.counter(KEY_NAME).is_none() && !path.exists());
        assert!(a.get("a|c").is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_keys_name_the_conversations_with_a_draft() {
        let a = Drafts::open(None, None);
        assert!(a.keys().is_empty());
        a.set("a|c1", draft("x"));
        a.set("a|c2", draft("y"));
        let mut k = a.keys();
        k.sort();
        assert_eq!(k, ["a|c1", "a|c2"]);
        assert!(a.has("a|c1"));
        a.set("a|c1", draft(" "));
        assert_eq!(a.keys(), ["a|c2"]);
        assert!(!a.has("a|c1"));
    }

    /// The panic lock: destroyed, then locked; the unlock finds nothing,
    /// and a new draft gets a new key and a new file.
    #[test]
    fn destroyed_at_the_lock_comes_back_empty_and_works_again() {
        let d = dir("destroy-lock");
        let path = d.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = Drafts::open(Some(path.clone()), Some(keys.clone()));
        a.set("a|c", draft("x"));
        a.flush();
        a.destroy();
        a.lock_keys();
        assert!(a.is_locked() && !path.exists() && keys.counter(KEY_NAME).is_none());
        a.unlock();
        assert_eq!((a.status(), a.len()), (Status::Stored, 0));
        a.set("a|c", draft("new"));
        a.flush();
        let b = Drafts::open(Some(path), Some(keys));
        assert_eq!(b.get("a|c").unwrap().text, "new");
        let _ = std::fs::remove_dir_all(d);
    }
}
