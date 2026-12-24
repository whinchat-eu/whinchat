//! Rotation of the cache keys: every account gets a new random data key, its log is written
//! again under that key, and the old key is overwritten in the keyring.
//!
//! Crash safety by a journal (`<cache>/rotation.journal`, account names and a phase, no
//! secrets) and by writing everything new next to the old data first:
//!
//! 1. **prepare** (journal says `prepare`): for each account a new key is stored in the
//!    keyring under `rot-next:<account>`, the log is written to `.rotation/<name>.new`
//!    under it and read back and counted. Nothing old is touched. A crash here is rolled
//!    back at the next start (new files and next keys removed).
//! 2. The journal is replaced atomically by `commit`: from here on the rotation is rolled
//!    forward, also after a crash.
//! 3. **commit**: for each account the old directory moves to `.rotation/<name>.old`, the new
//!    one takes its place, the new key replaces the account's keyring entry (the old key is
//!    gone), the next key is deleted and the old directory is removed. Every step can be
//!    repeated, so recovery runs the same steps.
//! 4. The journal is removed.
//!
//! The index lives in memory only and is not touched: it holds the same messages. See
//! `docs/cache.md` for what stays (plain text in memory, no secure erase of old files).

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};

use super::index::Index;
use super::record::Rec;
use super::segment::AccountStore;
use super::{Acct, Cache, DataKey, KeyRecord, PAGE, Slot, encode_name, lock};
use crate::core::fsutil;

const JOURNAL: &str = "rotation.journal";
const WORK: &str = ".rotation";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Prepare,
    Commit,
}

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    v: u32,
    phase: Phase,
    accounts: Vec<String>,
}

/// What a rotation did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RotateReport {
    /// Accounts that have a new key now.
    pub rotated: usize,
    /// Accounts left alone (no keyring answer, cache off).
    pub skipped: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotateError {
    /// The keyring did not answer, a file could not be written, or a check failed. The old
    /// keys and data are as they were (or the rotation is finished at the next start).
    Failed,
    /// Only with an injected stop: the "program" ended here (tests).
    Stopped,
}

fn next_name(account: &str) -> String {
    format!("rot-next:{account}")
}

/// Steps left before a simulated crash; `usize::MAX` in production.
struct Budget(usize);

impl Budget {
    fn step(&mut self) -> Result<(), RotateError> {
        if self.0 == 0 {
            return Err(RotateError::Stopped);
        }
        self.0 -= 1;
        Ok(())
    }
}

impl Cache {
    /// Takes the keys and the messages out of memory (the panic lock): every account goes
    /// back to "not looked at", its data key is wiped, and the index is replaced by an empty
    /// one whose old contents zeroise as they are dropped. Nothing on disk changes; the
    /// next use reads the cache again through the keyring (`load_all`).
    #[allow(dead_code)] // tests only: the panic lock uses `lock_keys` (cache/lock.rs)
    pub fn forget_memory(&self) {
        let entries: Vec<_> = lock(&self.0.accounts).values().cloned().collect();
        let mut guards: Vec<_> = entries.iter().map(|e| lock(e)).collect();
        for g in &mut guards {
            g.slot = Slot::Idle;
        }
        let max = self.index_read().max_docs();
        *self.index_write() = Index::new(max);
    }

    fn work_dir(&self) -> PathBuf {
        self.0.cfg.dir.join(WORK)
    }

    fn journal_path(&self) -> PathBuf {
        self.0.cfg.dir.join(JOURNAL)
    }

    fn new_dir(&self, account: &str) -> PathBuf {
        self.work_dir()
            .join(format!("{}.new", encode_name(account)))
    }

    fn old_dir(&self, account: &str) -> PathBuf {
        self.work_dir()
            .join(format!("{}.old", encode_name(account)))
    }

    fn write_journal(&self, phase: Phase, accounts: &[String]) -> Result<(), RotateError> {
        let j = Journal {
            v: 1,
            phase,
            accounts: accounts.to_vec(),
        };
        let bytes = serde_json::to_vec(&j).map_err(|_| RotateError::Failed)?;
        fsutil::write_private_atomic(&self.journal_path(), &bytes).map_err(|_| RotateError::Failed)
    }

    /// Gives every account of the cache a new data key (see the module text). Blocks; call it
    /// from the cache's worker. A rotation that fails leaves the old keys and data in use.
    pub fn rotate_keys(&self) -> Result<RotateReport, RotateError> {
        self.rotate_inner(&mut Budget(usize::MAX))
    }

