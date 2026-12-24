//! Whinchat-to-Whinchat encryption with MLS (EXPERIMENTAL, not externally audited, off by
//! default; `docs/mls.md`).
//!
//! The crate `whinchat-mls` holds the protocol; this module is the glue of the interface
//! process: one session per conversation, the sealed state (`store.rs`), what a row shows of
//! a wire message, and what a send must do. Backends only carry the wire text.
//!
//! Lock order: the state of the core, then the lock of this module. Nothing here calls into
//! the core while the lock is held (the notification only queues a refresh).

pub(crate) mod store;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use whinchat_mls::wire;
use whinchat_mls::{Event, Identity, Phase, Session, Unreadable};
use whinchat_pgp::keyring::Trust;
use zeroize::Zeroizing;

pub use store::{Status, files_of, path_beside};

use crate::core::cache::KeyStore;

/// Remembered texts per conversation (the keys that read them are gone).
const MAX_SHOWN: usize = 2000;
/// The prefix of the QR code text of a safety number.
const CODE_PREFIX: &str = "whinchat-mls:1?sn=";
/// Earlier keys of the other side kept per conversation (the key change history).
const MAX_HISTORY: usize = 10;

/// The backends whose one-to-one chats can hold a session (`State::mls_eligible`).
pub const BACKENDS: &[&str] = &["talk", "teamserver", "demo"];

/// Whether the conversation (`backend:profile|id`) is of a backend that can hold a session.
fn may_hold(conv: &str) -> bool {
    conv.split_once(':')
        .is_some_and(|(backend, _)| BACKENDS.contains(&backend))
}

/// What a send in a conversation must do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    Plain,
    Encrypt,
    /// Nothing is sent; the key of the translated reason.
    Refuse(&'static str),
}

/// What the enterprise policy says (`mls = "forbidden" | "required"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rule {
    #[default]
    Free,
    Forbidden,
    Required,
}

