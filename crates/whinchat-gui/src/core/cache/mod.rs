//! The encrypted message cache: offline reading and search across accounts.
//!
//! One append-only encrypted log per account (`segment.rs`) in
//! `<data>/whinchat/cache/<account>/`, each record sealed with
//! XChaCha20-Poly1305 under a random per-account data key that lives only in the
//! OS keyring (`keystore.rs`). Without a keyring an account's cache stays
//! off; there is no unencrypted fallback. The decrypted messages and the
//! full-text index live in RAM only (`index.rs`), built in a background
//! thread at start and kept current as messages arrive, change and go.
//! `docs/cache.md` has the format, the threat model and the limits.

mod crypto;
#[cfg(test)]
mod fault_tests;
#[cfg(test)]
mod filter_tests;
mod filters;
mod index;
mod keystore;
mod lock;
#[cfg(test)]
mod perf;
mod record;
mod retention;
mod rotate;
mod segment;
#[cfg(test)]
mod tests;
mod text;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use serde::{Deserialize, Serialize};
use whinchat_protocol::{Conversation, Event, Message};

use crate::core::fsutil;
pub use crypto::DataKey;
pub use filters::{PersonRow, parse_filters};
use index::{Change, Index};
pub use index::{Filters, Found};
#[cfg(test)]
pub use keystore::KeyStoreError;
#[cfg(test)]
pub use keystore::MemoryKeyStore;
pub(crate) use keystore::init_store;
pub use keystore::{KeyRecord, KeyStore, SystemKeyStore};
use record::{CachedMsg, ConvMeta, Rec};
pub use retention::Retention;
#[cfg(test)]
pub use rotate::RotateError;
use segment::AccountStore;

#[cfg(fuzzing)]
pub use segment::fuzz_parse;

/// The default bound of messages in memory (and so in the index).
pub const DEFAULT_MAX_INDEXED: usize = 200_000;
/// A checkpoint (the keyring's counter) after this many appended records.
const CHECKPOINT_EVERY: usize = 256;
/// How long an account waits before it asks a missing keyring again.
const KEYRING_RETRY_MS: i64 = 5 * 60 * 1000;
/// How long an account waits before it tries a disk that failed again.
const DISK_RETRY_MS: i64 = 60 * 1000;
/// How often the log is written again from memory after a write failed (what was lost comes back).
const HEAL_RETRY_MS: i64 = 60 * 1000;
/// Messages per record.
const PAGE: usize = 100;
/// Bytes of messages per record, below what a record may hold ([`record::MAX_PLAIN`]).
const PAGE_BYTES: usize = record::MAX_PLAIN - 64 * 1024;

/// The messages as records of at most [`PAGE`] messages and [`PAGE_BYTES`] bytes, so a run
/// of large messages never makes a record that cannot be written. A message too big for any
/// record is left out of the log (it could not be written; memory keeps it for this run).
fn msg_recs(list: &[CachedMsg]) -> Vec<Rec> {
    let mut out = Vec::new();
    let (mut page, mut bytes) = (Vec::new(), 0usize);
    for m in list {
        let n = serde_json::to_vec(m).map_or(usize::MAX, |v| v.len().saturating_add(1));
        if n > PAGE_BYTES {
            continue;
        }
        if page.len() == PAGE || bytes + n > PAGE_BYTES {
            out.push(Rec::Msgs {
                list: std::mem::take(&mut page),
            });
            bytes = 0;
        }
        bytes += n;
        page.push(m.clone());
    }
    if !page.is_empty() {
        out.push(Rec::Msgs { list: page });
    }
    out
}

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// How the cache is set up.
#[derive(Clone)]
pub struct Config {
    /// `<data>/whinchat/cache`.
    pub dir: PathBuf,
    pub keys: Arc<dyn KeyStore>,
    /// Milliseconds since the epoch; tests inject their own.
    pub clock: Clock,
    /// Used when `settings.json` names no bound.
    pub max_indexed: usize,
    /// An organisation's limit on what is kept, in days; no setting keeps more.
    pub max_days: Option<u32>,
}

impl Config {
    pub fn new(dir: PathBuf, keys: Arc<dyn KeyStore>) -> Self {
        Self {
            dir,
            keys,
            clock: Arc::new(crate::core::state::now_ms),
            max_indexed: DEFAULT_MAX_INDEXED,
            max_days: None,
        }
    }
}

