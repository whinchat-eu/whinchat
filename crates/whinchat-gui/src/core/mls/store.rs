//! The MLS state on disk: `mls-state.bin`, sealed like the `OpenPGP` key list and the drafts.
//!
//! XChaCha20-Poly1305 with a random 256-bit key in the system keyring (entry `cache:mls-v1`),
//! never in a file; the keyring entry also keeps a write counter. Without a keyring nothing is
//! written (`Status::Memory`). A file that does not open is set aside as
//! `mls-state.bin.unreadable`; a missing file while the keyring counter says one was written is
//! `Unreadable` too, and so is one that is gone while the keyring did not answer at the start,
//! once the keyring answers at the next send or the first write with such a counter. A file
//! older than the counter (a backup put back) is returned as `RolledBack`: the caller keeps its
//! identity and remembered texts but never its group secrets.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use zeroize::Zeroizing;

use crate::core::cache::{DataKey, KeyRecord, KeyStore};
use crate::core::fsutil;

pub(crate) const MAGIC: &[u8; 8] = b"WCMLS001";
const NONCE_BYTES: usize = 24;
const KEY_NAME: &str = "mls-v1";
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Stored,
    Memory,
    Unreadable,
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

/// The place of the state: beside the drafts.
pub fn path_beside(drafts: &Option<PathBuf>) -> Option<PathBuf> {
    drafts
        .as_deref()
        .and_then(Path::parent)
        .map(|d| d.join("mls-state.bin"))
}

/// The files to remove for "delete all local data".
pub fn files_of(drafts: &Option<PathBuf>) -> Vec<PathBuf> {
    path_beside(drafts).map_or_else(Vec::new, |p| {
        let mut v = crate::core::profilecheck::asides_of(&p);
        v.push(p);
        v
    })
}

pub struct Store {
    path: Option<PathBuf>,
    keys: Option<Arc<dyn KeyStore>>,
    key: Option<DataKey>,
    counter: u64,
    /// A file exists but the keyring did not answer: nothing is written over it.
    blocked: bool,
    /// No file, and the keyring did not answer when it was looked for: the first write that
    /// reaches the keyring tells whether a state was written before.
    unsure: bool,
}

impl Store {
    /// Opens the file: its plain bytes (sealed JSON) and how it was found.
    pub fn open(
        path: Option<PathBuf>,
        keys: Option<Arc<dyn KeyStore>>,
    ) -> (Self, Option<Zeroizing<Vec<u8>>>, Status) {
        let mut s = Self {
            path,
            keys,
            key: None,
            counter: 0,
            blocked: false,
            unsure: false,
        };
        let (Some(p), Some(keys)) = (s.path.clone(), s.keys.clone()) else {
            return (s, None, Status::Memory);
        };
        if std::fs::symlink_metadata(&p).is_err() {
            // A keyring counter means a file was written: a deleted one is a lost state, not a
            // fresh start. A keyring that does not answer here tells nothing (never used).
            match keys.load(KEY_NAME) {
                Ok(Some(r)) if r.counter > 0 => {
                    s.counter = r.counter;
                    s.key = Some(r.key);
                    return (s, None, Status::Unreadable);
                }
                Ok(_) => {}
                Err(_) => s.unsure = true,
            }
            return (s, None, Status::Stored);
        }
        let Ok(record) = keys.load(KEY_NAME) else {
            s.blocked = true;
            return (s, None, Status::Unreadable);
        };
        let counter = record.as_ref().map_or(0, |r| r.counter);
        s.counter = counter;
        s.key = record.map(|r| r.key);
        let opened = fsutil::read_bytes_bounded(&p, MAX_FILE_BYTES).and_then(|bytes| {
            let rest = bytes.strip_prefix(MAGIC.as_slice())?;
            if rest.len() < NONCE_BYTES + 8 + 16 {
                return None;
            }
            let (nonce, rest) = rest.split_at(NONCE_BYTES);
            let (stamp, sealed) = rest.split_at(8);
            let plain = s
                .key
                .as_ref()?
                .open(MAGIC, &nonce.try_into().ok()?, sealed)?;
            // The counter is inside the seal too (as the first 8 bytes), so it cannot be changed.
            let (inner, body) = plain.split_at_checked(8)?;
            (inner == stamp).then(|| {
                (
                    u64::from_be_bytes(inner.try_into().unwrap_or_default()),
                    Zeroizing::new(body.to_vec()),
                )
            })
        });
        match opened {
            Some((c, body)) if c >= counter => (s, Some(body), Status::Stored),
            Some((_, body)) => (s, Some(body), Status::RolledBack),
            None => {
                crate::core::profilecheck::move_aside(&p);
                (s, None, Status::Unreadable)
            }
        }
    }

