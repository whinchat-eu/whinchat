//! The hub's side of the key rotation: the manual action, the entry point for the panic
//! lock, and the "rotate on the next start" flag. The work is `Cache::rotate_keys` and
//! `Drafts::rotate_key`; the search index lives in memory and needs no key.
//!
//! The flag is an empty file (`rotate-keys-on-next-start`, mode 0600) next to `drafts.bin`.
//! It holds nothing; whoever can create it can only make the program rotate its keys once.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};

use super::{Arc, Command, Inner};
use crate::core::fsutil;

const MARKER: &str = "rotate-keys-on-next-start";

/// The outcome of the last rotation in this run, for the settings page.
const NONE: u8 = 0;
static LAST: AtomicU8 = AtomicU8::new(NONE);
const OK: u8 = 1;
const FAILED: u8 = 2;
const RUNNING: u8 = 3;

/// `none`, `running`, `ok` or `failed`.
pub(super) fn status_name() -> &'static str {
    match LAST.load(Ordering::SeqCst) {
        OK => "ok",
        FAILED => "failed",
        RUNNING => "running",
        _ => "none",
    }
}

impl Inner {
    fn rotation_marker(&self) -> Option<PathBuf> {
        Some(self.paths.drafts.as_ref()?.parent()?.join(MARKER))
    }

    /// Asks for a rotation at the next start (the panic lock calls this when it cannot rotate
    /// now, for example because the keyring is locked).
    pub(super) fn request_rotation_on_next_start(&self) -> bool {
        self.rotation_marker()
            .is_some_and(|m| fsutil::write_private_atomic(&m, b"").is_ok())
    }

    /// Gives the cache and the drafts new keys (see `docs/cache.md`). Runs in the background;
    /// the settings page shows the outcome. Also the entry point of the panic lock. A rotation
    /// that fails leaves the old keys in use and sets the flag for the next start.
    pub(super) fn rotate_local_keys(self: &Arc<Self>) {
        if LAST
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
                (v != RUNNING).then_some(RUNNING)
            })
            .is_err()
        {
            return; // one at a time
        }
        let inner = self.clone();
        self.refresh_cache_view();
        self.rt.spawn_blocking(move || {
            let ok = inner.rotate_all_blocking();
            if ok {
                if let Some(m) = inner.rotation_marker() {
                    let _ = std::fs::remove_file(m);
                }
            } else {
                inner.request_rotation_on_next_start();
            }
            LAST.store(if ok { OK } else { FAILED }, Ordering::SeqCst);
            inner.refresh_cache_view();
        });
    }

    /// Gives every local store a new key; `true` when all of them have it. A store that is only
    /// in memory has no key to change: not a failure. The `OpenPGP` key list and the settings keep
    /// the key they have (see `docs/cache.md`).
    pub(super) fn rotate_all_blocking(&self) -> bool {
        let cache_ok = self
            .cache
            .as_ref()
            .is_none_or(|w| w.cache.rotate_keys().is_ok());
        let drafts_ok = !matches!(
            self.drafts.rotate_key(),
            Err(crate::core::vault::RotateError::Failed)
        );
        // The scheduled messages and their files are re-sealed too.
        let sched_ok = !matches!(
            self.sched.store.rotate_key(),
            Err(crate::core::vault::RotateError::Failed)
        );
        let quick_ok = !self.quick.store.persistent() || self.quick.store.rotate_key();
        let contacts_ok = self.contacts.rotate_key();
        cache_ok && drafts_ok && sched_ok && quick_ok && contacts_ok
    }

    /// At the start: runs a rotation that was asked for (see the module text).
    pub(super) fn rotate_if_requested(self: &Arc<Self>) {
        if self.rotation_marker().is_some_and(|m| m.exists()) {
            self.rotate_local_keys();
        }
    }

    pub(super) fn rotation_command(self: &Arc<Self>, command: Command) {
        match command {
            Command::RotateKeys => self.rotate_local_keys(),
            Command::RotateKeysOnNextStart => {
                self.request_rotation_on_next_start();
            }
            _ => {}
        }
    }
}