/// `<cache>/settings.json`: the retention of each account and the bound.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct SettingsFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    retention: BTreeMap<String, String>,
    #[serde(default)]
    max_indexed: Option<usize>,
}

/// What one account's cache is doing, for the settings page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountView {
    pub retention: Retention,
    /// `ok`, `off`, `no-keyring`, `write-failed`, `altered`, `rolled-back`.
    pub state: &'static str,
    pub bytes: u64,
    pub messages: usize,
}

/// An account's cache in memory.
struct Acct {
    store: AccountStore,
    key: DataKey,
    convs: BTreeMap<String, ConvMeta>,
    dead: usize,
    appended: usize,
    checkpointed_seq: u64,
    altered: bool,
    rolled_back: bool,
    /// A write failed (a full or unwritable disk): what is in memory is not all on the disk.
    write_failed: bool,
    /// The earliest time of the next try to write the whole log again.
    heal_at: i64,
}

/// Why an account could not be opened.
enum OpenFail {
    /// The keyring did not answer.
    Keyring,
    /// The folder or the files could not be read or written.
    Disk,
}

enum Slot {
    /// Not looked at yet.
    Idle,
    Ready(Box<Acct>),
    /// The keyring did not answer; ask again after this time.
    NoKeyring(i64),
    /// The disk did not take the folder or the files; try again after this time.
    DiskFailed(i64),
}

struct Entry {
    retention: Retention,
    slot: Slot,
}

struct Shared {
    cfg: Config,
    settings: Mutex<SettingsFile>,
    accounts: Mutex<HashMap<String, Arc<Mutex<Entry>>>>,
    index: RwLock<Index>,
    building: AtomicBool,
    /// A key rotation was interrupted and could not be finished yet (the keyring did not
    /// answer): no account is opened until it is (see `rotate.rs`).
    rotation_pending: AtomicBool,
    /// One rotation at a time.
    rotating: Mutex<()>,
    /// The panic lock is on: no key is loaded and nothing is read or written (`lock.rs`).
    locked: AtomicBool,
}