/// What a row shows in place of a wire message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// The decrypted (or own) text.
    Text(String),
    /// A line about the session: the end of the key `mls-row-<name>`.
    Note(&'static str),
    /// The feature is off: the neutral hint line only.
    Hint(&'static str),
}

/// A key the other side had before, with the level it had then.
#[derive(Serialize, Deserialize, Clone)]
struct OldKey {
    key: String,
    at_ms: i64,
    trust: Trust,
}

struct Conv {
    s: Session,
    /// The other side's identity key, pinned at the first session.
    pin: Option<Vec<u8>>,
    /// The level of the pinned key: the four levels of the key manager (`docs/keys-and-trust.md`).
    trust: Trust,
    key_changed: bool,
    history: Vec<OldKey>,
    shown: HashMap<String, String>,
    /// Where a remembered wire text first showed: `me` (sent here) or the message id of the
    /// service. The same ciphertext elsewhere is a replay or a reflection, not a new message.
    origin: HashMap<String, String>,
    order: VecDeque<String>,
    /// Plain-text messages (service ids) this installation has seen, and whether each came while
    /// the session was active or broken: those show "not end-to-end encrypted".
    local: HashMap<String, bool>,
    local_order: VecDeque<String>,
    /// The wire text (its `msg_id`) that made the current session active.
    start: Option<String>,
}

impl Conv {
    fn new() -> Self {
        Self {
            s: Session::new(),
            pin: None,
            trust: Trust::Unknown,
            key_changed: false,
            history: Vec::new(),
            shown: HashMap::new(),
            origin: HashMap::new(),
            order: VecDeque::new(),
            local: HashMap::new(),
            local_order: VecDeque::new(),
            start: None,
        }
    }

    fn see(&mut self, id: &str, marked: bool) {
        if self.local.insert(id.to_string(), marked).is_none() {
            self.local_order.push_back(id.to_string());
            while self.local_order.len() > MAX_SHOWN {
                if let Some(old) = self.local_order.pop_front() {
                    self.local.remove(&old);
                }
            }
        }
    }

    fn remember(&mut self, id: String, value: String) {
        if self.shown.insert(id.clone(), value).is_none() {
            self.order.push_back(id);
            while self.order.len() > MAX_SHOWN {
                if let Some(old) = self.order.pop_front() {
                    self.shown.remove(&old);
                    self.origin.remove(&old);
                }
            }
        }
    }

    /// Whether the wire text `id` may show here (message `msg` of the service, or own); the first
    /// place it shows is kept.
    fn same_origin(&mut self, id: &str, msg: Option<&str>, from_me: bool) -> bool {
        let here = if from_me { "me" } else { msg.unwrap_or("") };
        match self.origin.get(id) {
            Some(o) if o == "me" || here == "me" => o == here,
            Some(o) => here.is_empty() || o.is_empty() || o == here,
            None => {
                self.origin.insert(id.to_string(), here.to_string());
                true
            }
        }
    }

    /// Pins the other side's key. A different one goes back to "unknown" and the old one into
    /// the history; a key that was blocked before is blocked again. A blocked key keeps no
    /// session: the wire text that tells the other side (decline or end) is returned.
    fn pin_peer(&mut self) -> Option<String> {
        let key = self.s.peer_key()?;
        if self.pin.as_ref() != Some(&key) {
            if let Some(old) = self.pin.take() {
                self.key_changed = true;
                self.history.push(OldKey {
                    key: B64.encode(&old),
                    at_ms: crate::core::state::now_ms(),
                    trust: self.trust,
                });
                if self.history.len() > MAX_HISTORY {
                    self.history.remove(0);
                }
            }
            let k = B64.encode(&key);
            let blocked = self
                .history
                .iter()
                .any(|h| h.key == k && h.trust == Trust::Blocked);
            self.trust = if blocked {
                Trust::Blocked
            } else {
                Trust::Unknown
            };
            self.pin = Some(key);
        }
        self.drop_if_blocked()
    }

    /// The other side's key (of the waiting invitation or the session) is blocked: the pinned
    /// one, or one blocked before another key came.
    fn peer_blocked(&self) -> bool {
        let Some(key) = self.s.peer_key() else {
            return false;
        };
        if self.pin.as_ref() == Some(&key) {
            return self.trust == Trust::Blocked;
        }
        let k = B64.encode(&key);
        self.history
            .iter()
            .any(|h| h.key == k && h.trust == Trust::Blocked)
    }

    fn drop_if_blocked(&mut self) -> Option<String> {
        if self.trust != Trust::Blocked {
            return None;
        }
        match self.s.phase() {
            Phase::Idle => None,
            Phase::Invited => self.s.decline().ok(),
            _ => Some(self.s.end()),
        }
    }
}

pub fn trust_name(t: Trust) -> &'static str {
    match t {
        Trust::Unknown => "unknown",
        Trust::Seen => "seen",
        Trust::Verified => "verified",
        Trust::Blocked => "blocked",
    }
}

/// An identity key as the key manager shows it: SHA-256, hex, in groups of four.
fn fingerprint(key: &[u8]) -> String {
    let hex: String = Sha256::digest(key)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    hex.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Serialize, Deserialize, Default)]
struct File {
    v: u32,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    identity: Option<String>,
    #[serde(default)]
    convs: BTreeMap<String, ConvFile>,
}

#[derive(Serialize, Deserialize)]
struct ConvFile {
    session: String,
    pin: Option<String>,
    #[serde(default)]
    trust: Trust,
    key_changed: bool,
    #[serde(default)]
    history: Vec<OldKey>,
    shown: Vec<(String, String)>,
    #[serde(default)]
    origin: Vec<(String, String)>,
    #[serde(default)]
    local: Vec<(String, bool)>,
    #[serde(default)]
    start: Option<String>,
}

struct Inner {
    store: store::Store,
    status: Status,
    enabled: bool,
    rule: Rule,
    identity: Option<Identity>,
    convs: HashMap<String, Conv>,
}

impl Inner {
    fn on(&self) -> bool {
        match self.rule {
            Rule::Forbidden => false,
            Rule::Required => true,
            Rule::Free => self.enabled,
        }
    }

