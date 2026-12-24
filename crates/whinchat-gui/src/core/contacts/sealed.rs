//! The contact book on disk: sealed like the drafts (XChaCha20-Poly1305, a random key in the
//! system keyring under `cache:contacts-v1`, a private file `contacts.bin`). The magic number is
//! the associated data. Without a keyring nothing is written and the book lives in memory;
//! a file that does not open is left alone until the person changes the book (then it is
//! replaced), and it is never read as plain text.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use zeroize::Zeroizing;

use super::book::Book;
use crate::core::cache::{DataKey, KeyRecord, KeyStore};
use crate::core::fsutil;

pub(crate) const MAGIC: &[u8; 8] = b"WCCONTA1";
const NONCE_BYTES: usize = 24;
const KEY_NAME: &str = "contacts-v1";
/// The new key of a key change that did not finish (the next start takes it over).
const NEXT_KEY_NAME: &str = "contacts-v1-next";
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// How the book is kept, as the interface shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Stored,
    /// In memory only: no keyring, or nowhere to store.
    Memory,
    /// The file could not be opened (lost key, altered file); the next change replaces it.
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

struct Inner {
    book: Book,
    key: Option<DataKey>,
    status: Status,
    /// The panic lock is on: nothing is in memory and nothing is written.
    locked: bool,
    /// A file exists but the keyring did not answer: it was not read, so nothing is written
    /// over it. Every access tries to read it again.
    blocked: bool,
    /// A file was set aside this run because its key did not open it: no new key is made under
    /// the same name (it would replace the old one, which may only be out of sight).
    set_aside: bool,
}

pub struct ContactStore {
    path: Option<PathBuf>,
    keys: Option<Arc<dyn KeyStore>>,
    inner: Mutex<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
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

impl ContactStore {
    /// Opens the book at `path` (`None`: memory only).
    pub fn open(path: Option<PathBuf>, keys: Option<Arc<dyn KeyStore>>) -> Self {
        let mut inner = Inner {
            book: Book::default(),
            key: None,
            status: Status::Memory,
            locked: false,
            blocked: false,
            set_aside: false,
        };
        if let (Some(p), Some(keys)) = (&path, &keys) {
            Self::load(&mut inner, p, keys.as_ref());
        }
        Self {
            path,
            keys,
            inner: Mutex::new(inner),
        }
    }

