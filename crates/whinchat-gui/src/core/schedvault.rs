//! The store of scheduled messages: the text and the files of every item, sealed on disk.
//!
//! Same mechanism as the drafts (`vault.rs`): XChaCha20-Poly1305 with a random 256-bit key
//! in the system keyring (entry `whinchat` / `cache:sched-v1`), never in a file. The index
//! (`scheduled.bin`, mode 0600) holds a magic number, a write counter, a nonce and the sealed
//! JSON of all items; magic and counter are the associated data. Every write raises the
//! counter and stores it next to the key in the keyring, so an older copy of the file is
//! not applied (`status` says `rolledback`) and the next save replaces it.
//!
//! The files of an item are copied into blobs (`scheduled/<blob id>.blob`, mode 0600), cut
//! into chunks of 1 MiB that are sealed one by one; the associated data of a chunk holds the
//! blob id, the chunk number and whether it is the last one, so chunks cannot be moved,
//! swapped, repeated or cut off at the end. A blob is only decrypted at send time, into the
//! staging folder of the account's profile, and the copy is removed after the send.
//!
//! Without a keyring nothing is written: items stay in memory until the program ends
//! (`status` says `memory`) and no file can be added (a blob needs the disk). A file whose
//! key is gone, or that was altered, does not open (`status` says `unreadable`) and is
//! replaced by the next save; it is never read as plain text.
//!
//! Key rotation (`rotate_key`) re-seals the index and every blob under a new key, crash-safe
//! in the same way as the drafts: the new key is stored as `sched-v1-next`, the new blobs
//! are written beside the old ones (`.next`), then the index is replaced, then the blobs are
//! renamed, then the key entry follows. `open` finishes or takes back a cut-off rotation.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::cache::{DataKey, KeyRecord, KeyStore};
use super::fsutil;
use super::sched::{self, FileRef, Item, Phase};
use super::vault::{RotateError, Status};

pub(crate) const MAGIC: &[u8; 8] = b"WCSCHED1";
const BLOB_MAGIC: &[u8; 8] = b"WCSBLOB1";
const COUNTER_BYTES: usize = 8;
const NONCE_BYTES: usize = 24;
const TAG_BYTES: usize = 16;
/// The largest index read.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// The plain size of a chunk of a blob.
const CHUNK: usize = 1024 * 1024;
const KEY_NAME: &str = "sched-v1";
const NEXT_KEY_NAME: &str = "sched-v1-next";
pub(crate) const INDEX_NAME: &str = "scheduled.bin";
const BLOB_DIR: &str = "scheduled";

/// Why an item could not be stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    /// The list is full.
    TooMany,
    /// A file is bigger than the limit, or the files of the item together are.
    TooBig,
    /// The files of all items together would be too many bytes.
    TotalTooBig,
    /// Too many files on one item.
    TooManyFiles,
    /// Files need the disk and the keyring, and one of them is not there.
    NoStore,
    /// A file cannot be read, or the disk refused.
    Io,
    /// Not a regular file.
    NotAFile,
}

#[derive(Serialize, Deserialize, Default)]
struct File {
    v: u32,
    items: Vec<Item>,
}

/// The associated data of the index: magic and counter.
fn ad(counter: u64) -> [u8; 16] {
    let mut a = [0u8; 16];
    a[..8].copy_from_slice(MAGIC);
    a[8..].copy_from_slice(&counter.to_be_bytes());
    a
}

fn seal(key: &DataKey, counter: u64, plain: &[u8]) -> Option<Vec<u8>> {
    let (nonce, sealed) = key.seal(&ad(counter), plain)?;
    let mut out = Vec::with_capacity(MAGIC.len() + COUNTER_BYTES + NONCE_BYTES + sealed.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&counter.to_be_bytes());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Some(out)
}

