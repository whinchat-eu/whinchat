//! The panic lock's side of the cache: the keys and everything decrypted leave the memory, and
//! nothing is read or written until the lock is lifted.

use std::sync::atomic::Ordering;

use super::{Cache, Index, Slot, lock};

impl Cache {
    /// Whether the panic lock is on.
    #[cfg(test)]
    pub fn is_locked(&self) -> bool {
        self.0.locked.load(Ordering::SeqCst)
    }

    /// Stops all reading and writing at once. Cheap and never blocks; follow it with
    /// [`Cache::lock_keys`] (which may wait for a write that is under way).
    pub fn set_locked(&self, on: bool) {
        self.0.locked.store(on, Ordering::SeqCst);
    }

    /// Locks: the keyring's counters are written, the data keys and the decrypted messages are
    /// dropped (the keys are zeroed; the texts of the index are overwritten before they are
    /// freed, which is as far as Rust can promise), the full-text index is emptied. The files
    /// stay as they are, encrypted. Waits for a write that is under way.
    pub fn lock_keys(&self) {
        self.set_locked(true);
        let entries: Vec<_> = lock(&self.0.accounts)
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (account, entry) in entries {
            let mut e = lock(&entry);
            if let Slot::Ready(acct) = &mut e.slot {
                self.checkpoint_acct(&account, acct);
            }
            e.slot = Slot::Idle;
        }
        let max = lock(&self.0.settings)
            .max_indexed
            .unwrap_or(self.0.cfg.max_indexed);
        let mut ix = self.index_write();
        ix.scrub();
        *ix = Index::new(max);
    }

    /// Lifts the lock and reads the caches again; the keys come from the keyring (which may ask
    /// to be unlocked). `done` runs when the index is ready.
    pub fn unlock(&self, done: impl FnOnce() + Send + 'static) {
        self.set_locked(false);
        self.start_loading(done);
    }
}
