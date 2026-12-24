//! The panic lock's side of the drafts. The lock deletes them first ([`Drafts::destroy`]), then
//! the key and the texts leave the memory here; the unlock reads the file again, which the lock
//! removed, so the drafts start empty with a new key.

use zeroize::Zeroize;

use super::{Drafts, lock};

impl Drafts {
    /// Writes what changed, then drops the key and the texts. Until [`Drafts::unlock`] nothing is
    /// read from the keyring and nothing is written.
    pub fn lock_keys(&self) {
        self.flush();
        let mut inner = lock(&self.inner);
        // Drafts still waiting to be written stay in memory and the store stays unlocked. At the
        // panic lock that is only a save that came after `destroy`; the unlock deletes it.
        if inner.dirty {
            return;
        }
        inner.locked = true;
        for d in inner.drafts.values_mut() {
            d.text.zeroize();
        }
        inner.drafts.clear();
        inner.key = None;
        inner.dirty = false;
    }

    /// Reads the drafts again, with the key from the keyring.
    pub fn unlock(&self) {
        let fresh = Self::open(self.path.clone(), self.keys.clone());
        let inner = fresh
            .inner
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *lock(&self.inner) = inner;
    }

    pub fn is_locked(&self) -> bool {
        lock(&self.inner).locked
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::{Draft, Drafts, Status};
    use crate::core::cache::MemoryKeyStore;
    use crate::core::settings::temp_dir;

    #[test]
    fn locking_drops_the_drafts_and_the_key_and_unlocking_brings_them_back() {
        let dir = temp_dir("vault-lock");
        let path = dir.join("drafts.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let d = Drafts::open(Some(path.clone()), Some(keys.clone()));
        let draft = |t: &str| Draft {
            text: t.into(),
            at: 1,
            ..Draft::default()
        };
        assert!(d.set("a|c1", draft("kept across the lock")));
        d.lock_keys();
        assert!(d.is_locked());
        assert!(d.get("a|c1").is_none(), "nothing in memory while locked");
        // A write while locked does not ask the keyring for the key again.
        let loads = keys.loads();
        assert!(d.set("a|c2", draft("typed while locked")));
        d.flush();
        assert_eq!(keys.loads(), loads);
        d.unlock();
        assert!(!d.is_locked());
        assert_eq!(d.status(), Status::Stored);
        assert_eq!(d.get("a|c1").unwrap().text, "kept across the lock");
    }
}
