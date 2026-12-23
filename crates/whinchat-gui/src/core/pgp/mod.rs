//! OpenPGP messages on top of any backend (EXPERIMENTAL, off by default).
//!
//! The library `whinchat-pgp` does the cryptography; this module is the glue of the
//! interface process: the sealed key list (`store.rs`), what is shown for a message
//! (`view.rs`), the person's actions on keys, and the encryption of an outgoing
//! message (`send.rs`). The backends never see plaintext or keys: a message is
//! encrypted before `send_message` and decrypted after it was received, here, and
//! what a backend carries is ordinary text (ASCII armor).
//!
//! Lock order: the state of the core, then the lock of this module. This module never
//! calls into the core while it holds its lock.

// The texts name OpenPGP, GnuPG and the like; they are not code.
#![allow(clippy::doc_markdown)]

mod demo;
mod fetch;
mod keys;
mod manage;
pub(crate) mod qr;
mod send;
pub(crate) mod store;
mod view;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use sha2::{Digest, Sha256};
use tokio::runtime::Handle;
use whinchat_pgp::engine::{self, Env, Outcome, Secrets, Signature, Token};
use whinchat_pgp::{SecretKind, armor};
use zeroize::Zeroizing;

pub use fetch::{FetchError, Fetcher, Https};
pub use keys::ImportKind;
pub use send::{Plan, SendError};
pub use store::{Config, Status, path_beside};
pub use view::RowView;

/// The rows of a QR code for `text` (drawing only; see `qr.rs`).
pub fn qr_rows(text: &str) -> Option<Vec<String>> {
    qr::rows(text)
}

use self::store::{File, Store};
use crate::core::cache::KeyStore;

/// Data sheet keys of the two lookups.
pub const FEATURE_WKD: &str = "pgp-wkd";
pub const FEATURE_KEYSERVER: &str = "pgp-keyserver";

/// The most messages kept readable at a time; the oldest go first and are read
/// again when they are shown again.
const MAX_ENTRIES: usize = 512;
/// The most plaintext kept at a time.
const MAX_BYTES: usize = 32 * 1024 * 1024;
/// How long a typed passphrase or PIN is kept in memory.
const SECRET_TTL: Duration = Duration::from_mins(10);
const MAX_WANTED: usize = 256;

/// The GnuPG agent, for own keys on a smartcard or a YubiKey (or any key the person
/// keeps in the agent).
pub trait AgentSource: Send + Sync {
    /// A token that talks to the agent; `None` when there is none.
    fn token(&self, loopback: bool) -> Option<Arc<dyn Token>>;
}

/// The agent of this user's GnuPG setup.
pub struct SystemAgent;

impl AgentSource for SystemAgent {
    fn token(&self, loopback: bool) -> Option<Arc<dyn Token>> {
        whinchat_pgp::agent::Agent::discover(loopback).map(|a| Arc::new(a) as Arc<dyn Token>)
    }
}

/// No agent (demo, tests).
pub struct NoAgent;

impl AgentSource for NoAgent {
    fn token(&self, _: bool) -> Option<Arc<dyn Token>> {
        None
    }
}

struct NoFetch;

impl Fetcher for NoFetch {
    fn get(&self, _: String) -> whinchat_protocol::BoxFuture<'static, Result<Vec<u8>, FetchError>> {
        Box::pin(async { Err(FetchError::Failed) })
    }
}

/// What the program hands the core: how lookups are made and where the agent is.
#[derive(Clone)]
pub struct Wiring {
    pub fetcher: Arc<dyn Fetcher>,
    pub agent: Arc<dyn AgentSource>,
}

impl Wiring {
    /// The real thing.
    pub fn system() -> Self {
        Self {
            fetcher: Arc::new(Https),
            agent: Arc::new(SystemAgent),
        }
    }

    /// Nothing is looked up and no agent is used.
    pub fn none() -> Self {
        Self {
            fetcher: Arc::new(NoFetch),
            agent: Arc::new(NoAgent),
        }
    }
}