/// The counter and the plain text of an index; `None` for anything that does not open.
fn open(key: &DataKey, bytes: &[u8]) -> Option<(u64, Zeroizing<Vec<u8>>)> {
    let rest = bytes.strip_prefix(MAGIC.as_slice())?;
    if rest.len() < COUNTER_BYTES + NONCE_BYTES + TAG_BYTES {
        return None;
    }
    let (counter, rest) = rest.split_at(COUNTER_BYTES);
    let counter = u64::from_be_bytes(counter.try_into().ok()?);
    let (nonce, sealed) = rest.split_at(NONCE_BYTES);
    let plain = key.open(&ad(counter), &nonce.try_into().ok()?, sealed)?;
    Some((counter, plain))
}

/// Makes an item from the file safe: ids that are paths are gone, texts and lists are cut.
/// `None` drops the item.
fn sanitize(mut item: Item) -> Option<Item> {
    if !sched::valid_id(&item.id)
        || item.account.is_empty()
        || item.account.len() > sched::MAX_ACCOUNT_BYTES
        || item.conversation.len() > sched::MAX_CONVERSATION_BYTES
        || item.files.len() > sched::MAX_FILES
        || item.files.iter().any(|f| !sched::valid_id(&f.blob))
    {
        return None;
    }
    let cut = |s: &mut String, max: usize| {
        if s.chars().count() > max {
            *s = s.chars().take(max).collect();
        }
    };
    if item.text.len() > sched::MAX_TEXT_BYTES {
        let mut at = sched::MAX_TEXT_BYTES;
        while !item.text.is_char_boundary(at) {
            at -= 1;
        }
        item.text.truncate(at);
    }
    cut(&mut item.title, sched::MAX_NAME_CHARS);
    cut(&mut item.account_label, sched::MAX_NAME_CHARS);
    cut(&mut item.reason, 40);
    for f in &mut item.files {
        // The same rule as `store_file`: a long name keeps its extension.
        f.name = whinchat_protocol::sanitize_filename(&f.name);
        cut(&mut f.mime, 100);
    }
    item.picked.truncate(super::mention::MAX_MENTIONS);
    item.progress = item.progress.min(item.parts());
    // A send that was cut off by the end of the program: nothing is sent again by itself.
    if item.phase == Phase::Sending {
        item.phase = Phase::Uncertain;
    }
    Some(item)
}

struct Inner {
    items: Vec<Item>,
    dirty: bool,
    key: Option<DataKey>,
    status: Status,
    counter: u64,
    /// A file exists but the keyring did not answer: it was not read, so nothing is written
    /// over it and no blob is swept. Every access tries to read it again.
    blocked: bool,
    /// The panic lock took the items out of memory: nothing is written or rotated until
    /// [`Scheduled::reload`].
    locked: bool,
    /// Items sent while locked (a send under way when the lock came): removed at the reload, or
    /// they would come back from the file as sends that may not have arrived.
    removed_while_locked: Vec<String>,
    /// A file was set aside this run because its key did not open it: no new key is made under
    /// the same name (it would replace the old one, which may only be out of sight).
    set_aside: bool,
}

/// The scheduled messages of all accounts.
pub struct Scheduled {
    index: Option<PathBuf>,
    blobs: Option<PathBuf>,
    keys: Option<Arc<dyn KeyStore>>,
    inner: Mutex<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn blob_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.blob"))
}

fn next_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.blob.next"))
}

/// The associated data of one chunk of a blob.
fn chunk_ad(blob: &str, index: u64, last: bool) -> Vec<u8> {
    let mut a = Vec::with_capacity(8 + 32 + 8 + 1);
    a.extend_from_slice(BLOB_MAGIC);
    a.extend_from_slice(blob.as_bytes());
    a.extend_from_slice(&index.to_be_bytes());
    a.push(u8::from(last));
    a
}