    fn identity(&mut self) -> Option<&Identity> {
        if self.identity.is_none() {
            self.identity = Identity::generate();
        }
        self.identity.as_ref()
    }

    fn save(&mut self) {
        let mut file = File {
            v: 1,
            enabled: self.enabled,
            identity: self.identity.as_ref().map(|i| B64.encode(&*i.to_bytes())),
            convs: BTreeMap::new(),
        };
        for (k, c) in &self.convs {
            file.convs.insert(
                k.clone(),
                ConvFile {
                    session: B64.encode(&*c.s.save()),
                    pin: c.pin.as_ref().map(|p| B64.encode(p)),
                    trust: c.trust,
                    key_changed: c.key_changed,
                    history: c.history.clone(),
                    shown: c
                        .order
                        .iter()
                        .filter_map(|id| c.shown.get(id).map(|v| (id.clone(), v.clone())))
                        .collect(),
                    origin: c
                        .origin
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                    local: c
                        .local_order
                        .iter()
                        .filter_map(|id| c.local.get(id).map(|m| (id.clone(), *m)))
                        .collect(),
                    start: c.start.clone(),
                },
            );
        }
        let plain = Zeroizing::new(serde_json::to_vec(&file).unwrap_or_default());
        // Unreadable stays visible until the person starts again; a failed write is memory only.
        if self.status != Status::Unreadable {
            self.status = self.store.save(&plain);
            // A loss found only now counts as on, as at the start: the bar offers "start again".
            if self.status == Status::Unreadable {
                self.enabled = true;
            }
        }
    }
}

/// The identity of a wire message: its kind and payload (whitespace a service adds or the hint
/// line do not count).
fn msg_id(w: &wire::Wire) -> String {
    let mut h = Sha256::new();
    h.update(w.kind.name().as_bytes());
    h.update([0]);
    h.update(&w.payload);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn note_of(e: &Event) -> Option<&'static str> {
    Some(match e {
        Event::Text(_) => return None,
        Event::Invitation => "invitation",
        Event::Started => "started",
        Event::Declined => "declined",
        Event::Ended => "ended",
        Event::Renewed => "renewed",
        Event::Waiting => "waiting",
        Event::OutOfStep => "out-of-step",
        Event::Unreadable(Unreadable::Damaged) => "damaged",
        Event::Unreadable(Unreadable::OtherSession) => "other-session",
        Event::Unreadable(Unreadable::OtherDevice) => "other-device",
        Event::Ignored => "ignored",
    })
}

const NOTES: &[&str] = &[
    "invitation",
    "started",
    "declined",
    "ended",
    "renewed",
    "waiting",
    "out-of-step",
    "damaged",
    "other-session",
    "other-device",
    "ignored",
    "own-invite",
    "own-accept",
    "own-decline",
    "own-end",
    "own-renewal",
];

fn body_of(stored: &str) -> Body {
    if let Some(t) = stored.strip_prefix("t:") {
        return Body::Text(t.to_string());
    }
    let name = stored.strip_prefix("s:").unwrap_or("");
    Body::Note(
        NOTES
            .iter()
            .find(|n| **n == name)
            .copied()
            .unwrap_or("damaged"),
    )
}