/// The files of the key list (for `delete_all`): the list and the copy set aside.
pub fn files_of(drafts: &Option<std::path::PathBuf>) -> Vec<std::path::PathBuf> {
    path_beside(drafts).map_or_else(Vec::new, |p| {
        let mut aside = p.as_os_str().to_owned();
        aside.push(".unreadable");
        vec![p, std::path::PathBuf::from(aside)]
    })
}

/// What was read of one message.
enum Entry {
    Pending,
    Done {
        text: Zeroizing<String>,
        signature: Signature,
        key: String,
    },
    /// An own key waits for its passphrase or PIN.
    Locked {
        fingerprint: String,
        kind: SecretKind,
        wrong: bool,
    },
    /// The key is in the GnuPG agent; the person has to ask for the operation.
    NeedToken {
        fingerprint: String,
    },
    NoKey,
    Invalid,
    TooLarge,
    NotText,
}

/// What the person has to answer: a passphrase or a PIN.
#[derive(Clone, serde::Serialize)]
pub(crate) struct Prompt {
    pub fingerprint: String,
    pub kind: &'static str,
    pub wrong: bool,
    /// `decrypt` or `sign`.
    pub purpose: &'static str,
}

/// The outcome of the last action on keys, for the settings page.
#[derive(Clone, serde::Serialize)]
pub(crate) struct Notice {
    pub kind: &'static str,
    pub detail: String,
    pub count: usize,
    /// The key the notice is about, when it is about one (a checked QR payload).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fingerprint: String,
}

pub(crate) struct Shared {
    store: Store,
    file: File,
    status: Status,
    overlay: HashMap<String, Entry>,
    order: VecDeque<String>,
    bytes: usize,
    /// Passphrases and PINs by key fingerprint, with the time they were typed.
    secrets: HashMap<String, (Zeroizing<String>, Instant)>,
    /// Messages for which the person asked the agent.
    token_wanted: HashSet<String>,
    notice: Option<Notice>,
    prompt: Option<Prompt>,
    /// A lookup is under way.
    busy: bool,
    /// The panic lock took the key list out of memory; `unlock_keys` reads it again.
    locked: bool,
    /// The conversations that were set to encrypt when the lock came (names only, no key):
    /// while locked, nothing is sent in them in the clear.
    known: HashSet<String>,
    /// The lock took the key list out of memory (it is on disk); otherwise it was kept.
    wiped: bool,
    /// The lock came while it was not known which conversations are meant to be encrypted (the
    /// list was not readable): nothing is sent in the clear until it is lifted.
    refuse_all: bool,
}

/// A host that was contacted, for the traffic log: `(host, feature, bytes out, bytes in)`.
pub type TrafficHook = Arc<dyn Fn(&str, &str, u64, u64) + Send + Sync>;

