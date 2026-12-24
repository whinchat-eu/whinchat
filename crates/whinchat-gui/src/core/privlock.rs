//! The panic lock and the tracker remover as the core's interface: what the person can do and
//! what the interface shows. The work is in `hub/privlock.rs`; the choices are in `privprefs.rs`.

use std::sync::Arc;

use super::Password;

/// A user action of the panic lock, the lock screen or the link settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrivacyCommand {
    /// Locks now (the shortcut, the tray menu, the command palette).
    PanicLock,
    /// Tries to lift the lock; the passphrase is empty when none is set.
    Unlock(Password),
    /// Sets (or, with an empty `next`, removes) the passphrase. `current` is asked when one is set.
    SetPassphrase { current: Password, next: Password },
    /// One yes/no choice by name: `wipeCacheOnLock`, `wipeDraftsOnLock`, `rotateOnUnlock`,
    /// `disconnectOnLock`, `stripTracking`, `stripDisplay`.
    SetFlag { name: String, on: bool },
    /// The key combination of the panic lock, `Ctrl+Alt+L`.
    SetShortcut(String),
    /// The names of the tracker remover; an empty list removes nothing.
    SetTrackerParams(Vec<String>),
    /// Back to the built-in list.
    ResetTrackerParams,
    /// Shows the current state again.
    Refresh,
}

/// What the `Privacy` singleton shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrivacyView {
    /// The panic lock is on: the interface shows only the lock screen.
    pub locked: bool,
    /// Grows whenever the lock state or a choice that changes how links look changes.
    pub revision: i32,
    /// The key combination of the panic lock (`Ctrl+Alt+L`).
    pub panic_shortcut: String,
    /// `{"hasPassphrase","retryInMs","error","passphraseResult","panicShortcut",...}`, see
    /// `docs/gui-contract.md`.
    pub json: String,
}

/// What a lock hook is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockEvent {
    /// The lock is on: drop keys and decrypted data of your store now.
    Locked,
    /// The lock was lifted: read your store again (the keyring may ask to be unlocked).
    Unlocked,
}

/// Another store that keeps keys or decrypted data in memory registers one of these.
pub type LockHook = Arc<dyn Fn(LockEvent) + Send + Sync>;

/// Changes the keys of the local stores (message cache, drafts, contacts); `true` when it worked.
/// Called on a blocking thread after the stores were read again. Without one, "rotate on the next
/// unlock" does nothing and says so.
pub type KeyRotator = Arc<dyn Fn() -> bool + Send + Sync>;
