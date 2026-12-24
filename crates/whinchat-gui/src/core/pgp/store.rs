//! The OpenPGP key list on disk: `pgp-keys.bin`, sealed like the drafts.
//!
//! XChaCha20-Poly1305 with a random 256-bit key in the system keyring (entry
//! `whinchat` / `cache:pgp-v1`), never in a file. The file (mode 0600) holds a
//! magic number, a nonce and the sealed JSON of the key list, the per-conversation
//! choices and the settings. The own secret keys inside stay protected by their
//! own passphrase when they had one; the seal is a second layer.
//!
//! - Without a keyring nothing is written: keys stay in memory until the program
//!   ends (`Status::Memory`). Secret keys are never put on disk unsealed.
//! - A file that is gone while the keyring holds the key of a list that was written
//!   (a write counter above 0) is not taken as "no keys yet": the list stays empty
//!   and nothing is written (`Status::Missing`) until the person says to start with an
//!   empty list, so lost pins, trust levels and blocks never pass unnoticed.
//! - A file that does not open (altered, key lost) or whose write counter is below
//!   the keyring's (an older copy put back) is not used. It is kept as
//!   `pgp-keys.bin.unreadable` (`.unreadable-2`, ... for later ones; an earlier copy is
//!   never replaced), and as with a lost file nothing is written
//!   until the person says to start with an empty list: nothing is silently destroyed,
//!   an old state is never silently restored, and the loss never passes unnoticed.
//! - A file that exists while the keyring does not answer is neither read nor written
//!   (`Status::Blocked`) until the keyring answers, or the person starts with an empty
//!   list for this run (the file stays for the next start). A file that is gone while the
//!   keyring does not answer cannot be told from a list never written; when the keyring
//!   answers at the next send or the first write and knows of a written list, it is `Missing`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use whinchat_pgp::keyring::Keyring;
use zeroize::Zeroizing;

use crate::core::cache::{DataKey, KeyRecord, KeyStore};
use crate::core::fsutil;

pub(crate) const MAGIC: &[u8; 8] = b"WCPGP001";
const NONCE_BYTES: usize = 24;
const KEY_NAME: &str = "pgp-v1";
const MAX_FILE_BYTES: u64 = 80 * 1024 * 1024;
/// The most conversations with their own choices.
pub const MAX_CONVERSATIONS: usize = 2000;

/// What the person set for one conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvSettings {
    /// Messages of this conversation are encrypted before they are sent.
    #[serde(default)]
    pub enabled: bool,
    /// Fingerprints of the contacts' keys that can read them.
    #[serde(default)]
    pub recipients: Vec<String>,
    /// Sign with the own key (`None`: the global default).
    #[serde(default)]
    pub sign: Option<bool>,
}

/// The settings of the feature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// The feature is on: messages are looked at, keys are used. Off by default.
    #[serde(default)]
    pub enabled: bool,
    /// Asking a key server is allowed (off by default).
    #[serde(default)]
    pub keyserver_enabled: bool,
    /// Asking the Web Key Directory of an address is allowed (when the feature is on).
    #[serde(default = "yes")]
    pub wkd_enabled: bool,
    #[serde(default = "default_url")]
    pub keyserver_url: String,
    /// `vks` or `hkp`.
    #[serde(default = "default_kind")]
    pub keyserver_kind: String,
    /// The agent asks for PINs through this program instead of its own pinentry.
    #[serde(default)]
    pub agent_loopback: bool,
    /// Sign what is encrypted, by default.
    #[serde(default = "yes")]
    pub sign: bool,
    /// The own key that signs and that every message is also encrypted to.
    #[serde(default)]
    pub own_key: String,
}

fn default_url() -> String {
    "https://keys.openpgp.org".into()
}
fn default_kind() -> String {
    "vks".into()
}
fn yes() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            keyserver_enabled: false,
            wkd_enabled: true,
            keyserver_url: default_url(),
            keyserver_kind: default_kind(),
            agent_loopback: false,
            sign: true,
            own_key: String::new(),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct File {
    pub v: u32,
    /// Counts the writes; the keyring keeps the last one, so an older copy is noticed.
    pub counter: u64,
    pub ring: Keyring,
    #[serde(default)]
    pub conv: HashMap<String, ConvSettings>,
    #[serde(default)]
    pub config: Config,
}