pub struct Pgp {
    shared: Mutex<Shared>,
    /// The feature is on (mirror of the config, readable without the lock).
    enabled: AtomicBool,
    /// The organisation forbids key lookups on the network (WKD, key servers).
    net_forbidden: AtomicBool,
    rt: Handle,
    notify: Arc<dyn Fn() + Send + Sync>,
    wiring: Wiring,
    traffic: Mutex<Option<TrafficHook>>,
    clock: fn() -> SystemTime,
    /// A demo run or a test: `seed_demo` may fill the list with synthetic keys.
    demo: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The key under which a message is remembered: a hash of its canonical armor.
fn hash_of(armor: &str) -> String {
    let digest = Sha256::digest(armor.as_bytes());
    let mut out = String::with_capacity(32);
    for b in &digest[..16] {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub(crate) struct Snapshot(HashMap<String, Zeroizing<String>>);

impl Secrets for Snapshot {
    fn secret(&self, fingerprint: &str) -> Option<Zeroizing<String>> {
        self.0.get(fingerprint).cloned()
    }
}

impl Pgp {
    pub fn new(
        rt: Handle,
        path: Option<std::path::PathBuf>,
        keys: Option<Arc<dyn KeyStore>>,
        wiring: Wiring,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        Self::with_clock(rt, path, keys, wiring, notify, SystemTime::now)
    }

    pub(crate) fn with_clock(
        rt: Handle,
        path: Option<std::path::PathBuf>,
        keys: Option<Arc<dyn KeyStore>>,
        wiring: Wiring,
        notify: Arc<dyn Fn() + Send + Sync>,
        clock: fn() -> SystemTime,
    ) -> Arc<Self> {
        let (store, file, status) = Store::open(path, keys);
        let enabled = file.config.enabled;
        Arc::new(Self {
            shared: Mutex::new(Shared {
                store,
                file,
                status,
                overlay: HashMap::new(),
                order: VecDeque::new(),
                bytes: 0,
                secrets: HashMap::new(),
                token_wanted: HashSet::new(),
                notice: None,
                prompt: None,
                busy: false,
                locked: false,
                known: HashSet::new(),
                wiped: false,
                refuse_all: false,
            }),
            enabled: AtomicBool::new(enabled),
            net_forbidden: AtomicBool::new(false),
            rt,
            notify,
            wiring,
            traffic: Mutex::new(None),
            clock,
            demo: AtomicBool::new(false),
        })
    }

    pub fn set_traffic_hook(&self, hook: TrafficHook) {
        *lock(&self.traffic) = Some(hook);
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    fn now(&self) -> SystemTime {
        (self.clock)()
    }

    fn changed(&self) {
        (self.notify)();
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        lock(&self.shared)
    }

    fn record(&self, host: &str, feature: &str, out: u64, received: u64) {
        let hook = lock(&self.traffic).clone();
        if let Some(h) = hook {
            h(host, feature, out, received);
        }
    }

    /// Writes the key list; keeps what `Store::save` says about where it went.
    fn persist(g: &mut Shared) {
        if g.locked {
            return;
        }
        let Shared { store, file, .. } = g;
        let status = store.save(file);
        // A file that was set aside stays reported until a write worked.
        g.status = status;
    }

    /// Switches the feature on or off. Off forgets what was read and the typed secrets.
    pub fn set_enabled(&self, on: bool) {
        {
            let mut g = self.lock();
            if g.locked {
                return;
            }
            g.file.config.enabled = on;
            self.enabled.store(on, Ordering::Relaxed);
            if !on {
                Self::forget(&mut g);
            }
            Self::persist(&mut g);
        }
        self.changed();
    }

    /// Drops every readable message and every typed secret from memory.
    fn forget(g: &mut Shared) {
        g.overlay.clear();
        g.order.clear();
        g.bytes = 0;
        g.secrets.clear();
        g.token_wanted.clear();
        g.prompt = None;
    }

    /// The panic lock: nothing readable and no typed secret stays in memory, and the key
    /// list (with the secret keys in it) is wiped from memory. It is read from the sealed
    /// file again by [`Pgp::unlock_keys`]. While it is locked, messages are shown as they
    /// arrived and nothing is encrypted.
    pub fn lock_keys(&self) {
        {
            let mut g = self.lock();
            Self::forget(&mut g);
            if !g.locked {
                g.refuse_all = g.store.is_blocked()
                    || matches!(
                        g.status,
                        store::Status::Unreadable
                            | store::Status::RolledBack
                            | store::Status::Missing
                    );
                g.known = g
                    .file
                    .conv
                    .iter()
                    .filter(|(_, c)| c.enabled)
                    .map(|(k, _)| k.clone())
                    .collect();
            }
            // Without a stored file (no keyring) the keys exist nowhere else: wiping them would
            // lose them for good, so they stay in memory behind the lock screen.
            // A list may leave the memory when the file holds it (or the file was never read, so
            // memory holds nothing of it); one that could not be written exists nowhere else.
            g.wiped =
                g.store.persistent() && (g.store.is_blocked() || g.status == store::Status::Stored);
            if g.wiped {
                g.file.ring.wipe();
                g.file = File::new();
                self.enabled.store(false, Ordering::Relaxed);
            }
            g.locked = true;
            g.notice = None;
        }
        self.changed();
    }

    /// Reads the key list again after [`Pgp::lock_keys`].
    pub fn unlock_keys(&self) {
        {
            let mut g = self.lock();
            if !g.locked {
                return;
            }
            if g.wiped {
                let (file, status) = g.store.reload();
                self.enabled.store(file.config.enabled, Ordering::Relaxed);
                g.file = file;
                g.status = status;
            }
            g.wiped = false;
            g.refuse_all = false;
            g.locked = false;
        }
        self.changed();
    }

    /// After the stored list was lost (`Status::Missing`): the person chose to go on with an
    /// empty list. What memory holds now is written, and sending with OpenPGP works again.
    /// While the keyring does not answer (`Status::Blocked`), the empty list is kept in memory
    /// for this run and the stored file is left for the next start.
    pub fn start_empty_list(&self) {
        {
            let mut g = self.lock();
            if g.locked
                || !matches!(
                    g.status,
                    Status::Missing | Status::Unreadable | Status::RolledBack | Status::Blocked
                )
            {
                return;
            }
            g.store.start_empty();
            Self::persist(&mut g);
        }
        self.changed();
    }

    /// An account was removed: the settings of its conversations go (`<account>|...`).
    pub fn forget_account(&self, account: &str) {
        let prefix = format!("{account}|");
        {
            let mut g = self.lock();
            let before = g.file.conv.len();
            g.file.conv.retain(|k, _| !k.starts_with(&prefix));
            if g.file.conv.len() == before {
                return;
            }
            Self::persist(&mut g);
        }
        self.changed();
    }

    /// Removes the file, the key of it and everything in memory (delete all data).
    pub fn destroy(&self) {
        let mut g = self.lock();
        Self::forget(&mut g);
        g.file.ring.wipe();
        g.file = File::new();
        g.locked = false;
        self.enabled.store(false, Ordering::Relaxed);
        g.store.destroy();
        g.status = Status::Memory;
        g.notice = None;
    }

    fn put(g: &mut Shared, hash: &str, entry: Entry) {
        // A result that was under way when the lock came is dropped, not shown later.
        if g.locked {
            return;
        }
        let size = match &entry {
            Entry::Done { text, .. } => text.len(),
            _ => 0,
        };
        if let Some(Entry::Done { text, .. }) = g.overlay.get(hash) {
            g.bytes = g.bytes.saturating_sub(text.len());
        } else if !g.overlay.contains_key(hash) {
            g.order.push_back(hash.to_string());
        }
        g.overlay.insert(hash.to_string(), entry);
        g.bytes += size;
        while (g.overlay.len() > MAX_ENTRIES || g.bytes > MAX_BYTES) && g.order.len() > 1 {
            let Some(old) = g.order.pop_front() else {
                break;
            };
            if let Some(Entry::Done { text, .. }) = g.overlay.remove(&old) {
                g.bytes = g.bytes.saturating_sub(text.len());
            }
        }
    }

    /// Reads one message in the background and stores what came out.
    fn start(self: &Arc<Self>, hash: String, armor_text: String, use_token: bool) {
        let me = self.clone();
        self.rt.spawn_blocking(move || {
            let (mut ring, snapshot, loopback) = {
                let mut g = me.lock();
                let now = Instant::now();
                g.secrets
                    .retain(|_, (_, at)| now.duration_since(*at) < SECRET_TTL);
                let snapshot = Snapshot(
                    g.secrets
                        .iter()
                        .map(|(k, (s, _))| (k.clone(), s.clone()))
                        .collect(),
                );
                (g.file.ring.clone(), snapshot, g.file.config.agent_loopback)
            };
            let token = use_token.then(|| me.wiring.agent.token(loopback)).flatten();
            let env = Env {
                keyring: &ring,
                secrets: &snapshot,
                token: token.as_deref(),
                now: me.now(),
            };
            let outcome = engine::decrypt(&env, &armor_text);
            ring.wipe();
            let mut g = me.lock();
            let entry = match outcome {
                Outcome::Decrypted(d) => Entry::Done {
                    text: d.text,
                    signature: d.signature,
                    key: d.key,
                },
                Outcome::NoKey => Entry::NoKey,
                Outcome::NeedSecret {
                    fingerprint,
                    kind,
                    wrong,
                } => {
                    if wrong {
                        g.secrets.remove(&fingerprint);
                    }
                    Entry::Locked {
                        fingerprint,
                        kind,
                        wrong,
                    }
                }
                Outcome::NeedToken { fingerprint } => Entry::NeedToken { fingerprint },
                Outcome::Invalid => Entry::Invalid,
                Outcome::TooLarge => Entry::TooLarge,
                Outcome::NotText => Entry::NotText,
            };
            Self::put(&mut g, &hash, entry);
            drop(g);
            me.changed();
        });
    }

    /// The person typed a passphrase or PIN. It is kept in memory for a while, and the
    /// messages that waited for this key are read again.
    pub fn provide_secret(&self, fingerprint: &str, secret: &str) {
        {
            let mut g = self.lock();
            if g.locked || secret.is_empty() || secret.len() > 1024 {
                return;
            }
            g.secrets.insert(
                fingerprint.to_string(),
                (Zeroizing::new(secret.to_string()), Instant::now()),
            );
            g.prompt = None;
            let stale: Vec<String> = g
                .overlay
                .iter()
                .filter_map(|(h, e)| match e {
                    Entry::Locked { fingerprint: f, .. } if f == fingerprint => Some(h.clone()),
                    _ => None,
                })
                .collect();
            for h in stale {
                // The next look at the message reads it again, with the secret.
                g.overlay.remove(&h);
                g.order.retain(|o| *o != h);
            }
        }
        self.changed();
    }

    /// The person asked the agent to read a message (a PIN prompt or a touch may follow).
    pub fn use_token(&self, hash: &str) {
        {
            let mut g = self.lock();
            if g.token_wanted.len() >= MAX_WANTED {
                g.token_wanted.clear();
            }
            g.token_wanted.insert(hash.to_string());
            g.overlay.remove(hash);
            g.order.retain(|o| o != hash);
        }
        self.changed();
    }

    /// The person closed the question without an answer.
    pub fn cancel_prompt(&self) {
        self.lock().prompt = None;
        self.changed();
    }

    pub fn dismiss_notice(&self) {
        self.lock().notice = None;
        self.changed();
    }

    /// What a message shows, and the start of its reading. `None` for a message
    /// without an OpenPGP block (or with the feature off): it is shown as it is.
    pub fn row_view(self: &Arc<Self>, text: &str) -> Option<RowView> {
        if !self.enabled() || text.len() < 80 {
            return None;
        }
        let blocks = armor::find(text);
        if blocks.is_empty() {
            return None;
        }
        if blocks.len() > 1 {
            return Some(view::plain_state(text, "multiple"));
        }
        let block = &blocks[0];
        let before = &text[..block.range.start];
        let after = &text[block.range.end..];
        let armor_text = match &block.armor {
            armor::Armor::Text(t) => t.clone(),
            armor::Armor::TooLarge => {
                return Some(view::build(before, after, "", &Entry::TooLarge));
            }
        };
        let hash = hash_of(&armor_text);
        let mut g = self.lock();
        if let Some(entry) = g.overlay.get(&hash) {
            return Some(view::build(before, after, &hash, entry));
        }
        let use_token = g.token_wanted.contains(&hash);
        Self::put(&mut g, &hash, Entry::Pending);
        drop(g);
        self.start(hash.clone(), armor_text, use_token);
        Some(view::build(before, after, &hash, &Entry::Pending))
    }
}