    fn rotate_inner(&self, budget: &mut Budget) -> Result<RotateReport, RotateError> {
        let _one = lock(&self.0.rotating);
        if self.0.rotation_pending.load(Ordering::SeqCst) {
            return Err(RotateError::Failed);
        }
        let mut names = self.accounts_on_disk();
        names.extend(lock(&self.0.accounts).keys().cloned());
        names.sort();
        names.dedup();
        let entries: Vec<_> = names.iter().map(|n| self.entry(n)).collect();
        // All accounts stay locked until the end; nothing else takes two entry locks.
        let mut guards: Vec<_> = entries.iter().map(|e| lock(e)).collect();
        let mut ready: Vec<(String, usize)> = Vec::new();
        let mut report = RotateReport::default();
        for (i, (name, g)) in names.iter().zip(guards.iter_mut()).enumerate() {
            if self.activate(name, g, false).is_some() {
                ready.push((name.clone(), i));
            } else {
                report.skipped += 1;
            }
        }
        if ready.is_empty() {
            return Ok(report);
        }
        let accounts: Vec<String> = ready.iter().map(|(n, _)| n.clone()).collect();
        std::fs::create_dir_all(self.work_dir()).map_err(|_| RotateError::Failed)?;
        budget.step()?;
        self.write_journal(Phase::Prepare, &accounts)?;

        // 1. prepare
        let mut fresh: Vec<(DataKey, u64)> = Vec::new();
        for (name, i) in &ready {
            let Slot::Ready(acct) = &guards[*i].slot else {
                return self.abort_prepare(&accounts, RotateError::Failed);
            };
            match self.prepare_account(name, acct, budget) {
                Ok(k) => fresh.push(k),
                Err(e) => return self.abort_prepare(&accounts, e),
            }
        }
        // 2. commit point
        if budget.step().is_err() {
            return Err(RotateError::Stopped);
        }
        if self.write_journal(Phase::Commit, &accounts).is_err() {
            return self.abort_prepare(&accounts, RotateError::Failed);
        }
        // 3. commit
        for (k, ((name, i), (key, seq))) in ready.iter().zip(fresh).enumerate() {
            // An account whose commit did not finish (or did not start) must not go on with its
            // old key and store: its directory may already hold the new log. The accounts from
            // here on are closed; the next start finishes the journal.
            macro_rules! close_rest {
                () => {
                    for (_, j) in &ready[k..] {
                        guards[*j].slot = Slot::Idle;
                    }
                    // Not even reopened (and given a new key) before the journal is finished.
                    self.0.rotation_pending.store(true, Ordering::SeqCst);
                };
            }
            if let Err(e) = budget.step() {
                close_rest!();
                return Err(e);
            }
            match self.commit_account(name, &key, seq, budget) {
                Ok(true) => {}
                Ok(false) => {
                    // Cannot happen after a verified prepare; the journal stays and the next
                    // start finishes or reports. The cache stays closed until then.
                    close_rest!();
                    return Err(RotateError::Failed);
                }
                Err(e) => {
                    close_rest!();
                    return Err(e);
                }
            }
            let dir = self.dir_of(name).ok_or(RotateError::Failed)?;
            let reopened = AccountStore::open(&dir, name, key.clone(), &mut |_| {});
            match (&mut guards[*i].slot, reopened) {
                (Slot::Ready(acct), Ok((store, _))) => {
                    acct.store = store;
                    acct.key = key;
                    acct.checkpointed_seq = seq;
                    acct.appended = 0;
                    acct.dead = 0;
                }
                (slot, _) => *slot = Slot::Idle,
            }
            report.rotated += 1;
        }
        // 4. done
        budget.step()?;
        let _ = std::fs::remove_file(self.journal_path());
        let _ = std::fs::remove_dir(self.work_dir());
        Ok(report)
    }

    /// Writes the new log of one account next to the old one and checks it. Returns the new
    /// key and the sequence number its log ends at.
    fn prepare_account(
        &self,
        name: &str,
        acct: &Acct,
        budget: &mut Budget,
    ) -> Result<(DataKey, u64), RotateError> {
        let key = DataKey::generate().ok_or(RotateError::Failed)?;
        let dir = self.new_dir(name);
        let _ = std::fs::remove_dir_all(&dir);
        // Numbers go on from the old log, so they never fall below the keyring's counter.
        let base = acct.store.last_seq().max(acct.checkpointed_seq);
        let mut store =
            AccountStore::create(&dir, name, key.clone(), base).map_err(|_| RotateError::Failed)?;
        let mut recs: Vec<Rec> = Vec::new();
        for chunk in acct
            .convs
            .values()
            .cloned()
            .collect::<Vec<_>>()
            .chunks(PAGE)
        {
            recs.push(Rec::Convs {
                list: chunk.to_vec(),
            });
        }
        for chunk in self.index_read().all_of(name).chunks(PAGE) {
            recs.push(Rec::Msgs {
                list: chunk.to_vec(),
            });
        }
        store.rewrite(&recs).map_err(|_| RotateError::Failed)?;
        store.sync().map_err(|_| RotateError::Failed)?;
        let seq = store.last_seq();
        // Read it back under the new key: every record there, nothing bad.
        let mut n = 0usize;
        let (_, report) = AccountStore::open(&dir, name, key.clone(), &mut |_| n += 1)
            .map_err(|_| RotateError::Failed)?;
        if n != recs.len() || report.bad != 0 || report.gaps != 0 || report.last_seq != seq {
            return Err(RotateError::Failed);
        }
        budget.step()?;
        // Only now the next key goes to the keyring (with the counter of the new log).
        self.0
            .cfg
            .keys
            .store(
                &next_name(name),
                &KeyRecord {
                    key: key.clone(),
                    counter: seq,
                },
            )
            .map_err(|_| RotateError::Failed)?;
        Ok((key, seq))
    }