impl File {
    pub fn new() -> Self {
        Self {
            v: 1,
            counter: 0,
            ring: Keyring::new(),
            conv: HashMap::new(),
            config: Config::default(),
        }
    }
}

/// How the key list is kept, as the interface shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Sealed on disk.
    Stored,
    /// In memory only: no keyring or no place to store.
    Memory,
    /// The file did not open; set aside, a new one is written on the next change.
    Unreadable,
    /// The file is older than the last write the keyring knows of.
    RolledBack,
    /// The file is gone, but the keyring knows of a list that was written: nothing is
    /// written until the person chose to start with an empty list.
    Missing,
    /// A file exists but the keyring did not answer: it is neither read nor written.
    Blocked,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Memory => "memory",
            Self::Unreadable => "unreadable",
            Self::RolledBack => "rolled-back",
            Self::Missing => "missing",
            Self::Blocked => "blocked",
        }
    }
}

pub struct Store {
    path: Option<PathBuf>,
    keys: Option<Arc<dyn KeyStore>>,
    key: Option<DataKey>,
    /// The write counter the keyring held when it was last read or written.
    counter: u64,
    /// A file exists but the keyring did not answer: nothing is written over it.
    blocked: bool,
    /// The file is gone although it was written before (`Status::Missing`), or it did not
    /// open (`Status::Unreadable`, `Status::RolledBack`): nothing is written, and every save
    /// answers with this status, until [`Store::start_empty`].
    held: Option<Status>,
    /// No file, and the keyring did not answer when it was looked for: the first write that
    /// reaches the keyring tells whether a list was written before.
    unsure: bool,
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

/// The place of the key list: beside the drafts.
pub fn path_beside(drafts: &Option<PathBuf>) -> Option<PathBuf> {
    drafts
        .as_deref()
        .and_then(Path::parent)
        .map(|d| d.join("pgp-keys.bin"))
}

impl Store {
    /// The list has a file and a keyring (it can be read again after the lock).
    pub fn persistent(&self) -> bool {
        self.path.is_some() && self.keys.is_some()
    }

    /// A file exists but the keyring did not answer, so nothing is known about it.
    pub fn is_blocked(&self) -> bool {
        self.blocked
    }

    pub fn open(path: Option<PathBuf>, keys: Option<Arc<dyn KeyStore>>) -> (Self, File, Status) {
        let mut store = Self {
            path,
            keys,
            key: None,
            counter: 0,
            blocked: false,
            held: None,
            unsure: false,
        };
        let (file, status) = store.reload();
        (store, file, status)
    }

    /// Reads the file again (after the panic lock took the list out of memory).
    pub fn reload(&mut self) -> (File, Status) {
        self.key = None;
        self.counter = 0;
        self.blocked = false;
        self.held = None;
        self.unsure = false;
        let mut file = File::new();
        let (Some(p), Some(keys)) = (self.path.clone(), self.keys.clone()) else {
            return (file, Status::Memory);
        };
        if std::fs::symlink_metadata(&p).is_err() {
            // No file: nothing stored yet, unless the keyring knows of a write (the drafts
            // ask the keyring at every start anyway, so this adds no prompt). A keyring that
            // does not answer tells nothing; the first write asks it again.
            return match keys.load(KEY_NAME) {
                Ok(Some(r)) if r.counter > 0 => {
                    self.held = Some(Status::Missing);
                    (file, Status::Missing)
                }
                Ok(_) => (file, Status::Stored),
                Err(_) => {
                    self.unsure = true;
                    (file, Status::Stored)
                }
            };
        }
        let Ok(record) = keys.load(KEY_NAME) else {
            // The file stays as it is until the keyring answers.
            self.blocked = true;
            return (file, Status::Blocked);
        };
        let counter = record.as_ref().map_or(0, |r| r.counter);
        self.counter = counter;
        self.key = record.map(|r| r.key);
        let Some(bytes) = fsutil::read_bytes_bounded(&p, MAX_FILE_BYTES) else {
            self.set_aside();
            self.held = Some(Status::Unreadable);
            return (file, Status::Unreadable);
        };
        let opened = self
            .key
            .as_ref()
            .and_then(|k| open(k, &bytes))
            .and_then(|plain| serde_json::from_slice::<File>(&plain).ok())
            .filter(|f| f.v == 1);
        let status = match opened {
            Some(f) if f.counter >= counter => {
                file = f;
                Status::Stored
            }
            Some(_) => {
                self.set_aside();
                Status::RolledBack
            }
            None => {
                self.set_aside();
                Status::Unreadable
            }
        };
        if status != Status::Stored {
            self.held = Some(status);
        }
        (file, status)
    }