/// Reads the state from the file (see [`Mls::new`]).
fn read(path: Option<PathBuf>, keys: Option<Arc<dyn KeyStore>>) -> Inner {
    let (store, plain, mut status) = store::Store::open(path, keys);
    let parsed = plain.map(|p| serde_json::from_slice::<File>(&p).ok().filter(|f| f.v == 1));
    // A seal that opens around content this version does not read is a lost state too.
    if matches!(parsed, Some(None)) {
        status = Status::Unreadable;
    }
    // So is an older copy put back: the sessions begun after it (and its switch) are unknown.
    let rolled = status == Status::RolledBack;
    if rolled {
        status = Status::Unreadable;
    }
    let file = parsed.flatten().unwrap_or_default();
    let mut convs = HashMap::new();
    for (k, f) in file.convs {
        let mut c = Conv::new();
        match B64
            .decode(&f.session)
            .ok()
            .and_then(|b| Session::load(&Zeroizing::new(b)))
        {
            Some(s) => c.s = s,
            // A session this version does not load would read as idle (plain text).
            None => status = Status::Unreadable,
        }
        c.pin = f.pin.and_then(|p| B64.decode(p).ok());
        c.trust = f.trust;
        c.key_changed = f.key_changed;
        c.history = f.history;
        for (id, v) in f.shown {
            c.remember(id, v);
        }
        c.origin = f
            .origin
            .into_iter()
            .filter(|(id, _)| c.shown.contains_key(id))
            .collect();
        for (id, marked) in f.local {
            c.see(&id, marked);
        }
        c.start = f.start;
        if rolled {
            // An older copy: no secret of it is ever used again.
            c.s.mark_restored();
        }
        convs.insert(k, c);
    }
    let identity = file
        .identity
        .and_then(|i| B64.decode(i).ok())
        .and_then(|b| Identity::from_bytes(&Zeroizing::new(b)));
    Inner {
        store,
        status,
        // The switch was in the lost file: assumed on, so the sessions it may have held refuse
        // plain text and the bar offers "start again".
        enabled: file.enabled || status == Status::Unreadable,
        rule: Rule::Free,
        identity,
        convs,
    }
}

pub struct Mls {
    g: Mutex<Inner>,
    notify: Arc<dyn Fn() + Send + Sync>,
}