/// Reads up to `buf.len()` bytes; fewer only at the end of the input.
fn fill(src: &mut dyn Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match src.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// Writes one sealed chunk: nonce, length, ciphertext.
fn put_chunk(
    key: &DataKey,
    id: &str,
    index: u64,
    last: bool,
    plain: &[u8],
    out: &mut dyn Write,
) -> Result<(), StoreError> {
    let (nonce, ct) = key
        .seal(&chunk_ad(id, index, last), plain)
        .ok_or(StoreError::Io)?;
    let len = u32::try_from(ct.len()).map_err(|_| StoreError::Io)?;
    out.write_all(&nonce)
        .and_then(|()| out.write_all(&len.to_be_bytes()))
        .and_then(|()| out.write_all(&ct))
        .map_err(|_| StoreError::Io)
}

/// Seals everything `src` gives (at most `limit` bytes) as a blob into `out`. Returns the size.
fn seal_blob(
    key: &DataKey,
    id: &str,
    src: &mut dyn Read,
    out: &mut dyn Write,
    limit: u64,
) -> Result<u64, StoreError> {
    out.write_all(BLOB_MAGIC).map_err(|_| StoreError::Io)?;
    let mut cur = Zeroizing::new(vec![0u8; CHUNK]);
    let mut next = Zeroizing::new(vec![0u8; CHUNK]);
    let mut cur_len = fill(src, &mut cur).map_err(|_| StoreError::Io)?;
    let (mut total, mut index) = (0u64, 0u64);
    loop {
        // Only a full chunk can be followed by another one.
        let next_len = if cur_len == CHUNK {
            fill(src, &mut next).map_err(|_| StoreError::Io)?
        } else {
            0
        };
        let last = next_len == 0;
        total += cur_len as u64;
        if total > limit {
            return Err(StoreError::TooBig);
        }
        put_chunk(key, id, index, last, &cur[..cur_len], out)?;
        if last {
            return Ok(total);
        }
        std::mem::swap(&mut cur, &mut next);
        cur_len = next_len;
        index += 1;
    }
}

/// Opens a blob of `file_len` bytes and hands the plain chunks to `sink` (with whether it is
/// the last one), in order. Fails
/// when a chunk does not open, the end is cut off, bytes follow the last chunk, or the size
/// is not `expected`.
type Sink<'a> = dyn FnMut(&[u8], bool) -> Result<(), StoreError> + 'a;

fn open_blob(
    key: &DataKey,
    id: &str,
    src: &mut dyn Read,
    file_len: u64,
    expected: u64,
    sink: &mut Sink<'_>,
) -> Result<(), StoreError> {
    let mut magic = [0u8; 8];
    src.read_exact(&mut magic).map_err(|_| StoreError::Io)?;
    if &magic != BLOB_MAGIC {
        return Err(StoreError::Io);
    }
    let (mut consumed, mut total, mut index) = (8u64, 0u64, 0u64);
    loop {
        let mut nonce = [0u8; NONCE_BYTES];
        src.read_exact(&mut nonce).map_err(|_| StoreError::Io)?;
        let mut len = [0u8; 4];
        src.read_exact(&mut len).map_err(|_| StoreError::Io)?;
        let len = u32::from_be_bytes(len) as usize;
        if !(TAG_BYTES..=CHUNK + TAG_BYTES).contains(&len) {
            return Err(StoreError::Io);
        }
        let mut ct = vec![0u8; len];
        src.read_exact(&mut ct).map_err(|_| StoreError::Io)?;
        consumed += (NONCE_BYTES + 4 + len) as u64;
        // The last chunk is the one the file ends with; bytes after a chunk sealed as the
        // last make it fail to open.
        let last = consumed >= file_len;
        let plain = key
            .open(&chunk_ad(id, index, last), &nonce, &ct)
            .ok_or(StoreError::Io)?;
        total += plain.len() as u64;
        if total > expected {
            return Err(StoreError::Io);
        }
        sink(&plain, last)?;
        if last {
            return if total == expected {
                Ok(())
            } else {
                Err(StoreError::Io)
            };
        }
        index += 1;
    }
}

/// Opens `path` for a new private file that must not exist.
fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

fn temp_name(dir: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    dir.join(format!(
        ".{}-{}.tmp",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Finishes or takes back a key rotation that a crash cut off, before the items are read.
fn recover_rotation(index: &Path, blobs: &Path, keys: &dyn KeyStore) {
    let Ok(Some(next)) = keys.load(NEXT_KEY_NAME) else {
        return;
    };
    let opens = fsutil::read_bytes_bounded(index, MAX_FILE_BYTES)
        .and_then(|b| open(&next.key, &b))
        .is_some_and(|(c, plain)| {
            c == next.counter && serde_json::from_slice::<File>(&plain).is_ok()
        });
    // A missing index with a set-aside copy is not a finished rotation: the old key may still
    // open that copy, so it is not replaced.
    let finished =
        opens || (!index.exists() && crate::core::profilecheck::asides_of(index).is_empty());
    let names: Vec<PathBuf> = std::fs::read_dir(blobs)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    for p in names {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(stem) = name.strip_suffix(".blob.next") {
            if finished && sched::valid_id(stem) {
                let _ = std::fs::rename(&p, blob_path(blobs, stem));
            } else {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    if finished {
        if keys.store(KEY_NAME, &next).is_ok() {
            let _ = keys.delete(NEXT_KEY_NAME);
        }
    } else {
        let _ = keys.delete(NEXT_KEY_NAME);
    }
}

impl Scheduled {
    /// Opens the store in `dir` (`scheduled.bin` and the folder `scheduled`); `None` keeps
    /// everything in memory.
    pub fn open(dir: Option<PathBuf>, keys: Option<Arc<dyn KeyStore>>) -> Self {
        let index = dir.as_ref().map(|d| d.join(INDEX_NAME));
        let blobs = dir.as_ref().map(|d| d.join(BLOB_DIR));
        let inner = Self::read_state(index.as_deref(), blobs.as_deref(), keys.as_deref());
        Self {
            index,
            blobs,
            keys,
            inner: Mutex::new(inner),
        }
    }

    fn read_state(
        index: Option<&Path>,
        blobs: Option<&Path>,
        keys: Option<&dyn KeyStore>,
    ) -> Inner {
        let mut inner = Inner {
            items: Vec::new(),
            dirty: false,
            key: None,
            status: Status::Memory,
            counter: 0,
            blocked: false,
            locked: false,
            removed_while_locked: Vec::new(),
            set_aside: false,
        };
        let (Some(p), Some(b), Some(keys)) = (index, blobs, keys) else {
            return inner;
        };
        recover_rotation(p, b, keys);
        let Ok(record) = keys.load(KEY_NAME) else {
            inner.blocked = std::fs::symlink_metadata(p).is_ok();
            return inner;
        };
        let floor = record.as_ref().map_or(0, |r| r.counter);
        let key = record.map(|r| r.key);
        inner.status = Status::Stored;
        inner.counter = floor;
        // Blobs are swept only when the index was read (or there is none): a failed read must
        // not cost the files it names.
        let mut readable = true;
        if let Some(bytes) = fsutil::read_bytes_bounded(p, MAX_FILE_BYTES) {
            let opened = key
                .as_ref()
                .and_then(|k| open(k, &bytes))
                .and_then(|(counter, plain)| {
                    serde_json::from_slice::<File>(&plain)
                        .ok()
                        .filter(|f| f.v == 1)
                        .map(|f| (counter, f))
                });
            match opened {
                Some((counter, _)) if counter < floor => {
                    inner.status = Status::RolledBack;
                    readable = false;
                }
                Some((counter, f)) => {
                    inner.counter = counter;
                    let mut seen = HashSet::new();
                    inner.items = f
                        .items
                        .into_iter()
                        .filter_map(sanitize)
                        .filter(|i| seen.insert(i.id.clone()))
                        .take(sched::MAX_ITEMS)
                        .collect();
                    // Sending became uncertain: written at the next flush.
                    inner.dirty = inner.items.iter().any(|i| i.phase == Phase::Uncertain);
                }
                // Set aside, not written over: the key may come back.
                None => {
                    inner.status = Status::Unreadable;
                    readable = false;
                    inner.set_aside = true;
                    crate::core::profilecheck::move_aside(p);
                }
            }
        } else if std::fs::symlink_metadata(p).is_ok() {
            // There but not readable (no permission, too big): never written over; a later
            // read (before the next write) may work.
            readable = false;
            inner.status = Status::Unreadable;
            inner.blocked = true;
        }
        inner.key = key;
        // A set-aside index may still name blobs.
        if readable && crate::core::profilecheck::asides_of(p).is_empty() {
            sweep(b, &inner.items);
        }
        inner
    }

    pub fn status(&self) -> Status {
        lock(&self.inner).status
    }

    /// Reads the file again when the keyring did not answer before. `false` while it still does
    /// not: the caller changes and writes nothing.
    fn unblocked(&self, inner: &mut Inner) -> bool {
        if !inner.blocked {
            return true;
        }
        let mut fresh = Self::read_state(
            self.index.as_deref(),
            self.blobs.as_deref(),
            self.keys.as_deref(),
        );
        if fresh.blocked {
            return false;
        }
        fresh.set_aside |= inner.set_aside;
        *inner = fresh;
        true
    }

    /// Reads the items from the file again (after [`Scheduled::forget_memory`]).
    pub fn reload(&self) {
        let mut fresh = Self::read_state(
            self.index.as_deref(),
            self.blobs.as_deref(),
            self.keys.as_deref(),
        );
        let mut inner = lock(&self.inner);
        fresh.set_aside |= inner.set_aside;
        let removed = std::mem::replace(&mut *inner, fresh).removed_while_locked;
        drop(inner);
        for id in removed {
            self.remove(&id);
        }
    }

    /// Takes the items and the key out of memory (the panic lock): what changed is written
    /// first, then the texts are zeroised and the key is dropped. File and keyring entry stay.
    pub fn forget_memory(&self) {
        // What could not be written stays (the lock screen covers the window): forgetting it
        // would lose it.
        if !self.flush() {
            return;
        }
        let mut inner = lock(&self.inner);
        for mut i in inner.items.drain(..) {
            zeroize::Zeroize::zeroize(&mut i.text);
        }
        inner.key = None;
        inner.locked = true;
    }

    /// Forgets everything: the items, the index, the blobs and the key in the keyring.
    pub fn destroy(&self) {
        let mut inner = lock(&self.inner);
        inner.items.clear();
        inner.dirty = false;
        inner.key = None;
        inner.set_aside = false;
        if let Some(p) = &self.index {
            let _ = std::fs::remove_file(p);
        }
        if let Some(b) = &self.blobs {
            let _ = std::fs::remove_dir_all(b);
        }
        if let Some(keys) = &self.keys {
            let _ = keys.delete(KEY_NAME);
            let _ = keys.delete(NEXT_KEY_NAME);
        }
    }

    /// The key, made when there is none yet. `None` without keyring or disk.
    fn key_of(&self, inner: &mut Inner) -> Option<DataKey> {
        let keys = self.keys.as_ref()?;
        self.index.as_ref()?;
        if inner.key.is_none() {
            match keys.load(KEY_NAME) {
                Ok(Some(r)) => inner.key = Some(r.key),
                // A new key would replace the set-aside index's key: kept in memory.
                Ok(None) if inner.set_aside => {
                    inner.status = Status::Memory;
                    return None;
                }
                Ok(None) => {
                    let fresh = DataKey::generate()?;
                    let record = KeyRecord {
                        key: fresh.clone(),
                        counter: 0,
                    };
                    keys.store(KEY_NAME, &record).ok()?;
                    inner.key = Some(fresh);
                }
                Err(_) => {
                    inner.status = Status::Memory;
                    return None;
                }
            }
        }
        inner.key.clone()
    }

    /// Writes the index when it changed. `true` when nothing was to be written, it was
    /// written, or nothing is stored on this system at all (memory only); `false` when
    /// the disk or the keyring refused (the items stay in memory).
    pub fn flush(&self) -> bool {
        let (Some(path), Some(keys)) = (&self.index, &self.keys) else {
            return true;
        };
        let mut inner = lock(&self.inner);
        if inner.locked {
            return true;
        }
        if !self.unblocked(&mut inner) {
            return false;
        }
        if !inner.dirty {
            return true;
        }
        let Some(key) = self.key_of(&mut inner) else {
            // No key store: the texts stay in memory (as without a place to store); only an
            // item with files needs the disk, and that one cannot be kept.
            inner.status = Status::Memory;
            // Set aside: nothing on disk holds these items, so the panic lock must keep them.
            return !inner.set_aside && inner.items.iter().all(|i| i.files.is_empty());
        };
        if inner.items.is_empty() {
            let _ = std::fs::remove_file(path);
            inner.counter = inner.counter.saturating_add(1);
            let record = KeyRecord {
                key,
                counter: inner.counter,
            };
            let _ = keys.store(KEY_NAME, &record);
            inner.dirty = false;
            if inner.status != Status::RolledBack {
                inner.status = Status::Stored;
            }
            return true;
        }
        let file = File {
            v: 1,
            items: inner.items.clone(),
        };
        let plain = Zeroizing::new(serde_json::to_vec(&file).unwrap_or_default());
        let counter = inner.counter.saturating_add(1);
        let written = seal(&key, counter, &plain)
            .is_some_and(|bytes| fsutil::write_private_atomic(path, &bytes).is_ok());
        if written {
            inner.dirty = false;
            inner.counter = counter;
            // File first, then the counter: a crash in between leaves the file ahead of the
            // keyring, which is fine; the other order would discard a good file.
            let _ = keys.store(KEY_NAME, &KeyRecord { key, counter });
            // A newer file is on disk now; the rollback (an older copy) is over.
            inner.status = Status::Stored;
            true
        } else {
            inner.status = Status::Memory;
            false
        }
    }

    // ---- reading and changing items ----

    /// A copy of all items, oldest due time first.
    pub fn items(&self) -> Vec<Item> {
        let mut v = lock(&self.inner).items.clone();
        v.sort_by(|a, b| a.due_ms.cmp(&b.due_ms).then_with(|| a.id.cmp(&b.id)));
        v
    }

    pub fn get(&self, id: &str) -> Option<Item> {
        lock(&self.inner).items.iter().find(|i| i.id == id).cloned()
    }

    /// The bytes of the files of all items.
    #[cfg(test)]
    pub fn file_bytes(&self) -> u64 {
        lock(&self.inner).items.iter().map(Item::file_bytes).sum()
    }

    /// Adds an item whose files are already stored (see [`Scheduled::store_file`]). On an
    /// error the caller drops the files ([`Scheduled::drop_files`]).
    pub fn insert(&self, item: Item) -> Result<(), StoreError> {
        let mut inner = lock(&self.inner);
        if inner.locked || !self.unblocked(&mut inner) {
            return Err(StoreError::Io);
        }
        if inner.items.len() >= sched::MAX_ITEMS {
            return Err(StoreError::TooMany);
        }
        if item.files.len() > sched::MAX_FILES {
            return Err(StoreError::TooManyFiles);
        }
        if item.file_bytes() > sched::MAX_ITEM_BYTES {
            return Err(StoreError::TooBig);
        }
        let total: u64 = inner.items.iter().map(Item::file_bytes).sum();
        if total.saturating_add(item.file_bytes()) > sched::MAX_TOTAL_BYTES {
            return Err(StoreError::TotalTooBig);
        }
        inner.items.push(item);
        inner.dirty = true;
        Ok(())
    }

    /// Changes an item; `false` when it is gone.
    pub fn update(&self, id: &str, f: impl FnOnce(&mut Item)) -> bool {
        let mut inner = lock(&self.inner);
        let Some(item) = inner.items.iter_mut().find(|i| i.id == id) else {
            return false;
        };
        f(item);
        inner.dirty = true;
        true
    }

    /// Removes an item from the list; its files stay until [`Scheduled::drop_files`].
    pub fn take(&self, id: &str) -> Option<Item> {
        let mut inner = lock(&self.inner);
        let at = inner.items.iter().position(|i| i.id == id)?;
        inner.dirty = true;
        Some(inner.items.remove(at))
    }

    /// Takes the item out, writes the index, and only then deletes its files: a crash in
    /// between leaves files nobody points to (swept at the next start), never an item
    /// without its files.
    pub fn remove(&self, id: &str) -> Option<Item> {
        {
            let mut inner = lock(&self.inner);
            if inner.locked {
                inner.removed_while_locked.push(id.to_string());
                return None;
            }
        }
        let item = self.take(id)?;
        self.flush();
        self.drop_files(&item.files);
        Some(item)
    }

    /// Deletes the sealed copies of files.
    pub fn drop_files(&self, files: &[FileRef]) {
        if let Some(dir) = &self.blobs {
            for f in files {
                if sched::valid_id(&f.blob) {
                    let _ = std::fs::remove_file(blob_path(dir, &f.blob));
                }
            }
        }
    }

    /// Marks every item of an account as one that cannot be sent (the account was removed).
    pub fn mark_account_gone(&self, account: &str) -> usize {
        let mut inner = lock(&self.inner);
        let mut n = 0;
        for i in inner
            .items
            .iter_mut()
            .filter(|i| i.account == account && i.phase != Phase::Cannot)
        {
            i.phase = Phase::Cannot;
            i.reason = "account".into();
            n += 1;
        }
        inner.dirty |= n > 0;
        n
    }

    // ---- files ----

    /// Copies the file at `src` into the blob store, sealed. At most `limit` bytes.
    /// Blocking: call it off the runtime's threads.
    pub fn store_file(&self, src: &Path, limit: u64) -> Result<FileRef, StoreError> {
        let (Some(dir), Some(_)) = (&self.blobs, &self.keys) else {
            return Err(StoreError::NoStore);
        };
        let key = {
            let mut inner = lock(&self.inner);
            self.key_of(&mut inner).ok_or(StoreError::NoStore)?
        };
        let meta = std::fs::metadata(src).map_err(|_| StoreError::Io)?;
        if !meta.is_file() {
            return Err(StoreError::NotAFile);
        }
        if meta.len() > limit {
            return Err(StoreError::TooBig);
        }
        fsutil::create_private_dir(dir).map_err(|_| StoreError::Io)?;
        let id = sched::new_id().ok_or(StoreError::Io)?;
        let tmp = temp_name(dir);
        let result = (|| {
            let mut input = std::fs::File::open(src).map_err(|_| StoreError::Io)?;
            let mut out = create_private(&tmp).map_err(|_| StoreError::Io)?;
            let size = seal_blob(&key, &id, &mut input, &mut out, limit)?;
            out.sync_all().map_err(|_| StoreError::Io)?;
            std::fs::rename(&tmp, blob_path(dir, &id)).map_err(|_| StoreError::Io)?;
            Ok(size)
        })();
        match result {
            Ok(size) => {
                let name = src
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                let name = whinchat_protocol::sanitize_filename(&name);
                Ok(FileRef {
                    mime: super::attach::mime_of(&name).to_string(),
                    name,
                    blob: id,
                    size,
                })
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }

    /// Decrypts a file into `out`. Blocking. Fails when the blob is missing, altered, cut
    /// off, extended, swapped for another one, or not of the recorded size.
    pub fn restore_file(&self, f: &FileRef, out: &mut dyn Write) -> Result<(), StoreError> {
        let dir = self.blobs.as_ref().ok_or(StoreError::NoStore)?;
        if !sched::valid_id(&f.blob) {
            return Err(StoreError::Io);
        }
        let key = {
            let mut inner = lock(&self.inner);
            inner.key.clone().or_else(|| self.key_of(&mut inner))
        }
        .ok_or(StoreError::NoStore)?;
        let path = blob_path(dir, &f.blob);
        let mut file = std::fs::File::open(&path).map_err(|_| StoreError::Io)?;
        let meta = file.metadata().map_err(|_| StoreError::Io)?;
        if !meta.is_file() {
            return Err(StoreError::Io);
        }
        open_blob(&key, &f.blob, &mut file, meta.len(), f.size, &mut |b, _| {
            out.write_all(b).map_err(|_| StoreError::Io)
        })
    }

    // ---- key rotation ----

    /// Replaces the key: a new random key seals the index and every blob, the old key is
    /// overwritten in the keyring and the old files are replaced. Crash-safe (see the module
    /// text).
    pub fn rotate_key(&self) -> Result<(), RotateError> {
        let (Some(index), Some(blobs), Some(keys)) = (&self.index, &self.blobs, &self.keys) else {
            return Err(RotateError::NotStored);
        };
        let mut inner = lock(&self.inner);
        // Locked (the items are not in memory) or not read yet: rotating now would seal an
        // empty list over the real one.
        if inner.locked || !self.unblocked(&mut inner) || inner.set_aside {
            return Err(RotateError::Failed);
        }
        let old = self.key_of(&mut inner).ok_or(RotateError::Failed)?;
        let fresh = DataKey::generate().ok_or(RotateError::Failed)?;
        let counter = inner.counter.saturating_add(1);
        let record = KeyRecord {
            key: fresh.clone(),
            counter,
        };
        keys.store(NEXT_KEY_NAME, &record)
            .map_err(|_| RotateError::Failed)?;
        let undo = |made: &[PathBuf]| {
            for p in made {
                let _ = std::fs::remove_file(p);
            }
            let _ = keys.delete(NEXT_KEY_NAME);
        };
        // 1. The blobs under the new key, beside the old ones.
        let mut made: Vec<(PathBuf, PathBuf)> = Vec::new();
        for f in inner.items.iter().flat_map(|i| i.files.iter()) {
            let (from, to) = (blob_path(blobs, &f.blob), next_path(blobs, &f.blob));
            let moved = (|| {
                let mut input = std::fs::File::open(&from).map_err(|_| StoreError::Io)?;
                let len = input.metadata().map_err(|_| StoreError::Io)?.len();
                let mut out = create_private(&to).map_err(|_| StoreError::Io)?;
                // One chunk at a time: each plain chunk is sealed again as it is read.
                out.write_all(BLOB_MAGIC).map_err(|_| StoreError::Io)?;
                let mut index = 0u64;
                open_blob(
                    &old,
                    &f.blob,
                    &mut input,
                    len,
                    f.size,
                    &mut |plain, last| {
                        let r = put_chunk(&fresh, &f.blob, index, last, plain, &mut out);
                        index += 1;
                        r
                    },
                )?;
                out.sync_all().map_err(|_| StoreError::Io)
            })();
            made.push((from, to.clone()));
            if moved.is_err() {
                undo(&made.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>());
                return Err(RotateError::Failed);
            }
        }
        // 2. The index under the new key (the point of no return).
        let wrote = if inner.items.is_empty() {
            let _ = std::fs::remove_file(index);
            true
        } else {
            let file = File {
                v: 1,
                items: inner.items.clone(),
            };
            let plain = Zeroizing::new(serde_json::to_vec(&file).unwrap_or_default());
            seal(&fresh, counter, &plain)
                .is_some_and(|bytes| fsutil::write_private_atomic(index, &bytes).is_ok())
        };
        if !wrote {
            undo(&made.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>());
            return Err(RotateError::Failed);
        }
        // 3. The blobs take their places, then the key entry follows.
        let placed = made
            .iter()
            .fold(true, |ok, (from, to)| rename_blob(to, from).is_ok() && ok);
        // The files are under the new key now, so memory follows even if the keyring entry
        // does not (a later write must use the key that opens the files).
        inner.key = Some(fresh);
        inner.counter = counter;
        inner.dirty = false;
        inner.status = Status::Stored;
        // A blob still waits under the new key: the next key stays, so `open` places it at the
        // next start (the index opens under that key).
        if !placed || keys.store(KEY_NAME, &record).is_err() {
            // `open` finishes this at the next start (the next key is still there).
            return Err(RotateError::Failed);
        }
        let _ = keys.delete(NEXT_KEY_NAME);
        Ok(())
    }
}

fn rename_blob(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if tests::FAIL_RENAME.with(std::cell::Cell::get) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    std::fs::rename(from, to)
}

/// Deletes the files of the blob folder that no item points to (what a crash left).
fn sweep(dir: &Path, items: &[Item]) {
    let known: HashSet<String> = items
        .iter()
        .flat_map(|i| i.files.iter().map(|f| format!("{}.blob", f.blob)))
        .collect();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !known.contains(&name) && e.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests;