    fn set_aside(&self) {
        if let Some(p) = &self.path {
            crate::core::profilecheck::move_aside(p);
        }
    }

    /// No file, and the keyring did not answer at the start: asks it again before a send, so a
    /// list it tells of now is `Missing` before anything goes out in the clear.
    pub fn recheck(&mut self) -> Option<Status> {
        let keys = self.keys.clone().filter(|_| self.unsure)?;
        match keys.load(KEY_NAME) {
            Ok(Some(r)) if r.counter > 0 => {
                self.unsure = false;
                self.held = Some(Status::Missing);
                Some(Status::Missing)
            }
            Ok(_) => {
                self.unsure = false;
                None
            }
            Err(_) => None,
        }
    }

    /// Writes the list. `Status::Memory` when it could not be written.
    pub fn save(&mut self, file: &mut File) -> Status {
        let (Some(path), Some(keys)) = (self.path.clone(), self.keys.clone()) else {
            return Status::Memory;
        };
        if self.blocked {
            return Status::Blocked;
        }
        if let Some(held) = self.held {
            return held;
        }
        if self.key.is_none() {
            match keys.load(KEY_NAME) {
                // The file was gone at the start and the keyring knows of a write now: lost.
                Ok(Some(r)) if self.unsure && r.counter > 0 => {
                    self.unsure = false;
                    self.held = Some(Status::Missing);
                    return Status::Missing;
                }
                Ok(Some(r)) => {
                    self.counter = r.counter;
                    self.key = Some(r.key);
                }
                Ok(None) => {
                    let Some(fresh) = DataKey::generate() else {
                        return Status::Memory;
                    };
                    let record = KeyRecord {
                        key: fresh.clone(),
                        counter: 0,
                    };
                    if keys.store(KEY_NAME, &record).is_err() {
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
        let before = file.counter;
        file.counter = before.max(self.counter) + 1;
        let plain = Zeroizing::new(serde_json::to_vec(file).unwrap_or_default());
        // A file `reload` would not read back is not written: the last one stays.
        let written = seal(&key, &plain).is_some_and(|bytes| {
            bytes.len() as u64 <= MAX_FILE_BYTES
                && fsutil::write_private_atomic(&path, &bytes).is_ok()
        });
        if !written {
            file.counter = before;
            return Status::Memory;
        }
        self.counter = file.counter;
        // The keyring's counter follows the file, so an older copy is noticed.
        let _ = keys.store(
            KEY_NAME,
            &KeyRecord {
                key,
                counter: file.counter,
            },
        );
        Status::Stored
    }

    /// The person chose to start with an empty list after the file was lost or did not
    /// open: the next save writes one (with a counter above the keyring's, so it is not
    /// taken for an old copy).
    pub fn start_empty(&mut self) {
        self.held = None;
        // The keyring does not answer: the empty list lives in memory for this run, and the
        // file, neither read nor written, is read at the next start.
        if self.blocked {
            self.blocked = false;
            self.path = None;
        }
    }

    /// Forgets everything: the file, the set-aside copy and the key in the keyring.
    pub fn destroy(&mut self) {
        if let Some(p) = &self.path {
            let _ = std::fs::remove_file(p);
            for aside in crate::core::profilecheck::asides_of(p) {
                let _ = std::fs::remove_file(aside);
            }
        }
        if let Some(keys) = &self.keys {
            let _ = keys.delete(KEY_NAME);
        }
        self.key = None;
        self.counter = 0;
        self.held = None;
        // Nothing is left to protect: no block without a way out, and no later keyring check.
        self.blocked = false;
        self.unsure = false;
    }
}