    /// Takes back a rotation that did not get past the prepare step.
    fn abort_prepare(
        &self,
        accounts: &[String],
        e: RotateError,
    ) -> Result<RotateReport, RotateError> {
        if e == RotateError::Stopped {
            return Err(e); // a simulated crash leaves everything as it is
        }
        self.rollback(accounts);
        Err(e)
    }

    fn rollback(&self, accounts: &[String]) {
        for a in accounts {
            let _ = std::fs::remove_dir_all(self.new_dir(a));
            let _ = self.0.cfg.keys.delete(&next_name(a));
        }
        let _ = std::fs::remove_file(self.journal_path());
        let _ = std::fs::remove_dir(self.work_dir());
    }

    /// The commit steps of one account; every step may be repeated. `Ok(false)`: the
    /// keyring did not answer.
    fn commit_account(
        &self,
        name: &str,
        key: &DataKey,
        seq: u64,
        budget: &mut Budget,
    ) -> Result<bool, RotateError> {
        let Some(dir) = self.dir_of(name) else {
            return Ok(false);
        };
        let (new, old) = (self.new_dir(name), self.old_dir(name));
        if new.is_dir() {
            let _ = std::fs::remove_dir_all(&old);
            if dir.exists() {
                std::fs::rename(&dir, &old).map_err(|_| RotateError::Failed)?;
            }
            budget.step()?;
            std::fs::rename(&new, &dir).map_err(|_| RotateError::Failed)?;
        }
        budget.step()?;
        let rec = KeyRecord {
            key: key.clone(),
            counter: seq,
        };
        if self.0.cfg.keys.store(name, &rec).is_err() {
            return Ok(false);
        }
        budget.step()?;
        let _ = self.0.cfg.keys.delete(&next_name(name));
        let _ = std::fs::remove_dir_all(&old);
        Ok(true)
    }

    /// Finishes or takes back a rotation that a crash interrupted. Runs when the cache is
    /// created and at every tick while it is pending. If the keyring does not answer, the
    /// journal stays and no account is opened (`rotation_pending`) until it does.
    pub(super) fn recover_rotation(&self) {
        let _one = lock(&self.0.rotating);
        let Some(bytes) = fsutil::read_bytes_bounded(&self.journal_path(), 1 << 20) else {
            // No journal: whatever is in the work folder was never committed.
            let _ = std::fs::remove_dir_all(self.work_dir());
            self.0.rotation_pending.store(false, Ordering::SeqCst);
            return;
        };
        let Ok(j) = serde_json::from_slice::<Journal>(&bytes) else {
            // A damaged journal tells nothing: the old data and keys were never touched
            // before the commit point, and the journal is written whole (atomically), so this
            // only happens by outside damage. Keep the old state.
            let _ = std::fs::remove_file(self.journal_path());
            return;
        };
        if j.phase == Phase::Prepare {
            self.rollback(&j.accounts);
            self.0.rotation_pending.store(false, Ordering::SeqCst);
            return;
        }
        for name in &j.accounts {
            let Ok(next) = self.0.cfg.keys.load(&next_name(name)) else {
                self.0.rotation_pending.store(true, Ordering::SeqCst);
                return;
            };
            let Some(dir) = self.dir_of(name) else {
                continue;
            };
            let (new, old) = (self.new_dir(name), self.old_dir(name));
            match next {
                Some(rec) => {
                    if new.is_dir() {
                        let _ = std::fs::remove_dir_all(&old);
                        if dir.exists() && std::fs::rename(&dir, &old).is_err() {
                            self.0.rotation_pending.store(true, Ordering::SeqCst);
                            return;
                        }
                        if std::fs::rename(&new, &dir).is_err() {
                            self.0.rotation_pending.store(true, Ordering::SeqCst);
                            return;
                        }
                    }
                    if self.0.cfg.keys.store(name, &rec).is_err() {
                        self.0.rotation_pending.store(true, Ordering::SeqCst);
                        return;
                    }
                    let _ = self.0.cfg.keys.delete(&next_name(name));
                }
                None => {
                    // The key was stored and the next key deleted already (or never made).
                    let _ = std::fs::remove_dir_all(&new);
                }
            }
            let _ = std::fs::remove_dir_all(&old);
        }
        let _ = std::fs::remove_file(self.journal_path());
        let _ = std::fs::remove_dir(self.work_dir());
        self.0.rotation_pending.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
impl Cache {
    /// A rotation that "crashes" after `steps` steps.
    pub(super) fn rotate_keys_crashing_after(
        &self,
        steps: usize,
    ) -> Result<RotateReport, RotateError> {
        self.rotate_inner(&mut Budget(steps))
    }
}
