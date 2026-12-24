//! The hub's side of the panic lock and the tracker remover.
//!
//! Locking is two steps. The first is synchronous and short: the lock flag goes up, the cache and
//! the drafts refuse every read and write, the message lists of the state are emptied, shown
//! notifications are withdrawn and the interface is told. After it nothing decrypted is reachable
//! through the core. The second runs on the blocking pool and may wait for a write that is under
//! way: the keys and the decrypted index leave the memory, the cache is deleted when the person
//! asked for it, accounts are disconnected when the person asked for it, other stores are told
//! (`LockHook`). Unlocking reverses it: the stores read their files again with the keys from the
//! keyring, the conversations that were open open again.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};

use serde_json::json;

use super::{Inner, LocalPaths, NotifyCommand, lock};
use crate::core::state::State;
use crate::core::{
    Command, KeyRotator, LockEvent, LockHook, Password, PrivacyCommand, PrivacyView, Snapshot,
    WindowCommand, applock, privprefs::PrivPrefs, state, tracker,
};

/// `privacy.json` beside the settings file; `None` when the settings are not stored.
pub(super) fn priv_file(paths: &LocalPaths) -> Option<PathBuf> {
    paths
        .settings
        .as_ref()
        .and_then(|p| p.parent())
        .map(|d| d.join("privacy.json"))
}

#[derive(Default)]
struct Texts {
    /// The last unlock: `""`, `wrong` or `wait`.
    unlock: &'static str,
    /// The last change of the passphrase: `""`, `set`, `removed`, `wrong`, `short`, `wait`.
    passphrase: &'static str,
    /// What the last unlock did about the key rotation: `""`, `done`, `failed`, `unavailable`.
    rotation: &'static str,
}

#[derive(Default)]
struct Resume {
    open: state::Open,
    /// The accounts the lock disconnected; they connect again on unlock.
    disconnected: Vec<String>,
}

pub(super) struct PrivLock {
    locked: AtomicBool,
    prefs: Mutex<PrivPrefs>,
    rules: RwLock<Arc<tracker::Rules>>,
    /// One passphrase check at a time, so that no number of parallel tries beats the delay.
    attempt: Mutex<applock::Throttle>,
    /// The slow part of a lock and of an unlock never run at the same time (taken before
    /// `attempt`, never while the state is held).
    transition: Mutex<()>,
    /// Numbers the refreshes of the cache view: an old one that finishes late is dropped.
    view_seq: AtomicU64,
    /// Counts the locks, so that the slow part of an old lock does not run after its unlock.
    lock_seq: AtomicU64,
    /// When the next try is allowed (ms), for the view, which must not wait for a check.
    retry_at: AtomicI64,
    rev: AtomicI32,
    texts: Mutex<Texts>,
    resume: Mutex<Resume>,
    hooks: Mutex<Vec<LockHook>>,
    rotator: Mutex<Option<KeyRotator>>,
}

impl PrivLock {
    pub(super) fn new(paths: &LocalPaths) -> Self {
        let prefs = priv_file(paths).map_or_else(PrivPrefs::default, |p| PrivPrefs::load(&p));
        Self {
            locked: AtomicBool::new(false),
            rules: RwLock::new(Arc::new(prefs.rules())),
            prefs: Mutex::new(prefs),
            attempt: Mutex::new(applock::Throttle::default()),
            retry_at: AtomicI64::new(0),
            rev: AtomicI32::new(0),
            texts: Mutex::new(Texts::default()),
            resume: Mutex::new(Resume::default()),
            hooks: Mutex::new(Vec::new()),
            transition: Mutex::new(()),
            lock_seq: AtomicU64::new(0),
            view_seq: AtomicU64::new(0),
            rotator: Mutex::new(None),
        }
    }