impl Mls {
    pub fn new(
        path: Option<PathBuf>,
        keys: Option<Arc<dyn KeyStore>>,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        let inner = read(path, keys);
        Arc::new(Self {
            g: Mutex::new(inner),
            notify,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.g.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        (self.notify)();
    }

    pub fn enabled(&self) -> bool {
        self.lock().on()
    }

    pub fn status(&self) -> Status {
        self.lock().status
    }

    pub fn rule(&self) -> Rule {
        self.lock().rule
    }

    pub fn set_enabled(&self, on: bool) {
        {
            let mut g = self.lock();
            if g.rule != Rule::Free || g.enabled == on {
                return;
            }
            g.enabled = on;
            g.save();
        }
        self.changed();
    }

    pub fn set_rule(&self, rule: Rule) {
        self.lock().rule = rule;
        self.changed();
    }

    /// The person starts again after the state file could not be read.
    pub fn forget_unreadable(&self) {
        {
            let mut g = self.lock();
            if g.status != Status::Unreadable {
                return;
            }
            g.status = Status::Memory;
            g.save();
        }
        self.changed();
    }

    /// An account was removed: the sessions, pins and remembered texts of its conversations
    /// (`<account>|...`) go.
    pub fn forget_account(&self, account: &str) {
        let prefix = format!("{account}|");
        {
            let mut g = self.lock();
            let before = g.convs.len();
            g.convs.retain(|k, _| !k.starts_with(&prefix));
            if g.convs.len() == before {
                return;
            }
            g.save();
        }
        self.changed();
    }

    /// The keyring did not answer at the start (locked): the file is read once it does, as long
    /// as nothing was begun in memory instead (`act` refuses to begin while it is blocked).
    /// `true` when the state was read.
    fn reread_blocked(&self) -> bool {
        let mut g = self.lock();
        if !g.store.is_blocked() || g.status != Status::Unreadable {
            return false;
        }
        let (path, keys) = g.store.place();
        let fresh = read(path, keys);
        if fresh.store.is_blocked() {
            return false;
        }
        let rule = g.rule;
        *g = fresh;
        g.rule = rule;
        true
    }

    /// What a send in `conv` must do. While a session exists (or this side waits for one), the
    /// text is encrypted or not sent at all.
    pub fn plan(&self, conv: &str) -> Plan {
        if self.reread_blocked() {
            self.changed();
        }
        let mut g = self.lock();
        // A keyring that did not answer at the start may tell of a lost state now.
        if g.store.recheck() {
            g.status = Status::Unreadable;
            g.enabled = true;
        }
        let (phase, protects) = g
            .convs
            .get(conv)
            .map_or((Phase::Idle, false), |c| (c.s.phase(), c.s.protects()));
        // Switched off or not: a lost state may have held a session, and a known one refuses
        // when switched off too (`error-mls-off`).
        if g.status == Status::Unreadable && may_hold(conv) {
            return Plan::Refuse("error-mls-unreadable");
        }
        if !protects {
            return Plan::Plain;
        }
        if !g.on() {
            return Plan::Refuse("error-mls-off");
        }
        match phase {
            Phase::Active => Plan::Encrypt,
            Phase::Inviting => Plan::Refuse("error-mls-waiting"),
            Phase::Invited => Plan::Refuse("error-mls-crossed"),
            _ => Plan::Refuse("error-mls-broken"),
        }
    }

    /// The conversation's session is active (for the lock level).
    pub fn active(&self, conv: &str) -> Option<bool> {
        let g = self.lock();
        let c = g.convs.get(conv)?;
        (g.on() && c.s.phase() == Phase::Active).then_some(c.trust == Trust::Verified)
    }

    /// What the row of message `msg` shows of `text`; `None` for a text that is not a wire
    /// message.
    pub fn row_of(&self, conv: &str, msg: Option<&str>, text: &str, from_me: bool) -> Option<Body> {
        if !wire::looks_like(text) {
            return None;
        }
        let w = wire::parse(text)?;
        let id = msg_id(&w);
        let mut g = self.lock();
        if !g.on() {
            return Some(Body::Hint(w.kind.hint()));
        }
        let rule = g.rule;
        let c = g.convs.entry(conv.to_string()).or_insert_with(Conv::new);
        if c.shown.contains_key(&id) {
            if !c.same_origin(&id, msg, from_me) {
                return Some(Body::Note("damaged"));
            }
            return c.shown.get(&id).map(|v| body_of(v));
        }
        let mut shown = None;
        for (t, e) in c.s.receive(text, from_me) {
            let Some(tw) = wire::parse(&t) else { continue };
            let value = match (&e, from_me) {
                (Event::Text(s), _) => format!("t:{s}"),
                // Not remembered when it was sent: another device, or before a restore.
                (Event::Ignored, true) => "s:other-device".into(),
                _ => format!("s:{}", note_of(&e).unwrap_or("damaged")),
            };
            if matches!(e, Event::Started | Event::Invitation) {
                // shortcut: the decline or end for a blocked key is not sent from a row (no
                // network here); the other side sees its messages go unread. Upgrade when rows
                // can send.
                if c.peer_blocked() {
                    // Dropped without moving the pin, and a broken session stays closed: a
                    // blocked key can neither end a session nor open plain text.
                    if c.s.has_offer() {
                        let _ = c.s.decline();
                    } else {
                        let _ = c.s.end();
                    }
                } else {
                    let _ = c.pin_peer();
                }
            }
            if e == Event::Ended && rule == Rule::Required {
                c.s.keep_closed();
            }
            let tid = msg_id(&tw);
            if e == Event::Started && c.s.phase() == Phase::Active {
                c.start = Some(tid.clone());
            }
            if tid == id {
                shown = Some(body_of(&value));
            }
            c.remember(tid, value);
        }
        c.same_origin(&id, msg, from_me);
        g.save();
        drop(g);
        self.changed();
        shown
    }

    /// The plain-text messages of `conv` that came while its session was active or broken, of
    /// `msgs` (service ids and texts, oldest first, without own unsent ones). "Came" is the order
    /// this installation saw them in, not the service's time: a message is new when it was not
    /// seen before and shows behind one that was (and behind the session's start). What shows in
    /// front of everything seen is older history and is never marked (`docs/mls.md`).
    pub fn unprotected<'a>(&self, conv: &str, msgs: &[(&'a str, &'a str)]) -> HashSet<&'a str> {
        let mut out = HashSet::new();
        let mut g = self.lock();
        let on = g.on();
        let Some(c) = g.convs.get_mut(conv) else {
            return out;
        };
        let watch = on && matches!(c.s.phase(), Phase::Active | Phase::Broken(_));
        // Each wire text is parsed once: its `msg_id`, `None` for a plain text.
        let list: Vec<(&'a str, Option<String>)> = msgs
            .iter()
            .map(|&(id, t)| {
                let w = wire::looks_like(t).then(|| wire::parse(t)).flatten();
                (id, w.map(|w| msg_id(&w)))
            })
            .collect();
        let any = list.iter().any(|(id, w)| match w {
            Some(w) => c.shown.contains_key(w),
            None => c.local.contains_key(*id),
        });
        // Nothing of the list was seen before: all of it is newer than what was (a conversation
        // seen for the first time has nothing to compare with, and only takes note).
        let fresh = c.local.is_empty();
        let mut behind = !any && !fresh;
        let mut started = c
            .start
            .as_ref()
            .is_none_or(|s| !list.iter().any(|(_, w)| w.as_ref() == Some(s)));
        let mut changed = false;
        for (id, w) in list {
            if let Some(w) = w {
                started |= c.start.as_ref() == Some(&w);
                behind |= c.shown.contains_key(&w);
                continue;
            }
            match c.local.get(id) {
                Some(marked) => {
                    if *marked {
                        out.insert(id);
                    }
                    behind = true;
                }
                None if behind || (fresh && !any) => {
                    let marked = watch && behind && started;
                    c.see(id, marked);
                    changed = true;
                    if marked {
                        out.insert(id);
                    }
                }
                None => {}
            }
        }
        if changed {
            g.save();
        }
        out
    }

    fn act(
        &self,
        conv: &str,
        value: String,
        f: impl FnOnce(&mut Session, &Identity) -> Result<String, whinchat_mls::Error>,
    ) -> Result<String, &'static str> {
        let out = {
            let mut g = self.lock();
            // Ending stays possible while off (also by the policy): a session refuses every
            // send, and ending it is the way back to plain text.
            let ending = value == "s:own-end" && g.convs.get(conv).is_some_and(|c| c.s.protects());
            if !g.on() && !ending {
                return Err("error-mls-off");
            }
            // The file is read once the keyring answers: a session begun now would be lost then.
            if g.status == Status::Unreadable
                && g.store.is_blocked()
                && matches!(value.as_str(), "s:own-invite" | "s:own-accept")
            {
                return Err("error-mls-unreadable");
            }
            let id = g.identity().map(|i| Identity::from_bytes(&i.to_bytes()));
            let Some(Some(id)) = id else {
                return Err("error-mls-failed");
            };
            let c = g.convs.entry(conv.to_string()).or_insert_with(Conv::new);
            // A blocked key gets no session (`docs/keys-and-trust.md`).
            if c.trust == Trust::Blocked && !matches!(value.as_str(), "s:own-decline" | "s:own-end")
            {
                return Err("error-mls-blocked");
            }
            let out = f(&mut c.s, &id).map_err(|e| match e {
                whinchat_mls::Error::State => "error-mls-state",
                whinchat_mls::Error::TooLarge => "error-mls-too-large",
                whinchat_mls::Error::Failed => "error-mls-failed",
            })?;
            if value == "s:own-accept" && c.pin_peer().is_some() {
                g.save();
                return Err("error-mls-blocked");
            }
            if let Some(w) = wire::parse(&out) {
                if value == "s:own-accept" {
                    c.start = Some(msg_id(&w));
                }
                c.remember(msg_id(&w), value);
                c.same_origin(&msg_id(&w), None, true);
            }
            g.save();
            out
        };
        self.changed();
        Ok(out)
    }

    /// Starts (or rebuilds) the session: the invitation to send.
    pub fn start(&self, conv: &str) -> Result<String, &'static str> {
        self.act(conv, "s:own-invite".into(), Session::invite)
    }

    pub fn accept(&self, conv: &str) -> Result<String, &'static str> {
        self.act(conv, "s:own-accept".into(), Session::accept)
    }

