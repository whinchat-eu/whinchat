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

const MAGIC: &[u8; 8] = b"WCCONTA1";
const NONCE_BYTES: usize = 24;
const KEY_NAME: &str = "contacts-v1";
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
        };
        if let (Some(p), Some(keys)) = (&path, &keys)
            && let Ok(record) = keys.load(KEY_NAME)
        {
            let key = record.map(|r| r.key);
            inner.status = Status::Stored;
            if let Some(bytes) = fsutil::read_bytes_bounded(p, MAX_FILE_BYTES) {
                let opened = key
                    .as_ref()
                    .and_then(|k| open(k, &bytes))
                    .and_then(|plain| Book::from_slice(&plain));
                match opened {
                    Some(book) => inner.book = book,
                    None => inner.status = Status::Unreadable,
                }
            }
            inner.key = key;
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

    /// Reads the book.
    pub fn read<R>(&self, f: impl FnOnce(&Book) -> R) -> R {
        f(&lock(&self.inner).book)
    }

    /// Changes the book; the change is written by the next [`flush`](Self::flush).
    pub fn change<R>(&self, f: impl FnOnce(&mut Book) -> R) -> R {
        f(&mut lock(&self.inner).book)
    }

    /// Writes the book when it changed. A failure keeps it in memory; nothing readable is ever
    /// written.
    pub fn flush(&self) {
        let (Some(path), Some(keys)) = (&self.path, &self.keys) else {
            return;
        };
        let mut inner = lock(&self.inner);
        if !inner.book.dirty {
            return;
        }
        if inner.key.is_none() {
            match keys.load(KEY_NAME) {
                Ok(Some(r)) => inner.key = Some(r.key),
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
        if let Some(p) = &self.path {
            let _ = std::fs::remove_file(p);
        }
        if let Some(keys) = &self.keys {
            let _ = keys.delete(KEY_NAME);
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
}