    /// A number for a refresh of the cache view that is about to start.
    pub(super) fn view_ticket(&self) -> u64 {
        self.view_seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Whether no newer refresh has started since `ticket`.
    pub(super) fn view_current(&self, ticket: u64) -> bool {
        self.view_seq.load(Ordering::SeqCst) == ticket
    }

    pub(super) fn is_locked(&self) -> bool {
        self.locked.load(Ordering::SeqCst)
    }

    pub(super) fn add_hook(&self, hook: LockHook) {
        lock(&self.hooks).push(hook);
    }

    pub(super) fn set_rotator(&self, rotator: KeyRotator) {
        *lock(&self.rotator) = Some(rotator);
    }

    fn bump(&self) {
        self.rev.fetch_add(1, Ordering::SeqCst);
    }

    fn rules(&self) -> Arc<tracker::Rules> {
        self.rules
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn reload_rules(&self) {
        let rules = Arc::new(lock(&self.prefs).rules());
        *self
            .rules
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = rules;
    }

    /// The panic lock forgets nothing the person chose, but a wipe of all local data does.
    pub(super) fn reset(&self) {
        *lock(&self.prefs) = PrivPrefs::default();
        self.reload_rules();
        *lock(&self.attempt) = applock::Throttle::default();
        self.retry_at.store(0, Ordering::SeqCst);
        *lock(&self.texts) = Texts::default();
        self.locked.store(false, Ordering::SeqCst);
        self.bump();
    }
}

/// A Snapshot as the interface may see it while the lock is on: no conversation, no message, no
/// search hit, no people.
pub(super) fn blank(s: &mut Snapshot) {
    s.current_title.clear();
    s.current_conv_id.clear();
    s.search_json.clear();
    s.conv_search_json.clear();
    s.second.clear();
    s.jump_message.clear();
    s.members_json.clear();
    // Names of spaces and rooms, the emoji of a verification, the state of a key backup.
    s.spaces_json.clear();
    s.sso_json.clear();
    s.verify_json.clear();
    s.key_backup_json.clear();
    s.current_has_older = false;
    s.current_loading_older = false;
}

const FLAGS: [&str; 5] = [
    "wipeCacheOnLock",
    "rotateOnUnlock",
    "disconnectOnLock",
    "stripTracking",
    "stripDisplay",
];

impl Inner {
    pub(super) fn is_locked(&self) -> bool {
        self.privlock.is_locked()
    }

    fn save_priv(self: &Arc<Self>) {
        let Some(path) = super::privlock::priv_file(&self.paths) else {
            return;
        };
        let (inner, epoch) = (self.clone(), self.epoch());
        self.rt.spawn_blocking(move || {
            let _io = lock(&inner.io);
            if inner.epoch() != epoch {
                return;
            }
            // The newest values, written while the lock of the choices is held.
            let prefs = lock(&inner.privlock.prefs);
            if prefs.save(&path).is_err() {
                tracing::warn!("the privacy choices could not be written");
            }
        });
    }

    fn priv_changed(self: &Arc<Self>) {
        self.privlock.bump();
        (self.on_change)();
    }

    /// The commands of the panic lock and the link settings.
    pub(super) fn privacy_command(self: &Arc<Self>, command: PrivacyCommand) {
        match command {
            PrivacyCommand::PanicLock => self.panic_lock(),
            PrivacyCommand::Unlock(pass) => self.unlock(pass),
            // The choices change only while the interface is unlocked.
            _ if self.is_locked() => {}
            PrivacyCommand::SetPassphrase { current, next } => self.set_passphrase(current, next),
            PrivacyCommand::SetFlag { name, on } => {
                if !FLAGS.contains(&name.as_str()) {
                    return;
                }
                {
                    let mut p = lock(&self.privlock.prefs);
                    match name.as_str() {
                        "wipeCacheOnLock" => p.wipe_cache_on_lock = on,
                        "rotateOnUnlock" => p.rotate_on_unlock = on,
                        "disconnectOnLock" => p.disconnect_on_lock = on,
                        "stripTracking" => p.strip_tracking = on,
                        _ => p.strip_display = on,
                    }
                }
                self.save_priv();
                self.priv_changed();
            }
            PrivacyCommand::SetShortcut(seq) => {
                if crate::core::privprefs::valid_shortcut(&seq) {
                    lock(&self.privlock.prefs).panic_shortcut = seq;
                    self.save_priv();
                }
                self.priv_changed();
            }
            PrivacyCommand::SetTrackerParams(list) => {
                lock(&self.privlock.prefs).tracker_params = Some(tracker::normalize_list(list));
                self.privlock.reload_rules();
                self.save_priv();
                self.priv_changed();
            }
            PrivacyCommand::ResetTrackerParams => {
                lock(&self.privlock.prefs).tracker_params = None;
                self.privlock.reload_rules();
                self.save_priv();
                self.priv_changed();
            }
            PrivacyCommand::Refresh => self.priv_changed(),
        }
    }

    /// Locks at once. Safe to call from any thread, any number of times.
    pub(super) fn panic_lock(self: &Arc<Self>) {
        if self.privlock.locked.swap(true, Ordering::SeqCst) {
            return;
        }
        // Devices first and synchronously: no microphone, camera or screen stays open for the
        // length of a lock. The calls themselves end through the actor right after.
        self.calls.devices.lock_down();
        self.calls_end_all(whinchat_protocol::Block::Privacy);
        // Step one: nothing decrypted is reachable from here on.
        if let Some(w) = &self.cache {
            w.cache.set_locked(true);
        }
        let open = self.update(State::lock_clear);
        lock(&self.privlock.resume).open = open;
        lock(&self.privlock.texts).unlock = "";
        self.notify_withdraw_all();
        self.quick_withdraw_notices();
        self.calls_end_all(whinchat_protocol::Block::Privacy);
        self.priv_changed();
        // Step two: the keys and the rest.
        let prefs = lock(&self.privlock.prefs).clone();
        if prefs.disconnect_on_lock {
            let keys = self.read(State::keys);
            for k in &keys {
                self.stop_events(k);
                self.update(|s| s.set_accounts_state(k, state::AccState::Offline));
            }
            lock(&self.privlock.resume).disconnected = keys;
        }
        let seq = self.privlock.lock_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let inner = self.clone();
        self.rt.spawn_blocking(move || {
            let _phase = lock(&inner.privlock.transition);
            // An unlock that came first (it deleted the drafts) or a newer lock makes this part
            // obsolete.
            if inner.privlock.lock_seq.load(Ordering::SeqCst) != seq || !inner.is_locked() {
                return;
            }
            // Every lock deletes the drafts: the file and the key in the keyring, the texts
            // zeroised first.
            inner.drafts.destroy();
            if let Some(w) = &inner.cache {
                w.flush();
                w.cache.lock_keys();
                if prefs.wipe_cache_on_lock {
                    w.cache.clear_all();
                }
            }
            inner.drafts.lock_keys();
            let hooks: Vec<LockHook> = lock(&inner.privlock.hooks).clone();
            for h in hooks {
                h(LockEvent::Locked);
            }
            if inner.cache.is_some() {
                inner.refresh_cache_view();
            }
            (inner.on_change)();
        });
    }

    fn unlock(self: &Arc<Self>, pass: Password) {
        if !self.is_locked() {
            return;
        }
        let inner = self.clone();
        self.rt.spawn_blocking(move || {
            // Not while the slow part of the lock still runs.
            let _phase = lock(&inner.privlock.transition);
            // One try at a time: a second one waits for the first, and sees its delay.
            let mut throttle = lock(&inner.privlock.attempt);
            if !inner.is_locked() {
                return;
            }
            let now = inner.notify_now_ms();
            if throttle.wait(now).is_some() {
                lock(&inner.privlock.texts).unlock = "wait";
                inner.priv_changed();
                return;
            }
            let stored = lock(&inner.privlock.prefs).passphrase.clone();
            let ok = stored.is_none_or(|h| applock::verify(&pass.0, &h));
            if !ok {
                throttle.failed(inner.notify_now_ms());
                inner
                    .privlock
                    .retry_at
                    .store(throttle.until_ms(), Ordering::SeqCst);
                lock(&inner.privlock.texts).unlock = "wrong";
                inner.priv_changed();
                return;
            }
            throttle.succeeded();
            drop(throttle);
            inner.finish_unlock();
        });
    }

    /// The passphrase was right (or none is set): the stores read their files again.
    fn finish_unlock(self: &Arc<Self>) {
        let (rotate, resume) = {
            let rotate = lock(&self.privlock.prefs).rotate_on_unlock;
            (rotate, std::mem::take(&mut *lock(&self.privlock.resume)))
        };
        lock(&self.privlock.texts).unlock = "";
        // The stores first, then the lock flag: nothing reads a half loaded store. The other
        // features read their files before a rotation (below) can run.
        let hooks: Vec<LockHook> = lock(&self.privlock.hooks).clone();
        for h in hooks {
            h(LockEvent::Unlocked);
        }
        // Drafts that are not locked here were not deleted by the lock: its slow part has not
        // run yet (this unlock came first) or a save came in between. They go now, before the
        // file is read again; under the lock of the transition, like the slow part.
        if !self.drafts.is_locked() {
            self.drafts.destroy();
        }
        self.drafts.unlock();
        match &self.cache {
            Some(w) => {
                let inner = self.clone();
                w.cache.unlock(move || {
                    inner.refresh_cache_view();
                    if rotate {
                        inner.rotate_keys();
                    }
                });
            }
            None if rotate => self.rotate_keys(),
            None => {}
        }
        self.privlock.locked.store(false, Ordering::SeqCst);
        self.calls.devices.unlock();
        for key in resume.disconnected {
            let inner = self.clone();
            self.spawn(async move { inner.connect(&key).await });
        }
        if let Some((a, c)) = resume.open.first {
            self.select(&a, &c);
        }
        if let Some((a, c)) = resume.open.second {
            self.select_second(&a, &c);
        }
        // The windows stayed, their rows were dropped by the lock.
        let mut accounts: Vec<&String> = resume.open.windows.iter().map(|(a, _)| a).collect();
        accounts.sort();
        accounts.dedup();
        for a in accounts {
            for job in self.read(|s| s.win_history_jobs(a)) {
                self.load_history(job);
            }
        }
        self.priv_changed();
    }

    fn rotate_keys(&self) {
        let rotator = lock(&self.privlock.rotator).clone();
        let result = match rotator {
            Some(r) if r() => "done",
            Some(_) => "failed",
            None => "unavailable",
        };
        lock(&self.privlock.texts).rotation = result;
        (self.on_change)();
    }

    fn set_passphrase(self: &Arc<Self>, current: Password, next: Password) {
        let inner = self.clone();
        self.rt.spawn_blocking(move || {
            let mut throttle = lock(&inner.privlock.attempt);
            let set = |t: &'static str| {
                lock(&inner.privlock.texts).passphrase = t;
                inner.priv_changed();
            };
            let stored = lock(&inner.privlock.prefs).passphrase.clone();
            if let Some(h) = &stored {
                if throttle.wait(inner.notify_now_ms()).is_some() {
                    return set("wait");
                }
                if !applock::verify(&current.0, h) {
                    throttle.failed(inner.notify_now_ms());
                    inner
                        .privlock
                        .retry_at
                        .store(throttle.until_ms(), Ordering::SeqCst);
                    return set("wrong");
                }
                throttle.succeeded();
            }
            let new_hash = if next.0.is_empty() {
                None
            } else if let Some(h) = applock::hash(&next.0) {
                Some(h)
            } else {
                return set("short");
            };
            let removed = new_hash.is_none();
            lock(&inner.privlock.prefs).passphrase = new_hash;
            inner.save_priv();
            set(if removed { "removed" } else { "set" });
        });
    }

    /// Cleans a link by the person's choices (`stripTracking`); the address as it was when that is
    /// off. `{"url","removed","unwrapped","changed"}`.
    pub(super) fn clean_link_json(&self, url: &str) -> String {
        let on = lock(&self.privlock.prefs).strip_tracking;
        let c = if on {
            tracker::clean(url, &self.privlock.rules())
        } else {
            tracker::Cleaned {
                url: url.to_string(),
                removed: 0,
                unwrapped: false,
            }
        };
        json!({"url": c.url, "removed": c.removed, "unwrapped": c.unwrapped, "changed": c.changed()})
            .to_string()
    }

    /// The rich text of a message with its links cleaned, when the person chose to show them so.
    pub(super) fn display_html(&self, html: &str) -> String {
        if lock(&self.privlock.prefs).strip_display {
            tracker::rewrite_html(html, &self.privlock.rules())
        } else {
            html.to_string()
        }
    }

    pub(super) fn privacy_view(&self) -> PrivacyView {
        let p = lock(&self.privlock.prefs).clone();
        let now = self.notify_now_ms();
        let retry = (self.privlock.retry_at.load(Ordering::SeqCst) - now).max(0);
        let texts = lock(&self.privlock.texts);
        let json = json!({
            "locked": self.is_locked(),
            "hasPassphrase": p.passphrase.is_some(),
            "retryInMs": retry,
            "unlockError": texts.unlock,
            "passphraseResult": texts.passphrase,
            "rotationResult": texts.rotation,
            "keyRotationAvailable": lock(&self.privlock.rotator).is_some(),
            "panicShortcut": p.panic_shortcut,
            "wipeCacheOnLock": p.wipe_cache_on_lock,
            "rotateOnUnlock": p.rotate_on_unlock,
            "disconnectOnLock": p.disconnect_on_lock,
            "stripTracking": p.strip_tracking,
            "stripDisplay": p.strip_display,
            "trackerParams": p.tracker_list(),
            "trackerIsDefault": p.tracker_params.is_none(),
        });
        PrivacyView {
            locked: self.is_locked(),
            revision: self.privlock.rev.load(Ordering::SeqCst),
            panic_shortcut: p.panic_shortcut,
            json: json.to_string(),
        }
    }

    /// Lets the interface treat a command while locked: only the lock's own commands and the
    /// window's life signs pass, and a click on a notification only shows the window.
    pub(super) fn locked_filter(command: Command) -> Option<Command> {
        match command {
            c @ Command::Privacy(_) => Some(c),
            Command::Notify(
                n
                @ (NotifyCommand::WindowActive(_) | NotifyCommand::Show | NotifyCommand::Pause(_)),
            ) => Some(Command::Notify(n)),
            Command::Notify(NotifyCommand::Open { .. }) => {
                Some(Command::Notify(NotifyCommand::Show))
            }
            // A window that loses the focus says so (only that: working in one is not possible).
            c @ Command::Window(WindowCommand::Focus { on: false, .. }) => Some(c),
            _ => None,
        }
    }
}