/// The cache of all accounts. Cheap to clone; all clones are the same cache.
#[derive(Clone)]
pub struct Cache(Arc<Shared>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A file name for an account key: letters, digits, `-` and `_` stay, every
/// other byte becomes `%XX`, so no key can climb out of the directory or be
/// confused with another.
fn encode_name(account: &str) -> String {
    let mut out = String::new();
    for b in account.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode_name(name: &str) -> Option<String> {
    let bytes = name.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = name.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok().filter(|s| !s.is_empty())
}

impl Cache {
    pub fn new(cfg: Config) -> Self {
        let settings: SettingsFile = fsutil::read_bounded(&cfg.dir.join("settings.json"), 1 << 20)
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let max = settings.max_indexed.unwrap_or(cfg.max_indexed);
        let cache = Self(Arc::new(Shared {
            cfg,
            settings: Mutex::new(settings),
            accounts: Mutex::new(HashMap::new()),
            index: RwLock::new(Index::new(max)),
            building: AtomicBool::new(false),
            rotation_pending: AtomicBool::new(false),
            rotating: Mutex::new(()),
            locked: AtomicBool::new(false),
        }));
        cache.recover_rotation();
        cache
    }

    fn now(&self) -> i64 {
        (self.0.cfg.clock)()
    }

    fn dir_of(&self, account: &str) -> Option<PathBuf> {
        (!account.is_empty()).then(|| self.0.cfg.dir.join(encode_name(account)))
    }

    fn entry(&self, account: &str) -> Arc<Mutex<Entry>> {
        let mut map = lock(&self.0.accounts);
        map.entry(account.to_string())
            .or_insert_with(|| {
                let retention = lock(&self.0.settings)
                    .retention
                    .get(account)
                    .and_then(|n| Retention::from_name(n))
                    .unwrap_or(Retention::DEFAULT)
                    .clamped(self.0.cfg.max_days);
                Arc::new(Mutex::new(Entry {
                    retention,
                    slot: Slot::Idle,
                }))
            })
            .clone()
    }

    fn save_settings(&self) {
        let text = {
            let mut s = lock(&self.0.settings);
            s.version = 1;
            serde_json::to_string_pretty(&*s).unwrap_or_default()
        };
        if let Err(e) =
            fsutil::write_private_atomic(&self.0.cfg.dir.join("settings.json"), text.as_bytes())
        {
            tracing::debug!("the cache settings were not saved: {}", e.kind());
        }
    }

    fn index_write(&self) -> std::sync::RwLockWriteGuard<'_, Index> {
        self.0.index.write().unwrap_or_else(PoisonError::into_inner)
    }

    fn index_read(&self) -> std::sync::RwLockReadGuard<'_, Index> {
        self.0.index.read().unwrap_or_else(PoisonError::into_inner)
    }

    // ---- loading ----

    /// Looks at the account's cache: reads it into memory, or makes it (when
    /// `create`) with a new key. `None` when the cache of the account is off,
    /// has no key store or does not exist (and is not to be created).
    fn activate<'a>(
        &self,
        account: &str,
        entry: &'a mut Entry,
        create: bool,
    ) -> Option<&'a mut Acct> {
        if entry.retention == Retention::Off
            || self.0.rotation_pending.load(Ordering::SeqCst)
            || self.0.locked.load(Ordering::SeqCst)
        {
            return None;
        }
        let now = self.now();
        match entry.slot {
            Slot::Ready(_) => {}
            Slot::NoKeyring(retry) | Slot::DiskFailed(retry) if now < retry => return None,
            _ => {
                let dir = self.dir_of(account)?;
                let exists = dir.is_dir();
                if !exists && !create {
                    return None;
                }
                match self.open_account(account, &dir, exists) {
                    Ok(acct) => entry.slot = Slot::Ready(Box::new(acct)),
                    Err(OpenFail::Keyring) => {
                        entry.slot = Slot::NoKeyring(now + KEYRING_RETRY_MS);
                        return None;
                    }
                    Err(OpenFail::Disk) => {
                        entry.slot = Slot::DiskFailed(now + DISK_RETRY_MS);
                        return None;
                    }
                }
            }
        }
        let Slot::Ready(acct) = &mut entry.slot else {
            return None;
        };
        Some(acct)
    }

    /// `Err` when the keyring cannot be used.
    fn open_account(&self, account: &str, dir: &Path, exists: bool) -> Result<Acct, OpenFail> {
        let keys = &self.0.cfg.keys;
        let found = keys.load(account).map_err(|_| OpenFail::Keyring)?;
        if let Some(rec) = found
            && exists
        {
            let mut convs = BTreeMap::new();
            let mut dead = 0usize;
            let (mut store, report) = AccountStore::open(dir, account, rec.key.clone(), &mut |r| {
                self.apply(account, r, &mut convs, &mut dead);
            })
            .map_err(|_| OpenFail::Disk)?;
            if report.good == 0 && report.bad > 0 {
                // Nothing opens under this key: the data is useless. It is a cache: start over.
                self.index_write().remove_account(account);
                let _ = std::fs::remove_dir_all(dir);
                return self.create_account(account, dir, rec.key, 0, true);
            }
            let rolled_back = report.last_seq < rec.counter;
            if rolled_back {
                // The files are older than the keyring says: nothing of them is used. New
                // records count on from the keyring's number, so the next start does not
                // take them for a rollback again.
                self.index_write().remove_account(account);
                convs.clear();
                dead = 0;
                store.skip_to(rec.counter);
                let _ = store.rewrite(&[]);
            }
            return Ok(Acct {
                checkpointed_seq: rec.counter.max(report.last_seq),
                store,
                key: rec.key,
                convs,
                dead,
                appended: 0,
                altered: report.altered(),
                rolled_back,
                write_failed: false,
                heal_at: 0,
            });
        }
        // No key, or no data: whatever data exists cannot be read any more.
        if exists {
            self.index_write().remove_account(account);
            let _ = std::fs::remove_dir_all(dir);
        }
        let key = DataKey::generate().ok_or(OpenFail::Keyring)?;
        self.create_account(account, dir, key, 0, false)
    }

    fn create_account(
        &self,
        account: &str,
        dir: &Path,
        key: DataKey,
        counter: u64,
        replace_key: bool,
    ) -> Result<Acct, OpenFail> {
        let key = if replace_key {
            DataKey::generate().ok_or(OpenFail::Keyring)?
        } else {
            key
        };
        // The key goes to the keyring before anything is written.
        self.0
            .cfg
            .keys
            .store(
                account,
                &KeyRecord {
                    key: key.clone(),
                    counter,
                },
            )
            .map_err(|_| OpenFail::Keyring)?;
        let store =
            AccountStore::create(dir, account, key.clone(), counter).map_err(|_| OpenFail::Disk)?;
        Ok(Acct {
            store,
            key,
            convs: BTreeMap::new(),
            dead: 0,
            appended: 0,
            checkpointed_seq: counter,
            altered: false,
            rolled_back: false,
            write_failed: false,
            heal_at: 0,
        })
    }

    /// Applies a record read from disk to the memory.
    fn apply(
        &self,
        account: &str,
        rec: Rec,
        convs: &mut BTreeMap<String, ConvMeta>,
        dead: &mut usize,
    ) {
        let mut ix = self.index_write();
        match rec {
            Rec::Convs { list } => {
                for c in list {
                    *dead += usize::from(convs.insert(c.id.clone(), c).is_some());
                }
            }
            Rec::Msgs { list } => {
                for m in &list {
                    *dead += usize::from(ix.upsert(account, m) == Change::Replaced);
                }
            }
            Rec::Del { conv, id } => *dead += 1 + usize::from(ix.remove(account, &conv, &id)),
            Rec::DelConv { conv } => {
                *dead += 1 + ix.remove_conversation(account, &conv);
                convs.remove(&conv);
            }
            Rec::Prune { before_ms } => *dead += 1 + ix.prune_before(account, before_ms),
        }
    }

    /// Reads every account that has a cache on disk, applies the retention and the
    /// bound. Blocks; `start_loading` runs it in a thread.
    pub fn load_all(&self) {
        self.recover_rotation();
        for name in self.accounts_on_disk() {
            let entry = self.entry(&name);
            {
                let mut e = lock(&entry);
                if e.retention == Retention::Off {
                    drop(e);
                    self.wipe_account(&name);
                    continue;
                }
                if self.activate(&name, &mut e, false).is_some() {
                    self.prune_entry(&name, &mut e);
                }
            }
            self.enforce_bound();
        }
        self.0.building.store(false, Ordering::SeqCst);
    }

    /// Builds the index in a background thread; `done` runs when it is ready.
    pub fn start_loading(&self, done: impl FnOnce() + Send + 'static) {
        self.0.building.store(true, Ordering::SeqCst);
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("cache-index".into())
            .spawn(move || {
                me.load_all();
                done();
            });
        if spawned.is_err() {
            self.0.building.store(false, Ordering::SeqCst);
        }
    }

    /// The index is still being built (results may be incomplete).
    pub fn building(&self) -> bool {
        self.0.building.load(Ordering::SeqCst)
    }

    fn accounts_on_disk(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.0.cfg.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            // Only the canonical spelling: the rotation workspace (`.rotation`) is no account.
            .filter_map(|e| {
                decode_name(e.file_name().to_str()?)
                    .filter(|a| encode_name(a) == e.file_name().to_str().unwrap_or_default())
            })
            .collect();
        v.sort();
        v
    }

    // ---- storing ----

    fn append(acct: &mut Acct, rec: &Rec) {
        if let Err(e) = acct.store.append(rec) {
            tracing::debug!("a cache record was not written: {}", e.kind());
            acct.write_failed = true;
            return;
        }
        acct.appended += 1;
    }

    /// The upkeep after a write: the keyring's counter, a compaction.
    fn upkeep(&self, account: &str, acct: &mut Acct) {
        if acct.appended >= CHECKPOINT_EVERY {
            self.checkpoint_acct(account, acct);
        }
        let live = self.index_read().count(account);
        if acct.dead >= 1000 && acct.dead > live {
            self.compact(account, acct);
        } else if acct.write_failed {
            // A write failed: after a pause the log is written again from memory, so that what
            // the disk missed comes back as soon as the disk works (at most once a minute).
            if acct.heal_at == 0 {
                acct.heal_at = self.now() + HEAL_RETRY_MS;
            } else if self.now() >= acct.heal_at {
                acct.heal_at = self.now() + HEAL_RETRY_MS;
                self.compact(account, acct);
            }
        }
    }

    fn checkpoint_acct(&self, account: &str, acct: &mut Acct) {
        let seq = acct.store.last_seq();
        // Never lower the counter: after a rollback the log is below it, and writing the
        // lower number would erase the evidence and allow the next rollback unseen.
        if seq <= acct.checkpointed_seq {
            return;
        }
        let _ = acct.store.sync();
        let rec = KeyRecord {
            key: acct.key.clone(),
            counter: seq,
        };
        if self.0.cfg.keys.store(account, &rec).is_ok() {
            acct.checkpointed_seq = seq;
            acct.appended = 0;
        }
    }

    /// Rewrites the log with what is alive (messages in memory and the conversations).
    fn compact(&self, account: &str, acct: &mut Acct) {
        let mut recs = Vec::new();
        let convs: Vec<ConvMeta> = acct.convs.values().cloned().collect();
        for chunk in convs.chunks(PAGE) {
            recs.push(Rec::Convs {
                list: chunk.to_vec(),
            });
        }
        recs.extend(msg_recs(&self.index_read().all_of(account)));
        if acct.store.rewrite(&recs).is_ok() {
            acct.dead = 0;
            acct.write_failed = false;
            acct.heal_at = 0;
            self.checkpoint_acct(account, acct);
        }
    }

    /// Removes what the retention no longer keeps.
    fn prune_entry(&self, account: &str, entry: &mut Entry) {
        let Some(cutoff) = entry.retention.cutoff(self.now()) else {
            return;
        };
        let Slot::Ready(acct) = &mut entry.slot else {
            return;
        };
        let removed = self.index_write().prune_before(account, cutoff);
        let stale: Vec<String> = acct
            .convs
            .values()
            .filter(|c| c.last_activity_ms.is_some_and(|t| t < cutoff))
            .filter(|c| self.index_read().conversation(account, &c.id, 1).is_empty())
            .map(|c| c.id.clone())
            .collect();
        if removed == 0 && stale.is_empty() {
            return;
        }
        acct.dead += removed + 1;
        Self::append(acct, &Rec::Prune { before_ms: cutoff });
        for id in stale {
            acct.convs.remove(&id);
            Self::append(acct, &Rec::DelConv { conv: id });
        }
        self.upkeep(account, acct);
        if removed > 0 {
            // The expired records leave the disk too: the log is written again without them and
            // the old segments are overwritten and unlinked.
            self.compact(account, acct);
        }
    }

    /// Drops the oldest messages above the memory bound, and records the cutoffs so
    /// they do not come back at the next start.
    fn enforce_bound(&self) {
        let cutoffs = self.index_write().enforce_bound();
        for (account, before_ms, removed) in cutoffs {
            let entry = self.entry(&account);
            let mut e = lock(&entry);
            if let Slot::Ready(acct) = &mut e.slot {
                // The dropped messages are dead records in the log: counted, so that the log is
                // written again without them and does not grow past the bound.
                acct.dead += 1 + removed;
                Self::append(acct, &Rec::Prune { before_ms });
                self.upkeep(&account, acct);
            }
        }
    }

    /// Runs `f` on the account's cache, loading or creating it first.
    fn with_acct<R>(
        &self,
        account: &str,
        create: bool,
        f: impl FnOnce(&mut Acct, Retention) -> R,
    ) -> Option<R> {
        let entry = self.entry(account);
        let mut e = lock(&entry);
        let retention = e.retention;
        let acct = self.activate(account, &mut e, create)?;
        Some(f(acct, retention))
    }

    /// Stores messages (those within the retention; deleted ones are removed).
    /// Only what is new or changed is written. Returns how many were written.
    pub fn store_messages(&self, account: &str, messages: &[Message]) -> usize {
        let now = self.now();
        let n = self
            .with_acct(account, true, |acct, retention| {
                let cutoff = retention.cutoff(now);
                let mut changed = Vec::new();
                let mut deleted = Vec::new();
                {
                    let mut ix = self.index_write();
                    for m in messages {
                        let cm = CachedMsg::from_message(m, now);
                        if m.deleted {
                            if ix.remove(account, &cm.conv, &cm.id) {
                                deleted.push((cm.conv, cm.id));
                            }
                        } else if cutoff.is_none_or(|c| cm.time() >= c) {
                            match ix.upsert(account, &cm) {
                                Change::Unchanged => {}
                                Change::Added => changed.push(cm),
                                Change::Replaced => {
                                    acct.dead += 1;
                                    changed.push(cm);
                                }
                            }
                        }
                    }
                }
                let n = changed.len();
                for rec in msg_recs(&changed) {
                    Self::append(acct, &rec);
                }
                for (conv, id) in deleted {
                    acct.dead += 2;
                    Self::append(acct, &Rec::Del { conv, id });
                }
                self.upkeep(account, acct);
                n
            })
            .unwrap_or(0);
        if n > 0 {
            self.enforce_bound();
        }
        n
    }

    /// Stores the conversation list (what changed).
    pub fn store_conversations(&self, account: &str, list: &[Conversation]) {
        self.with_acct(account, true, |acct, _| {
            let changed: Vec<ConvMeta> = list
                .iter()
                .map(ConvMeta::from_conversation)
                .filter(|c| acct.convs.get(&c.id) != Some(c))
                .collect();
            for c in &changed {
                acct.dead += usize::from(acct.convs.insert(c.id.clone(), c.clone()).is_some());
            }
            for chunk in changed.chunks(PAGE) {
                Self::append(
                    acct,
                    &Rec::Convs {
                        list: chunk.to_vec(),
                    },
                );
            }
            self.upkeep(account, acct);
        });
    }

    /// Mirrors a live event: a new or edited message is stored, a deleted one removed.
    pub fn apply_event(&self, account: &str, event: &Event) {
        match event {
            Event::Message(m) | Event::MessageEdited(m) => {
                self.store_messages(account, std::slice::from_ref(m));
            }
            Event::MessageDeleted {
                conversation,
                message,
            } => {
                self.delete_message(account, &conversation.0, &message.0);
            }
            _ => {}
        }
    }

    pub fn delete_message(&self, account: &str, conv: &str, id: &str) {
        self.with_acct(account, false, |acct, _| {
            if self.index_write().remove(account, conv, id) {
                acct.dead += 2;
                Self::append(
                    acct,
                    &Rec::Del {
                        conv: conv.to_string(),
                        id: id.to_string(),
                    },
                );
                self.upkeep(account, acct);
            }
        });
    }

    // ---- reading ----

    /// The conversations known to the cache, newest first (for an account that is offline).
    pub fn conversations(&self, account: &str) -> Vec<Conversation> {
        self.with_acct(account, false, |acct, _| {
            let mut v: Vec<Conversation> =
                acct.convs.values().map(ConvMeta::to_conversation).collect();
            v.sort_by_key(|c| std::cmp::Reverse(c.last_activity_ms));
            v
        })
        .unwrap_or_default()
    }

    /// The newest `limit` messages of a conversation, oldest first.
    pub fn messages(&self, account: &str, conv: &str, limit: usize) -> Vec<Message> {
        // Loads the account first when the background thread has not got there.
        if self.with_acct(account, false, |_, _| ()).is_none() {
            return Vec::new();
        }
        self.index_read()
            .conversation(account, conv, limit)
            .iter()
            .map(CachedMsg::to_message)
            .collect()
    }

    /// A message with up to `before` before and `after` after it.
    pub fn around(
        &self,
        account: &str,
        conv: &str,
        id: &str,
        before: usize,
        after: usize,
    ) -> Vec<Message> {
        if self.with_acct(account, false, |_, _| ()).is_none() {
            return Vec::new();
        }
        self.index_read()
            .around(account, conv, id, before, after)
            .iter()
            .map(CachedMsg::to_message)
            .collect()
    }

    /// The newest `limit` messages of an account that mention it, newest first (the "@ me" view).
    pub fn mentions(&self, account: &str, limit: usize) -> Vec<Message> {
        if self.with_acct(account, false, |_, _| ()).is_none() {
            return Vec::new();
        }
        self.index_read()
            .mentions_of(account, limit)
            .iter()
            .map(CachedMsg::to_message)
            .collect()
    }

    /// Searches all accounts (or those of the filter). `building` tells that the
    /// index is still being filled.
    pub fn search(&self, query: &str, filters: &Filters, limit: usize) -> (Found, bool) {
        let found = self.index_read().search(query, filters, limit, self.now());
        (found, self.building())
    }

    /// The writers the index knows (for the person filter of the search), see `Index::people`.
    pub fn people(&self, accounts: &[String], query: &str, limit: usize) -> Vec<PersonRow> {
        self.index_read().people(accounts, query, limit)
    }

    // ---- settings, deleting ----

    #[cfg(test)]
    pub fn retention(&self, account: &str) -> Retention {
        lock(&self.entry(account)).retention
    }

    /// Sets the retention. `Off` wipes the account's cache at once; a shorter one prunes now.
    pub fn set_retention(&self, account: &str, retention: Retention) {
        let retention = retention.clamped(self.0.cfg.max_days);
        {
            let entry = self.entry(account);
            lock(&entry).retention = retention;
            lock(&self.0.settings)
                .retention
                .insert(account.to_string(), retention.name().to_string());
        }
        self.save_settings();
        if retention == Retention::Off {
            self.wipe_account(account);
        } else {
            let entry = self.entry(account);
            let mut e = lock(&entry);
            if self.activate(account, &mut e, false).is_some() {
                self.prune_entry(account, &mut e);
            }
        }
    }

    /// Deletes the cache and the key of one account (its retention setting stays).
    pub fn wipe_account(&self, account: &str) {
        let entry = self.entry(account);
        let mut e = lock(&entry);
        e.slot = Slot::Idle;
        self.index_write().remove_account(account);
        if let Some(dir) = self.dir_of(account) {
            let _ = super::shred::remove_dir_all(&dir);
        }
        let _ = self.0.cfg.keys.delete(account);
    }

    /// The account is gone for good: its cache, its key and its setting.
    pub fn remove_account(&self, account: &str) {
        self.wipe_account(account);
        lock(&self.0.accounts).remove(account);
        if lock(&self.0.settings).retention.remove(account).is_some() {
            self.save_settings();
        }
    }

    /// "Clear all caches": every account's cache and key; the settings stay.
    pub fn clear_all(&self) {
        let mut names = self.accounts_on_disk();
        names.extend(lock(&self.0.accounts).keys().cloned());
        names.sort();
        names.dedup();
        for n in names {
            self.wipe_account(&n);
        }
    }

    /// "Delete all local data": every cache, every key (also of the accounts in
    /// `known`, which may have a key and no directory), the settings, the directory.
    pub fn wipe_everything(&self, known: &[String]) {
        self.clear_all();
        for k in known {
            let _ = self.0.cfg.keys.delete(k);
        }
        lock(&self.0.accounts).clear();
        *lock(&self.0.settings) = SettingsFile::default();
        let _ = std::fs::remove_dir_all(&self.0.cfg.dir);
    }

    // ---- upkeep, status ----

    /// Call about once a minute: the keyring's counters and the pruning by the retention.
    pub fn tick(&self) {
        if self.0.rotation_pending.load(Ordering::SeqCst) {
            self.recover_rotation();
        }
        let entries: Vec<(String, Arc<Mutex<Entry>>)> = lock(&self.0.accounts)
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (account, entry) in entries {
            let mut e = lock(&entry);
            // Every minute, so that a short self-destruct period (one hour) is kept to the minute.
            self.prune_entry(&account, &mut e);
            if let Slot::Ready(acct) = &mut e.slot {
                self.checkpoint_acct(&account, acct);
            }
        }
    }

    /// Writes the pending counters (when the program ends).
    pub fn checkpoint(&self) {
        let entries: Vec<(String, Arc<Mutex<Entry>>)> = lock(&self.0.accounts)
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (account, entry) in entries {
            if let Slot::Ready(acct) = &mut lock(&entry).slot {
                self.checkpoint_acct(&account, acct);
            }
        }
    }

    /// The numbers for the settings page, for each of `accounts`.
    pub fn status(&self, accounts: &[String]) -> BTreeMap<String, AccountView> {
        accounts
            .iter()
            .map(|a| {
                let entry = self.entry(a);
                let e = lock(&entry);
                let state = match (&e.slot, e.retention) {
                    (_, Retention::Off) => "off",
                    (Slot::NoKeyring(_), _) => "no-keyring",
                    (Slot::DiskFailed(_), _) => "write-failed",
                    (Slot::Ready(acct), _) if acct.write_failed => "write-failed",
                    (Slot::Ready(acct), _) if acct.rolled_back => "rolled-back",
                    (Slot::Ready(acct), _) if acct.altered => "altered",
                    _ => "ok",
                };
                let bytes = self.dir_of(a).map_or(0, |d| dir_size(&d));
                let view = AccountView {
                    retention: e.retention,
                    state,
                    bytes,
                    messages: self.index_read().count(a),
                };
                (a.clone(), view)
            })
            .collect()
    }

    /// The messages in memory (and in the index), all accounts.
    pub fn indexed(&self) -> usize {
        self.index_read().live()
    }
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(std::fs::Metadata::is_file)
        .map(|m| m.len())
        .sum()
}
