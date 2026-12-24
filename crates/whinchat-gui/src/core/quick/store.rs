//! The encrypted file of the quick-access data (`quick.bin`), made like `drafts.bin`:
//! XChaCha20-Poly1305 with a random 256-bit key in the system keyring (entry `whinchat` /
//! `cache:quick-v1`), a magic number as associated data, mode 0600, written atomically.
//!
//! Beyond what the drafts do, the store
//! - protects against a rollback: the keyring record carries the generation number of the
//!   last write and a file with a lower one is not read (`Status::RolledBack`; the lists
//!   start empty),
//! - can change its key (`rotate_key`) without a moment in which the data could be lost:
//!   the new key is put into the keyring under a second name first, the file is rewritten
//!   with it, and only then it takes the place of the old one. A start that finds the file
//!   sealed with the second key finishes the change.
//!
//! Without a keyring nothing is written; the lists stay in memory until the program ends.
//! A file that does not open (lost key, altered) is never read as plain text and is
//! replaced by the next save.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::data::QuickData;
use crate::core::cache::{DataKey, KeyRecord, KeyStore};
use crate::core::fsutil;

pub(crate) const MAGIC: &[u8; 8] = b"WCQUICK1";
const NONCE_BYTES: usize = 24;
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// The name of the entry in the key store.
pub const KEY_NAME: &str = "quick-v1";
/// The entry that holds the new key while the key is being changed.
pub const NEXT_KEY_NAME: &str = "quick-v1-next";

#[derive(Serialize, Deserialize)]
struct File {
    v: u32,
    /// Grows with every write; the keyring remembers the last one.
    generation: u64,
    data: QuickData,
}

/// How the data is kept, as the interface shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Sealed on disk, the key in the keyring.
    Stored,
    /// In memory only: no keyring (or no place to store).
    Memory,
    /// The file could not be opened; it is replaced by the next save.
    Unreadable,
    /// The file is older than the last write the keyring knows of; it was dropped.
    RolledBack,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Memory => "memory",
            Self::Unreadable => "unreadable",
            Self::RolledBack => "rolled-back",
        }
    }
}