    /// Reads the file with the key of the keyring (or the new key of a change that did not
    /// finish, which then takes the place of the old one).
    fn load(inner: &mut Inner, path: &std::path::Path, keys: &dyn KeyStore) {
        let Ok(record) = keys.load(KEY_NAME) else {
            inner.blocked = std::fs::symlink_metadata(path).is_ok();
            return;
        };
        let mut key = record.as_ref().map(|r| r.key.clone());
        inner.status = Status::Stored;
        if let Some(bytes) = fsutil::read_bytes_bounded(path, MAX_FILE_BYTES) {
            let try_key = |k: &DataKey| open(k, &bytes).and_then(|plain| Book::from_slice(&plain));
            let mut opened = key.as_ref().and_then(try_key);
            if opened.is_none()
                && let Ok(Some(next)) = keys.load(NEXT_KEY_NAME)
                && let Some(book) = try_key(&next.key)
            {
                if keys.store(KEY_NAME, &next).is_ok() {
                    let _ = keys.delete(NEXT_KEY_NAME);
                }
                key = Some(next.key);
                opened = Some(book);
            }
            if let Some(book) = opened {
                inner.book = book;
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
        }
        inner.key = key;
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
            book: Book::default(),
            key: None,
            status: Status::Memory,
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

    /// The panic lock: writes what changed, then drops the book and the key from memory. Without
    /// a file and a keyring the book exists nowhere else and stays.
    pub fn lock_keys(&self) {
        if self.path.is_none() || self.keys.is_none() {
            return;
        }
        self.flush();
        let mut inner = lock(&self.inner);
        // What could not be written stays (the lock screen covers the window): forgetting it
        // would lose it.
        if inner.book.dirty {
            return;
        }
        inner.book = Book::default();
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
            book: Book::default(),
            key: None,
            status: Status::Memory,
            locked: false,
            blocked: false,
            set_aside: false,
        };
        Self::load(&mut fresh, path, keys.as_ref());
        fresh.set_aside |= inner.set_aside;
        *inner = fresh;
    }

    /// Seals the book under a new key; `true` when the new key is in use (also when there is no
    /// file yet), `false` when nothing changed.
    pub fn rotate_key(&self) -> bool {
        let (Some(path), Some(keys)) = (&self.path, &self.keys) else {
            return false;
        };
        let mut inner = lock(&self.inner);
        if inner.locked || !self.unblocked(&mut inner) || inner.set_aside {
            return false;
        }
        let Some(fresh) = DataKey::generate() else {
            return false;
        };
        let record = KeyRecord {
            key: fresh.clone(),
            counter: 0,
        };
        // 1. The new key is safe in the keyring before anything is sealed with it.
        if keys.store(NEXT_KEY_NAME, &record).is_err() {
            return false;
        }
        // 2. The file under the new key (nothing to rewrite for an empty book or an unreadable file).
        // (After a write that failed the old file is still under the old key: it is rewritten.)
        if matches!(inner.status, Status::Stored | Status::Memory) && !inner.book.is_empty() {
            let plain = Zeroizing::new(inner.book.to_vec());
            let written = seal(&fresh, &plain)
                .is_some_and(|bytes| fsutil::write_private_atomic(path, &bytes).is_ok());
            if !written {
                let _ = keys.delete(NEXT_KEY_NAME);
                return false;
            }
            inner.book.dirty = false;
            inner.status = Status::Stored;
        }
        inner.key = Some(fresh);
        // 3. The new key takes the place of the old one; if this fails the second entry stays
        // and the next start finishes the change.
        if keys.store(KEY_NAME, &record).is_ok() {
            let _ = keys.delete(NEXT_KEY_NAME);
        }
        true
    }

    /// The book is kept in a file under a key of the keyring (not only in memory).
    pub fn persistent(&self) -> bool {
        self.path.is_some() && self.keys.is_some()
    }

    pub fn status(&self) -> Status {
        lock(&self.inner).status
    }

    /// Reads the book.
    pub fn read<R>(&self, f: impl FnOnce(&Book) -> R) -> R {
        f(&lock(&self.inner).book)
    }

    /// Changes the book; the change is written by the next [`flush`](Self::flush).
    pub fn change<R>(&self, f: impl FnOnce(&mut Book) -> R) -> R {
        let mut inner = lock(&self.inner);
        if inner.locked || !self.unblocked(&mut inner) {
            // Locked (or the file not readable yet): the change is not kept (the interface shows only the lock screen).
            return f(&mut Book::default());
        }
        f(&mut inner.book)
    }

    /// Writes the book when it changed. A failure keeps it in memory; nothing readable is ever
    /// written.
    pub fn flush(&self) {
        let (Some(path), Some(keys)) = (&self.path, &self.keys) else {
            return;
        };
        let mut inner = lock(&self.inner);
        if inner.locked || !self.unblocked(&mut inner) || !inner.book.dirty {
            return;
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
        if inner.book.is_empty() {
            let _ = std::fs::remove_file(path);
            inner.book.dirty = false;
            inner.status = Status::Stored;
            return;
        }
        let plain = Zeroizing::new(inner.book.to_vec());
        let written = seal(&key, &plain)
            .is_some_and(|bytes| fsutil::write_private_atomic(path, &bytes).is_ok());
        if written {
            inner.book.dirty = false;
            inner.status = Status::Stored;
        } else {
            inner.status = Status::Memory;
        }
    }

    /// Forgets everything: the book, the file and the key.
    pub fn destroy(&self) {
        let mut inner = lock(&self.inner);
        inner.book = Book::default();
        inner.key = None;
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
    use std::sync::atomic::Ordering;

    use super::super::book::{IdKey, Seed};
    use super::*;
    use crate::core::cache::MemoryKeyStore;

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("whinchat-contacts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn seeds() -> Vec<Seed> {
        ["a", "b"]
            .iter()
            .map(|a| Seed {
                key: IdKey::new(a, "dm:1"),
                name: "Zed Secret Name".into(),
                detail: None,
                convs: Vec::new(),
            })
            .collect()
    }

    fn merged(store: &ContactStore) {
        let s = seeds();
        store.change(|b| {
            b.merge(
                &IdKey::new("a", "dm:1").entry_id(),
                &IdKey::new("b", "dm:1").entry_id(),
                &s,
            )
            .unwrap();
        });
    }

    #[test]
    fn the_book_survives_a_restart_and_the_file_holds_no_plain_text() {
        let d = dir("roundtrip");
        let path = d.join("contacts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = ContactStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(a.status(), Status::Stored);
        merged(&a);
        a.flush();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(MAGIC));
        assert!(!String::from_utf8_lossy(&bytes).contains("Secret"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let b = ContactStore::open(Some(path), Some(keys));
        assert_eq!(b.read(|b| b.contacts.len()), 1);
        assert_eq!(b.read(|b| b.contacts[0].parts.len()), 2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn without_a_keyring_nothing_reaches_the_disk() {
        let d = dir("nokeyring");
        let path = d.join("contacts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        keys.down.store(true, Ordering::SeqCst);
        let a = ContactStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(a.status(), Status::Memory);
        merged(&a);
        a.flush();
        assert!(!path.exists());
        assert_eq!(a.read(|b| b.contacts.len()), 1);
        keys.down.store(false, Ordering::SeqCst);
        a.change(|b| b.dirty = true);
        a.flush();
        assert!(path.exists() && a.status() == Status::Stored);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_file_that_was_not_read_because_the_keyring_was_down_is_never_written_over() {
        let d = dir("blocked");
        let path = d.join("contacts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = ContactStore::open(Some(path.clone()), Some(keys.clone()));
        merged(&a);
        a.flush();
        let stored = std::fs::read(&path).unwrap();
        drop(a);
        // The keyring does not answer at the start: the file is not read.
        keys.down.store(true, Ordering::SeqCst);
        let b = ContactStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(b.read(|b| b.contacts.len()), 0);
        // Still down: a change is not kept, nothing is written, no key is replaced.
        b.change(|b| b.dirty = true);
        b.flush();
        assert!(!b.rotate_key());
        assert_eq!(std::fs::read(&path).unwrap(), stored);
        // The keyring answers: the file is read first, then changes go on top of it.
        keys.down.store(false, Ordering::SeqCst);
        b.change(|b| b.dirty = true);
        assert_eq!(b.read(|b| b.contacts.len()), 1);
        b.flush();
        let c = ContactStore::open(Some(path), Some(keys));
        assert_eq!(c.read(|b| b.contacts.len()), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_without_permission_is_never_written_over() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = dir("noperm");
        let path = d.join("contacts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = ContactStore::open(Some(path.clone()), Some(keys.clone()));
        merged(&a);
        a.flush();
        let good = std::fs::read(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::File::open(&path).is_ok() {
            eprintln!("SKIPPED: this user reads a mode 000 file");
            return;
        }
        let b = ContactStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(b.status(), Status::Unreadable);
        b.change(|b| b.dirty = true);
        b.flush();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), good);
        // Readable again: the book is there.
        let c = ContactStore::open(Some(path), Some(keys));
        assert_eq!(c.read(|b| b.contacts.len()), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_altered_file_a_plain_file_and_a_lost_key_do_not_open() {
        let d = dir("tamper");
        let path = d.join("contacts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = ContactStore::open(Some(path.clone()), Some(keys.clone()));
        merged(&a);
        a.flush();
        let good = std::fs::read(&path).unwrap();
        let mut bad = good.clone();
        *bad.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &bad).unwrap();
        let b = ContactStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(
            (b.status(), b.read(|b| b.contacts.len())),
            (Status::Unreadable, 0)
        );
        std::fs::write(&path, br#"{"v":1,"contacts":[]}"#).unwrap();
        assert_eq!(
            ContactStore::open(Some(path.clone()), Some(keys.clone())).status(),
            Status::Unreadable
        );
        // The next change replaces the file that did not open.
        merged(&b);
        b.flush();
        assert_eq!(b.status(), Status::Stored);
        assert_eq!(
            ContactStore::open(Some(path), Some(keys)).read(|b| b.contacts.len()),
            1
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_empty_book_leaves_no_file_and_destroy_removes_file_and_key() {
        let d = dir("destroy");
        let path = d.join("contacts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = ContactStore::open(Some(path.clone()), Some(keys.clone()));
        merged(&a);
        a.flush();
        assert!(path.exists() && keys.counter(KEY_NAME).is_some());
        a.change(|b| {
            let id = b.contacts[0].id.clone();
            b.split_all(&id);
            b.contacts.clear();
        });
        a.flush();
        assert!(!path.exists());
        merged(&a);
        a.flush();
        a.destroy();
        assert!(!path.exists() && keys.counter(KEY_NAME).is_none());
        assert_eq!(a.read(|b| b.contacts.len()), 0);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn while_a_file_is_set_aside_no_new_key_replaces_its_own() {
        let d = dir("aside-key");
        let path = d.join("contacts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let a = ContactStore::open(Some(path.clone()), Some(keys.clone()));
        merged(&a);
        a.flush();
        keys.delete(KEY_NAME).unwrap();
        let b = ContactStore::open(Some(path.clone()), Some(keys.clone()));
        assert_eq!(b.status(), Status::Unreadable);
        assert_eq!(crate::core::profilecheck::asides_of(&path).len(), 1);
        merged(&b);
        b.flush();
        assert!(!b.rotate_key());
        // No key under the name (it would replace the old one) and no file: kept in memory.
        assert!(keys.load(KEY_NAME).unwrap().is_none() && !path.exists());
        assert_eq!(
            (b.status(), b.read(|b| b.contacts.len())),
            (Status::Memory, 1)
        );
        let _ = std::fs::remove_dir_all(d);
    }
}