    /// A file exists but the keyring did not answer when it was opened.
    pub fn is_blocked(&self) -> bool {
        self.blocked
    }

    /// The file and the keyring, to open them again.
    pub fn place(&self) -> (Option<PathBuf>, Option<Arc<dyn KeyStore>>) {
        (self.path.clone(), self.keys.clone())
    }

    /// No file, and the keyring did not answer at the start: asks it again before a send.
    /// `true` when it now tells of a state that was written (a lost one).
    pub fn recheck(&mut self) -> bool {
        let Some(keys) = self.keys.clone().filter(|_| self.unsure) else {
            return false;
        };
        match keys.load(KEY_NAME) {
            Ok(Some(r)) if r.counter > 0 => {
                self.unsure = false;
                self.counter = r.counter;
                self.key = Some(r.key);
                true
            }
            Ok(_) => {
                self.unsure = false;
                false
            }
            Err(_) => false,
        }
    }

    /// Writes the state; `Memory` when it could not be written.
    pub fn save(&mut self, plain: &[u8]) -> Status {
        let (Some(path), Some(keys)) = (self.path.clone(), self.keys.clone()) else {
            return Status::Memory;
        };
        if self.blocked {
            return Status::Memory;
        }
        if self.key.is_none() {
            match keys.load(KEY_NAME) {
                Ok(Some(r)) => {
                    self.counter = r.counter;
                    self.key = Some(r.key);
                    // The file was gone at the start and the keyring knows of a write now: lost.
                    if std::mem::take(&mut self.unsure) && r.counter > 0 {
                        return Status::Unreadable;
                    }
                }
                Ok(None) => {
                    let Some(fresh) = DataKey::generate() else {
                        return Status::Memory;
                    };
                    let rec = KeyRecord {
                        key: fresh.clone(),
                        counter: 0,
                    };
                    if keys.store(KEY_NAME, &rec).is_err() {
                        return Status::Memory;
                    }
                    self.key = Some(fresh);
                }
                Err(_) => return Status::Memory,
            }
        }
        let Some(key) = self.key.clone() else {
            return Status::Memory;
        };
        let next = self.counter + 1;
        let stamp = next.to_be_bytes();
        let mut body = Zeroizing::new(Vec::with_capacity(plain.len() + 8));
        body.extend_from_slice(&stamp);
        body.extend_from_slice(plain);
        let Some((nonce, sealed)) = key.seal(MAGIC, &body) else {
            return Status::Memory;
        };
        let mut bytes = Vec::with_capacity(MAGIC.len() + NONCE_BYTES + 8 + sealed.len());
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&nonce);
        bytes.extend_from_slice(&stamp);
        bytes.extend_from_slice(&sealed);
        if fsutil::write_private_atomic(&path, &bytes).is_err() {
            return Status::Memory;
        }
        self.counter = next;
        let _ = keys.store(KEY_NAME, &KeyRecord { key, counter: next });
        Status::Stored
    }

    pub fn destroy(&mut self) {
        if let Some(p) = &self.path {
            let _ = std::fs::remove_file(p);
            for aside in crate::core::profilecheck::asides_of(p) {
                let _ = std::fs::remove_file(aside);
            }
        }
        if let Some(k) = &self.keys {
            let _ = k.delete(KEY_NAME);
        }
        self.key = None;
        self.counter = 0;
        // Nothing is left to protect: no block without a way out, and no later keyring check.
        self.blocked = false;
        self.unsure = false;
    }
}