fn seal(key: &DataKey, plain: &[u8]) -> Option<Vec<u8>> {
    let (nonce, sealed) = key.seal(MAGIC, plain)?;
    let mut out = Vec::with_capacity(MAGIC.len() + NONCE_BYTES + sealed.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Some(out)
}

fn open(key: &DataKey, bytes: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let rest = bytes.strip_prefix(MAGIC.as_slice())?;
    if rest.len() < NONCE_BYTES + 16 {
        return None;
    }
    let (nonce, sealed) = rest.split_at(NONCE_BYTES);
    key.open(MAGIC, &nonce.try_into().ok()?, sealed)
}

fn parse(plain: &[u8]) -> Option<File> {
    let mut f: File = serde_json::from_slice(plain)
        .ok()
        .filter(|f: &File| f.v == 1)?;
    f.data.sanitize();
    Some(f)
}

struct Inner {
    data: QuickData,
    dirty: bool,
    key: Option<DataKey>,
    status: Status,
    generation: u64,
    /// The panic lock is on: nothing is in memory and nothing is written.
    locked: bool,
    /// A file exists but the keyring did not answer: it was not read, so nothing is written
    /// over it. Every access tries to read it again.
    blocked: bool,
    /// A file was set aside this run because its key did not open it: no new key is made under
    /// the same name (it would replace the old one, which may only be out of sight).
    set_aside: bool,
}

pub struct QuickStore {
    path: Option<PathBuf>,
    keys: Option<Arc<dyn KeyStore>>,
    inner: Mutex<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl QuickStore {
    /// Opens the store at `path` (`None`: memory only).
    pub fn open(path: Option<PathBuf>, keys: Option<Arc<dyn KeyStore>>) -> Self {
        let mut inner = Inner {
            data: QuickData::default(),
            dirty: false,
            key: None,
            status: Status::Memory,
            generation: 0,
            locked: false,
            blocked: false,
            set_aside: false,
        };
        if let (Some(p), Some(k)) = (&path, &keys) {
            Self::load(&mut inner, p, k.as_ref());
        }
        Self {
            path,
            keys,
            inner: Mutex::new(inner),
        }
    }

    fn load(inner: &mut Inner, path: &std::path::Path, keys: &dyn KeyStore) {
        let Ok(record) = keys.load(KEY_NAME) else {
            inner.blocked = std::fs::symlink_metadata(path).is_ok();
            return;
        };
        inner.status = Status::Stored;
        let mut record = record;
        if let Some(bytes) = fsutil::read_bytes_bounded(path, MAX_FILE_BYTES) {
            // The key of the file, or the new key of a change that did not finish.
            let next = keys.load(NEXT_KEY_NAME).ok().flatten();
            let attempt = |r: &KeyRecord| open(&r.key, &bytes).and_then(|p| parse(&p));
            let found = record
                .as_ref()
                .and_then(|r| attempt(r).map(|f| (f, false)))
                .or_else(|| next.as_ref().and_then(|r| attempt(r).map(|f| (f, true))));
            if let Some((file, used_next)) = found {
                if used_next {
                    // Finish the change: the new key takes its place.
                    let r = next.clone().expect("the second key opened the file");
                    let promoted = KeyRecord {
                        key: r.key,
                        counter: record
                            .as_ref()
                            .map_or(0, |o| o.counter)
                            .max(file.generation),
                    };
                    if keys.store(KEY_NAME, &promoted).is_ok() {
                        let _ = keys.delete(NEXT_KEY_NAME);
                    }
                    record = Some(promoted);
                }
                let known = record.as_ref().map_or(0, |r| r.counter);
                if file.generation < known {
                    inner.status = Status::RolledBack;
                    inner.generation = known;
                } else {
                    inner.data = file.data;
                    inner.generation = file.generation;
                }
            } else {
                // Set aside, not written over: the key may come back.
                inner.status = Status::Unreadable;
                inner.set_aside = true;
                crate::core::profilecheck::move_aside(path);
            }
        } else if std::fs::symlink_metadata(path).is_ok() {
            // There but not readable (no permission, too big): never written over; a later
            // read (before the next write) may work.
            inner.status = Status::Unreadable;
            inner.blocked = true;
        } else if let Some(r) = &record {
            // No file: whatever was there is gone, the count goes on.
            inner.generation = r.counter;
        }
        inner.key = record.map(|r| r.key);
    }

    /// Reads the file again when the keyring did not answer before. `false` while it still does
    /// not: the caller changes and writes nothing.
    fn unblocked(&self, inner: &mut Inner) -> bool {
        if !inner.blocked {
            return true;
        }
        let (Some(path), Some(keys)) = (&self.path, &self.keys) else {
            return true;
        };
        let mut fresh = Inner {
            data: QuickData::default(),
            dirty: false,
            key: None,
            status: Status::Memory,
            generation: 0,
            locked: false,
            blocked: false,
            set_aside: false,
        };
        Self::load(&mut fresh, path, keys.as_ref());
        if fresh.blocked {
            return false;
        }
        fresh.set_aside |= inner.set_aside;
        *inner = fresh;
        true
    }

    /// The data is kept in a file under a key of the keyring (not only in memory).
    pub fn persistent(&self) -> bool {
        self.path.is_some() && self.keys.is_some()
    }

    pub fn status(&self) -> Status {
        lock(&self.inner).status
    }

    /// Reads the data.
    pub fn read<R>(&self, f: impl FnOnce(&QuickData) -> R) -> R {
        f(&lock(&self.inner).data)
    }

    /// Changes the data; `f` says whether it did change anything.
    pub fn edit<R>(&self, f: impl FnOnce(&mut QuickData) -> (R, bool)) -> R {
        let mut inner = lock(&self.inner);
        if inner.locked || !self.unblocked(&mut inner) {
            // Locked (or the file not readable yet): the change is not kept (the interface shows only the lock screen).
            return f(&mut QuickData::default()).0;
        }
        let (r, changed) = f(&mut inner.data);
        inner.dirty |= changed;
        r
    }

    /// Writes the data when it changed. A failure keeps it in memory.
    pub fn flush(&self) {
        let (Some(path), Some(keys)) = (&self.path, &self.keys) else {
            return;
        };
        let mut inner = lock(&self.inner);
        if inner.locked || !self.unblocked(&mut inner) || !inner.dirty {
            return;
        }
        if inner.key.is_none() && !Self::ensure_key(&mut inner, keys.as_ref()) {
            return;
        }
        let Some(key) = inner.key.clone() else { return };
        if inner.data.is_empty() {
            let _ = std::fs::remove_file(path);
            // The removal counts as a write: a copy of the last file must not come back as "newer".
            inner.generation += 1;
            let _ = keys.store(
                KEY_NAME,
                &KeyRecord {
                    key,
                    counter: inner.generation,
                },
            );
            inner.dirty = false;
            inner.status = Status::Stored;
            return;
        }
        let generation = inner.generation + 1;
        let file = File {
            v: 1,
            generation,
            data: inner.data.clone(),
        };
        let plain = Zeroizing::new(serde_json::to_vec(&file).unwrap_or_default());
        let written = seal(&key, &plain)
            .is_some_and(|bytes| fsutil::write_private_atomic(path, &bytes).is_ok());
        if !written {
            inner.status = Status::Memory;
            return;
        }
        inner.generation = generation;
        inner.dirty = false;
        inner.status = Status::Stored;
        // The counter follows the file: a crash in between leaves the file ahead, never behind.
        let _ = keys.store(
            KEY_NAME,
            &KeyRecord {
                key,
                counter: generation,
            },
        );
    }

    fn ensure_key(inner: &mut Inner, keys: &dyn KeyStore) -> bool {
        match keys.load(KEY_NAME) {
            Ok(Some(r)) => {
                inner.generation = inner.generation.max(r.counter);
                inner.key = Some(r.key);
                true
            }
            // A new key would replace the set-aside file's key: kept in memory.
            Ok(None) if inner.set_aside => {
                inner.status = Status::Memory;
                false
            }
            Ok(None) => {
                let Some(fresh) = DataKey::generate() else {
                    inner.status = Status::Memory;
                    return false;
                };
                let record = KeyRecord {
                    key: fresh.clone(),
                    counter: inner.generation,
                };
                if keys.store(KEY_NAME, &record).is_err() {
                    inner.status = Status::Memory;
                    return false;
                }
                inner.key = Some(fresh);
                true
            }
            Err(_) => {
                inner.status = Status::Memory;
                false
            }
        }
    }

    /// The panic lock: writes what changed, then drops the data and the key from memory.
    /// Without a file and a keyring the data exists nowhere else and stays.
    pub fn lock_keys(&self) {
        if self.path.is_none() || self.keys.is_none() {
            return;
        }
        self.flush();
        let mut inner = lock(&self.inner);
        // What could not be written stays (the lock screen covers the window): forgetting it
        // would lose it.
        if inner.dirty {
            return;
        }
        inner.data = QuickData::default();
        inner.dirty = false;
        inner.key = None;
        inner.locked = true;
    }

    /// Reads the file again after [`lock_keys`](Self::lock_keys).
    pub fn unlock(&self) {
        let (Some(path), Some(keys)) = (&self.path, &self.keys) else {
            return;
        };
        let mut inner = lock(&self.inner);
        if !inner.locked {
            return;
        }
        let mut fresh = Inner {
            data: QuickData::default(),
            dirty: false,
            key: None,
            status: Status::Memory,
            generation: 0,
            locked: false,
            blocked: false,
            set_aside: false,
        };
        Self::load(&mut fresh, path, keys.as_ref());
        fresh.set_aside |= inner.set_aside;
        *inner = fresh;
    }

    /// Seals the data under a new key. `true` when the new key is in use (also when there
    /// is no file yet); `false` when nothing changed (no keyring, or a step failed before
    /// the file was rewritten).
    pub fn rotate_key(&self) -> bool {
        let (Some(path), Some(keys)) = (&self.path, &self.keys) else {
            return false;
        };
        let mut inner = lock(&self.inner);
        if inner.locked || !self.unblocked(&mut inner) || inner.set_aside {
            return false;
        }
        if inner.key.is_none() && !Self::ensure_key(&mut inner, keys.as_ref()) {
            return false;
        }
        let Some(fresh) = DataKey::generate() else {
            return false;
        };
        let generation = inner.generation + 1;
        // 1. The new key is safe in the keyring before anything is sealed with it.
        if keys
            .store(
                NEXT_KEY_NAME,
                &KeyRecord {
                    key: fresh.clone(),
                    counter: generation,
                },
            )
            .is_err()
        {
            return false;
        }
        // 2. The file under the new key (nothing to rewrite when there is no data).
        if !inner.data.is_empty() {
            let file = File {
                v: 1,
                generation,
                data: inner.data.clone(),
            };
            let plain = Zeroizing::new(serde_json::to_vec(&file).unwrap_or_default());
            let written = seal(&fresh, &plain)
                .is_some_and(|bytes| fsutil::write_private_atomic(path, &bytes).is_ok());
            if !written {
                let _ = keys.delete(NEXT_KEY_NAME);
                return false;
            }
        }
        inner.key = Some(fresh.clone());
        inner.generation = generation;
        inner.dirty = false;
        inner.status = Status::Stored;
        // 3. The new key takes the place of the old one. If this fails the second entry
        // stays and the next start finishes the change; the next flush tries again.
        let promoted = keys
            .store(
                KEY_NAME,
                &KeyRecord {
                    key: fresh,
                    counter: generation,
                },
            )
            .is_ok();
        if promoted {
            let _ = keys.delete(NEXT_KEY_NAME);
        } else {
            inner.dirty = !inner.data.is_empty();
        }
        true
    }

    /// Forgets everything: the data, the file and the keys in the keyring.
    pub fn destroy(&self) {
        let mut inner = lock(&self.inner);
        inner.data = QuickData::default();
        inner.dirty = false;
        inner.key = None;
        inner.generation = 0;
        inner.set_aside = false;
        if let Some(p) = &self.path {
            let _ = std::fs::remove_file(p);
        }
        if let Some(keys) = &self.keys {
            let _ = keys.delete(KEY_NAME);
            let _ = keys.delete(NEXT_KEY_NAME);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::core::cache::{KeyStoreError, MemoryKeyStore};

    fn dir(name: &str) -> crate::core::settings::TempDir {
        crate::core::settings::temp_dir(&format!("quick-{name}"))
    }

    fn put(s: &QuickStore, name: &str) {
        s.edit(|d| {
            (
                d.snippet_save("", &format!("id-{name}"), name, "", "text")
                    .unwrap(),
                true,
            )
        });
    }

    fn names(s: &QuickStore) -> Vec<String> {
        s.read(|d| {
            d.snippets_matching("")
                .iter()
                .map(|x| x.name.clone())
                .collect()
        })
    }

    #[test]
    fn data_survives_a_restart_and_the_file_holds_no_plain_text() {
        let d = dir("roundtrip");
        let path = d.join("quick.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(a.status(), Status::Stored);
        put(&a, "SecretSnippetName");
        a.edit(|d| {
            (
                d.later_set("acct", "conv-x", None, "Private Title", 0, 1)
                    .unwrap(),
                true,
            )
        });
        a.flush();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(MAGIC));
        let lossy = String::from_utf8_lossy(&bytes).to_string();
        assert!(!lossy.contains("Secret") && !lossy.contains("Private") && !lossy.contains("acct"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let b = QuickStore::open(Some(path), Some(keys));
        assert_eq!(names(&b), ["SecretSnippetName"]);
        assert_eq!(b.read(|d| d.later.len()), 1);
        assert_eq!(b.status(), Status::Stored);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn without_a_keyring_nothing_reaches_the_disk() {
        let d = dir("nokeyring");
        let path = d.join("quick.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        keys.down.store(true, Ordering::SeqCst);
        let a = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(a.status(), Status::Memory);
        put(&a, "kept");
        a.flush();
        assert!(!path.exists());
        assert!(!a.rotate_key());
        assert_eq!(names(&a), ["kept"]);
        keys.down.store(false, Ordering::SeqCst);
        put(&a, "kept two");
        a.flush();
        assert!(path.exists());
        assert_eq!(a.status(), Status::Stored);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_altered_file_a_foreign_file_and_a_lost_key_do_not_open() {
        let d = dir("tamper");
        let path = d.join("quick.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        put(&a, "one");
        a.flush();
        let good = std::fs::read(&path).unwrap();
        let mut bad = good.clone();
        *bad.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &bad).unwrap();
        let b = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!((b.status(), names(&b).len()), (Status::Unreadable, 0));
        std::fs::write(&path, br#"{"v":1,"generation":1,"data":{}}"#).unwrap();
        assert_eq!(
            QuickStore::open(Some(path.clone()), Some(keys.clone())).status(),
            Status::Unreadable
        );
        std::fs::write(&path, b"WCQUICK1short").unwrap();
        assert_eq!(
            QuickStore::open(Some(path.clone()), Some(keys.clone())).status(),
            Status::Unreadable
        );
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
            QuickStore::open(Some(path.clone()), Some(other)).status(),
            Status::Unreadable
        );
        // The next save replaces the file that did not open.
        put(&b, "two");
        b.flush();
        assert_eq!(b.status(), Status::Stored);
        assert_eq!(names(&QuickStore::open(Some(path), Some(keys))), ["two"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_old_copy_of_the_file_is_not_read() {
        let d = dir("rollback");
        let path = d.join("quick.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        put(&a, "first");
        a.flush();
        let old = std::fs::read(&path).unwrap();
        put(&a, "second");
        a.flush();
        std::fs::write(&path, &old).unwrap();
        let b = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(b.status(), Status::RolledBack);
        assert!(names(&b).is_empty());
        // New data is written on top of the count the keyring knows.
        put(&b, "third");
        b.flush();
        assert_eq!(b.status(), Status::Stored);
        let c = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(names(&c), ["third"]);
        // Removing the file is a deletion, not a rollback.
        std::fs::remove_file(&path).unwrap();
        let e = QuickStore::open(Some(path), Some(keys));
        assert_eq!((e.status(), names(&e).len()), (Status::Stored, 0));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn rotating_the_key_keeps_the_data_and_changes_the_ciphertext() {
        let d = dir("rotate");
        let path = d.join("quick.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        put(&a, "kept");
        a.flush();
        let before = std::fs::read(&path).unwrap();
        let old_key = keys
            .load(KEY_NAME)
            .unwrap()
            .unwrap()
            .key
            .to_hex()
            .to_string();
        assert!(a.rotate_key());
        let after = std::fs::read(&path).unwrap();
        assert_ne!(before, after);
        let new_key = keys
            .load(KEY_NAME)
            .unwrap()
            .unwrap()
            .key
            .to_hex()
            .to_string();
        assert_ne!(old_key, new_key);
        assert!(keys.load(NEXT_KEY_NAME).unwrap().is_none());
        assert_eq!(
            names(&QuickStore::open(Some(path.clone()), Some(keys.clone()))),
            ["kept"]
        );
        // The old key no longer opens the file.
        let stale = Arc::new(MemoryKeyStore::default());
        stale
            .store(
                KEY_NAME,
                &KeyRecord {
                    key: DataKey::from_hex(&old_key).unwrap(),
                    counter: 0,
                },
            )
            .unwrap();
        assert_eq!(
            QuickStore::open(Some(path.clone()), Some(stale)).status(),
            Status::Unreadable
        );
        // Writing goes on with the new key.
        put(&a, "more");
        a.flush();
        assert_eq!(names(&QuickStore::open(Some(path), Some(keys))).len(), 2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn rotating_without_data_only_changes_the_key() {
        let d = dir("rotate-empty");
        let path = d.join("quick.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        assert!(a.rotate_key());
        assert!(!path.exists());
        assert!(keys.load(KEY_NAME).unwrap().is_some());
        put(&a, "x");
        a.flush();
        assert_eq!(names(&QuickStore::open(Some(path), Some(keys))), ["x"]);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A key store that refuses to write one entry once the switch is set.
    struct Flaky {
        inner: MemoryKeyStore,
        fail_on: &'static str,
        armed: AtomicBool,
    }

    impl KeyStore for Flaky {
        fn load(&self, a: &str) -> Result<Option<KeyRecord>, KeyStoreError> {
            self.inner.load(a)
        }
        fn store(&self, a: &str, r: &KeyRecord) -> Result<(), KeyStoreError> {
            if a == self.fail_on && self.armed.load(Ordering::SeqCst) {
                return Err(KeyStoreError::Unavailable);
            }
            self.inner.store(a, r)
        }
        fn delete(&self, a: &str) -> Result<(), KeyStoreError> {
            self.inner.delete(a)
        }
    }

    #[test]
    fn a_change_of_key_that_stops_halfway_loses_nothing() {
        // The keyring refuses the final step: the file already carries the new key.
        let d = dir("rotate-crash");
        let path = d.join("quick.bin");
        let keys = Arc::new(Flaky {
            inner: MemoryKeyStore::default(),
            fail_on: KEY_NAME,
            armed: AtomicBool::new(false),
        });
        let a = QuickStore::open(Some(path.clone()), Some(keys.clone() as Arc<dyn KeyStore>));
        put(&a, "kept");
        a.flush();
        keys.armed.store(true, Ordering::SeqCst);
        assert!(a.rotate_key());
        assert!(keys.load(NEXT_KEY_NAME).unwrap().is_some());
        // A restart finds the file sealed with the second key and finishes the change.
        keys.armed.store(false, Ordering::SeqCst);
        let b = QuickStore::open(Some(path.clone()), Some(keys.clone() as Arc<dyn KeyStore>));
        assert_eq!(
            (b.status(), names(&b)),
            (Status::Stored, vec!["kept".to_string()])
        );
        assert!(keys.load(NEXT_KEY_NAME).unwrap().is_none());
        assert_eq!(
            names(&QuickStore::open(
                Some(path.clone()),
                Some(keys.clone() as Arc<dyn KeyStore>)
            )),
            ["kept"]
        );
        // The keyring refuses the second entry: nothing changed.
        let keys2 = Arc::new(Flaky {
            inner: MemoryKeyStore::default(),
            fail_on: NEXT_KEY_NAME,
            armed: AtomicBool::new(false),
        });
        let path2 = d.join("quick2.bin");
        let c = QuickStore::open(
            Some(path2.clone()),
            Some(keys2.clone() as Arc<dyn KeyStore>),
        );
        put(&c, "again");
        c.flush();
        let before = std::fs::read(&path2).unwrap();
        keys2.armed.store(true, Ordering::SeqCst);
        assert!(!c.rotate_key());
        assert_eq!(before, std::fs::read(&path2).unwrap());
        assert_eq!(
            names(&QuickStore::open(
                Some(path2),
                Some(keys2 as Arc<dyn KeyStore>)
            )),
            ["again"]
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_panic_lock_drops_the_lists_and_unlocking_reads_them_again() {
        let d = dir("lock");
        let path = d.join("quick.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        put(&a, "before");
        // The lock writes what changed first.
        a.lock_keys();
        assert!(names(&a).is_empty());
        let sealed = std::fs::read(&path).unwrap();
        // Locked: a change is not kept and nothing is written.
        put(&a, "while locked");
        a.flush();
        assert!(names(&a).is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), sealed);
        a.unlock();
        assert_eq!(names(&a), ["before"]);
        assert_eq!(a.status(), Status::Stored);
        // Without a keyring the lists exist nowhere else: the lock keeps them.
        let b = QuickStore::open(None, None);
        put(&b, "memory only");
        b.lock_keys();
        assert_eq!(names(&b), ["memory only"]);
        // Nor does a list that could not be written go.
        keys.down.store(true, Ordering::SeqCst);
        let c = QuickStore::open(Some(d.join("other.bin")), Some(keys));
        put(&c, "unwritten");
        c.lock_keys();
        assert_eq!(names(&c), ["unwritten"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn destroy_removes_the_file_and_the_keys() {
        let d = dir("destroy");
        let path = d.join("quick.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        put(&a, "x");
        a.flush();
        assert!(path.exists() && keys.counter(KEY_NAME).is_some());
        a.destroy();
        assert!(!path.exists() && keys.counter(KEY_NAME).is_none());
        assert!(names(&a).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn emptying_the_lists_removes_the_file() {
        let d = dir("empty");
        let path = d.join("quick.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = QuickStore::open(Some(path.clone()), Some(keys));
        put(&a, "x");
        a.flush();
        assert!(path.exists());
        a.edit(|d| (d.snippet_remove("id-x"), true));
        a.flush();
        assert!(!path.exists());
    }

    #[test]
    fn a_file_without_abbreviations_opens_unchanged_and_keeps_one_after_a_write() {
        let d = dir("old-format");
        let path = d.join("quick.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let key = DataKey::generate().unwrap();
        keys.store(
            KEY_NAME,
            &KeyRecord {
                key: key.clone(),
                counter: 3,
            },
        )
        .unwrap();
        // The file as a build before abbreviations wrote it.
        let json = r#"{"v":1,"generation":3,"data":{"later":[],"bookmarks":[],"snippets":[{"id":"s1","name":"Sig","text":"Regards, {me}"},{"id":"s2","name":"Bye","text":"Bye"}]}}"#;
        std::fs::write(&path, seal(&key, json.as_bytes()).unwrap()).unwrap();
        let a = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(a.status(), Status::Stored);
        let all = |s: &QuickStore| {
            s.read(|d| {
                d.snippets
                    .iter()
                    .map(|x| (x.id.clone(), x.name.clone(), x.abbr.clone(), x.text.clone()))
                    .collect::<Vec<_>>()
            })
        };
        let s = |v: &str| v.to_string();
        assert_eq!(
            all(&a),
            [
                (s("s1"), s("Sig"), s(""), s("Regards, {me}")),
                (s("s2"), s("Bye"), s(""), s("Bye"))
            ]
        );
        a.edit(|d| {
            (
                d.snippet_save("s1", "", "Sig", "sig", "Regards, {me}"),
                true,
            )
        })
        .unwrap();
        a.flush();
        let b = QuickStore::open(Some(path), Some(keys));
        assert_eq!(b.status(), Status::Stored);
        assert_eq!(
            all(&b),
            [
                (s("s1"), s("Sig"), s("sig"), s("Regards, {me}")),
                (s("s2"), s("Bye"), s(""), s("Bye"))
            ]
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_write_that_stops_halfway_loses_nothing() {
        let d = dir("halfway");
        let path = d.join("quick.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        put(&a, "kept");
        a.flush();
        let good = std::fs::read(&path).unwrap();
        // A crash before the rename: half a new file lies beside the old one (of another
        // process), the old one is untouched.
        let tmp = d.join("quick.bin.1-0.tmp");
        std::fs::write(&tmp, &good[..good.len() / 2]).unwrap();
        let b = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(
            (b.status(), names(&b)),
            (Status::Stored, vec!["kept".to_string()])
        );
        put(&b, "more");
        b.flush();
        assert_eq!(b.status(), Status::Stored);
        // A crash after the rename but before the keyring learnt the new count: the file is
        // one generation ahead, which is no rollback, and its data is read.
        let record = keys.load(KEY_NAME).unwrap().unwrap();
        keys.store(
            KEY_NAME,
            &KeyRecord {
                key: record.key,
                counter: record.counter - 1,
            },
        )
        .unwrap();
        let c = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(c.status(), Status::Stored);
        assert_eq!(names(&c), ["kept", "more"]);
        put(&c, "third");
        c.flush();
        assert_eq!(
            keys.load(KEY_NAME).unwrap().unwrap().counter,
            record.counter + 1
        );
        assert_eq!(
            names(&QuickStore::open(Some(path), Some(keys))),
            ["kept", "more", "third"]
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_file_with_hostile_content_is_cut_down_when_it_opens() {
        let d = dir("hostile");
        let path = d.join("quick.bin");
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
        let json = format!(
            r#"{{"v":1,"generation":1,"data":{{"later":[{{"account":"a","conv":"c","title":"{}"}},{{"account":"","conv":"c"}}],"snippets":[{{"id":"1","name":"","text":"x"}}],"unknown":5}},"extra":1}}"#,
            "t".repeat(10_000)
        );
        std::fs::write(&path, seal(&key, json.as_bytes()).unwrap()).unwrap();
        let a = QuickStore::open(Some(path), Some(keys));
        assert_eq!(a.status(), Status::Stored);
        assert_eq!(
            a.read(|d| (
                d.later.len(),
                d.snippets.len(),
                d.later[0].title.chars().count()
            )),
            (1, 0, 200)
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn while_a_file_is_set_aside_no_new_key_replaces_its_own() {
        let d = dir("aside-key");
        let path = d.join("quick.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        put(&a, "one");
        a.flush();
        keys.delete(KEY_NAME).unwrap();
        let b = QuickStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(b.status(), Status::Unreadable);
        assert_eq!(crate::core::profilecheck::asides_of(&path).len(), 1);
        put(&b, "two");
        b.flush();
        assert!(!b.rotate_key());
        // No key under the name (it would replace the old one) and no file: kept in memory.
        assert!(keys.load(KEY_NAME).unwrap().is_none() && !path.exists());
        assert_eq!(
            (b.status(), names(&b)),
            (Status::Memory, vec!["two".to_string()])
        );
        let _ = std::fs::remove_dir_all(d);
    }
}