    pub fn decline(&self, conv: &str) -> Result<String, &'static str> {
        self.act(conv, "s:own-decline".into(), |s, _| s.decline())
    }

    /// Ends the session; refused while the policy requires encryption.
    pub fn end(&self, conv: &str) -> Result<String, &'static str> {
        if self.rule() == Rule::Required {
            return Err("error-mls-required");
        }
        self.act(conv, "s:own-end".into(), |s, _| Ok(s.end()))
    }

    /// A send went wrong after a session action: the session goes back to what is safe (an
    /// acceptance that never arrived is ended here as well).
    pub fn action_failed(&self, conv: &str) {
        {
            let mut g = self.lock();
            if let Some(c) = g.convs.get_mut(conv)
                && c.s.phase() == Phase::Active
            {
                c.s.mark_restored();
            }
            g.save();
        }
        self.changed();
    }

    /// The key renewal to send before the next message, when one is due.
    pub fn renewal(&self, conv: &str) -> Option<String> {
        let mut g = self.lock();
        let id = Identity::from_bytes(&g.identity.as_ref()?.to_bytes())?;
        let c = g.convs.get_mut(conv)?;
        if !c.s.renewal_due() {
            return None;
        }
        let out = c.s.begin_renewal(&id).ok()?;
        if let Some(w) = wire::parse(&out) {
            c.remember(msg_id(&w), "s:own-renewal".into());
            c.same_origin(&msg_id(&w), None, true);
        }
        Some(out)
    }

    /// The renewal went out (or not).
    pub fn renewal_done(&self, conv: &str, sent: bool) {
        let mut g = self.lock();
        if let Some(c) = g.convs.get_mut(conv) {
            if sent {
                if c.s.confirm_renewal().is_err() {
                    c.s.cancel_renewal();
                }
            } else {
                c.s.cancel_renewal();
            }
        }
        g.save();
    }

    /// The wire text of a message in an active session; the text is remembered for the echo.
    pub fn encrypt(&self, conv: &str, text: &str) -> Result<String, &'static str> {
        self.act(conv, format!("t:{text}"), |s, id| s.encrypt(id, text))
    }

    pub fn safety_number(&self, conv: &str) -> Option<String> {
        let g = self.lock();
        let id = g.identity.as_ref()?;
        g.convs.get(conv)?.s.safety_number(id)
    }

    /// The text of the QR code of the safety number.
    pub fn code_text(&self, conv: &str) -> Option<String> {
        self.safety_number(conv)
            .map(|n| format!("{CODE_PREFIX}{}", n.replace(' ', "")))
    }

    /// Whether a pasted code text (or a typed number) names this session's safety number.
    /// `None` when the text is neither.
    pub fn check_code(&self, conv: &str, text: &str) -> Option<bool> {
        let digits = parse_code(text)?;
        let mine = self.safety_number(conv)?.replace(' ', "");
        Some(digits == mine)
    }

    /// Sets the level of the conversation's pinned key. "verified" needs an active session (the
    /// safety number was compared); "blocked" ends the session: the wire text to send then.
    pub fn set_level(&self, conv: &str, level: &str) -> Result<Option<String>, &'static str> {
        let trust = Trust::parse(level).ok_or("error-mls-state")?;
        let out = {
            let mut g = self.lock();
            let Some(c) = g.convs.get_mut(conv).filter(|c| c.pin.is_some()) else {
                return Err("error-mls-state");
            };
            if trust == Trust::Verified && c.s.phase() != Phase::Active {
                return Err("error-mls-state");
            }
            c.trust = trust;
            c.key_changed = false;
            let out = c.drop_if_blocked();
            g.save();
            out
        };
        self.changed();
        Ok(out)
    }

    /// Own key and the keys of the other sides, for the key manager.
    pub fn identities(&self) -> (Option<String>, Vec<(String, Value)>) {
        let g = self.lock();
        let own = g.identity.as_ref().map(|i| fingerprint(i.public()));
        let mut list: Vec<(String, Value)> = g
            .convs
            .iter()
            .filter_map(|(k, c)| {
                let pin = c.pin.as_ref()?;
                let history: Vec<Value> = c
                    .history
                    .iter()
                    .rev()
                    .map(|h| {
                        json!({
                            "fingerprint": B64.decode(&h.key).map_or_else(|_| String::new(), |b| fingerprint(&b)),
                            "atMs": h.at_ms,
                            "level": trust_name(h.trust),
                        })
                    })
                    .collect();
                Some((
                    k.clone(),
                    json!({
                        "key": k,
                        "fingerprint": fingerprint(pin),
                        "level": trust_name(c.trust),
                        "keyChanged": c.key_changed,
                        "phase": c.s.phase().name(),
                        "history": history,
                    }),
                ))
            })
            .collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        (own, list)
    }

    /// The conversation as the interface shows it.
    pub fn conv_json(&self, conv: &str, eligible: bool) -> Value {
        let mut g = self.lock();
        let on = g.on();
        let rule = g.rule;
        let has_identity = g.identity.is_some();
        let Some(c) = g.convs.get_mut(conv) else {
            return json!({"key": conv, "eligible": eligible, "on": on, "phase": "idle"});
        };
        let phase = c.s.phase();
        let (trust, changed, offer) = (c.trust, c.key_changed, c.s.has_offer());
        let mut v = json!({
            "key": conv,
            "eligible": eligible,
            "on": on,
            "phase": phase.name(),
            "verified": trust == Trust::Verified,
            "level": trust_name(trust),
            "keyChanged": changed,
            "hasOffer": offer,
            "crossed": c.s.crossed(),
            "required": rule == Rule::Required,
        });
        drop(g);
        if has_identity && phase == Phase::Active {
            v["safetyNumber"] = json!(self.safety_number(conv).unwrap_or_default());
            v["codeText"] = json!(self.code_text(conv).unwrap_or_default());
        }
        v
    }

    /// "Delete all local data".
    pub fn destroy(&self) {
        let mut g = self.lock();
        g.store.destroy();
        g.convs.clear();
        g.identity = None;
        g.enabled = false;
        // Nothing of a lost state is left to protect: a new profile, as at a first start.
        if g.status == Status::Unreadable {
            g.status = Status::Stored;
        }
    }

    /// Demo only: an active session with a second, in-process client, and two messages from
    /// it, so the demo shows the feature. Returns the other side's wire texts to show.
    pub fn seed_demo(&self, conv: &str) -> Vec<String> {
        let Some(peer_id) = Identity::generate() else {
            return Vec::new();
        };
        let mut peer = Session::new();
        let Ok(invite) = peer.invite(&peer_id) else {
            return Vec::new();
        };
        {
            let mut g = self.lock();
            g.enabled = true;
            let c = g.convs.entry(conv.to_string()).or_insert_with(Conv::new);
            c.s.receive(&invite, false);
        }
        let Ok(accept) = self.accept(conv) else {
            return Vec::new();
        };
        peer.receive(&accept, false);
        // The other side was verified, then came back with a new key: the key manager shows the
        // change and the old key in the history.
        let _ = self.set_level(conv, "verified");
        let (Some(peer_id), mut peer) = (Identity::generate(), Session::new()) else {
            return Vec::new();
        };
        let Ok(invite) = peer.invite(&peer_id) else {
            return Vec::new();
        };
        {
            let mut g = self.lock();
            if let Some(c) = g.convs.get_mut(conv) {
                c.s.receive(&invite, false);
                let _ = c.pin_peer();
            }
        }
        let Ok(accept) = self.accept(conv) else {
            return Vec::new();
        };
        peer.receive(&accept, false);
        [
            "This message was encrypted on the other side.",
            "Compare the safety number to verify.",
        ]
        .iter()
        .filter_map(|t| peer.encrypt(&peer_id, t).ok())
        .collect()
    }
}

/// The digits of a safety number from a QR code text or a typed number.
fn parse_code(text: &str) -> Option<String> {
    let t = text.trim();
    if t.len() > 256 {
        return None;
    }
    let digits = t.strip_prefix(CODE_PREFIX).unwrap_or(t);
    let d: String = digits.chars().filter(|c| *c != ' ').collect();
    (d.len() == 60 && d.chars().all(|c| c.is_ascii_digit())).then_some(d)
}
