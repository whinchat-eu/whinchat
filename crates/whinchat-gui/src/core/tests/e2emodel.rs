//! A model check of the end-to-end state (OpenPGP key list and MLS state): random walks with a
//! fixed seed over what can happen to the files and the keyring (gone, altered, an older copy
//! put back, a newer version, a keyring that does not answer or answers later) and what the
//! person does (switch on or off, set a conversation, import, trust, sign out, delete all data,
//! lock, start with an empty list, start or end a session, restart). After every step:
//!
//! 1. a conversation that was protected is never sent in the clear until the person chose so
//!    (start with an empty list, start again, end the session, switch the conversation off,
//!    sign out, delete all data). Not knowable, so not checked: the file is gone and the keyring
//!    does not answer right now (that looks like a profile that never had one);
//! 2. at the end of a walk, the person has a way out of every block;
//! 3. an own secret key never leaves the list in a run, and one that was stored is back after a
//!    restart unless the interface says the list is lost or not readable.
//!
//! A failing walk is shrunk to the shortest sequence that still fails, and shown.
//! `WHINCHAT_MODEL_WALKS=<n>` runs more walks (a longer hunt).

// The texts name OpenPGP; they are not code.
#![allow(clippy::doc_markdown)]

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use serde_json::Value;
use whinchat_pgp::keyring::Source;
use whinchat_pgp::testing::{generate, public_armor, secret_armor};

use crate::core::cache::{KeyRecord, KeyStore, MemoryKeyStore};
use crate::core::mls::{self, Mls, Rule};
use crate::core::pgp::{self, ImportKind, Pgp, Wiring};

/// An OpenPGP conversation, and one never set.
const P: &str = "corp:p|c";
const PQ: &str = "corp:p|fresh";
/// A conversation that can hold an MLS session, and one that never held one.
const M: &str = "talk:p|c";
const MQ: &str = "talk:p|fresh";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    // What happens to the files and the keyring.
    Restart,
    KeyringDown,
    KeyringUp,
    Backup,
    Delete,
    Corrupt,
    PutBack,
    Newer,
    // What the person does.
    PgpOn,
    PgpOff,
    Protect,
    Unprotect,
    ImportSecret,
    ImportPublic,
    Trust,
    SignOut,
    DeleteAll,
    Lock,
    Unlock,
    StartEmpty,
    MlsOn,
    MlsOff,
    Forbid,
    Allow,
    Session,
    End,
    Send,
}

const ALL: &[Act] = &[
    Act::Restart,
    Act::KeyringDown,
    Act::KeyringUp,
    Act::Backup,
    Act::Delete,
    Act::Corrupt,
    Act::PutBack,
    Act::Newer,
    Act::PgpOn,
    Act::PgpOff,
    Act::Protect,
    Act::Unprotect,
    Act::ImportSecret,
    Act::ImportPublic,
    Act::Trust,
    Act::SignOut,
    Act::DeleteAll,
    Act::Lock,
    Act::Unlock,
    Act::StartEmpty,
    Act::MlsOn,
    Act::MlsOff,
    Act::Forbid,
    Act::Allow,
    Act::Session,
    Act::End,
    Act::Send,
];

struct Keys {
    own: Vec<u8>,
    contact: Vec<u8>,
    contact_fp: String,
}

fn keys() -> &'static Keys {
    static K: OnceLock<Keys> = OnceLock::new();
    K.get_or_init(|| {
        let own = generate("own@example.invalid", None);
        let contact = generate("contact@example.invalid", None);
        Keys {
            own: secret_armor(&own),
            contact: public_armor(&contact),
            contact_fp: contact.fingerprint().to_hex(),
        }
    })
}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .unwrap()
    })
}

/// What the person did, as far as the code showed it.
#[derive(Default, Clone, Copy)]
struct Ghost {
    /// The OpenPGP conversation is protected in this run, and was while the list was stored.
    pgp_run: bool,
    pgp_dur: bool,
    mls_run: bool,
    mls_dur: bool,
    /// The own secret key is in the list in this run, and was while the list was stored.
    secret_run: bool,
    secret_dur: bool,
}

struct World {
    _dir: tempfile::TempDir,
    pgp_path: PathBuf,
    mls_path: PathBuf,
    keys: Arc<MemoryKeyStore>,
    pgp: Arc<Pgp>,
    mls: Arc<Mls>,
    rule: Rule,
    locked: bool,
    backup: (Option<Vec<u8>>, Option<Vec<u8>>),
    g: Ghost,
}

fn open(w_pgp: &Path, w_mls: &Path, keys: &Arc<MemoryKeyStore>) -> (Arc<Pgp>, Arc<Mls>) {
    let ks = keys.clone() as Arc<dyn KeyStore>;
    let pgp = Pgp::new(
        runtime().handle().clone(),
        Some(w_pgp.to_path_buf()),
        Some(ks.clone()),
        Wiring::none(),
        Arc::new(|| {}),
    );
    let mls = Mls::new(Some(w_mls.to_path_buf()), Some(ks), Arc::new(|| {}));
    (pgp, mls)
}

fn down(keys: &MemoryKeyStore) -> bool {
    keys.down.load(Ordering::SeqCst)
}

/// Rewrites a sealed file as a newer version of the program would: its own format number and
/// the next write counter, also in the keyring.
fn newer(path: &Path, keys: &MemoryKeyStore, name: &str, mls: bool) {
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let was = keys.down.swap(false, Ordering::SeqCst);
    let rec = keys.load(name).ok().flatten();
    if let Some(rec) = rec {
        let magic: &[u8] = if mls {
            crate::core::mls::store::MAGIC
        } else {
            crate::core::pgp::store::MAGIC
        };
        let rest = &bytes[8..];
        let nonce: [u8; 24] = rest[..24].try_into().unwrap();
        let sealed = if mls { &rest[32..] } else { &rest[24..] };
        if let Some(plain) = rec.key.open(magic, &nonce, sealed) {
            let next = rec.counter + 1;
            let body = if mls { &plain[8..] } else { &plain[..] };
            let mut v: Value = serde_json::from_slice(body).unwrap();
            v["v"] = 2.into();
            if !mls {
                v["counter"] = next.into();
            }
            let mut inner = Vec::new();
            if mls {
                inner.extend_from_slice(&next.to_be_bytes());
            }
            inner.extend_from_slice(&serde_json::to_vec(&v).unwrap());
            let (n, s) = rec.key.seal(magic, &inner).unwrap();
            let mut out = magic.to_vec();
            out.extend_from_slice(&n);
            if mls {
                out.extend_from_slice(&next.to_be_bytes());
            }
            out.extend_from_slice(&s);
            std::fs::write(path, out).unwrap();
            keys.store(
                name,
                &KeyRecord {
                    key: rec.key,
                    counter: next,
                },
            )
            .unwrap();
        }
    }
    keys.down.store(was, Ordering::SeqCst);
}

fn corrupt(path: &Path) {
    if let Ok(mut b) = std::fs::read(path) {
        let last = b.len() - 1;
        b[last] ^= 1;
        std::fs::write(path, b).unwrap();
    }
}

fn put(path: &Path, bytes: Option<&Vec<u8>>) {
    match bytes {
        Some(b) => std::fs::write(path, b).unwrap(),
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let pgp_path = dir.path().join("pgp-keys.bin");
        let mls_path = dir.path().join("mls-state.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let (pgp, mls) = open(&pgp_path, &mls_path, &keys);
        Self {
            _dir: dir,
            pgp_path,
            mls_path,
            keys,
            pgp,
            mls,
            rule: Rule::Free,
            locked: false,
            backup: (None, None),
            g: Ghost::default(),
        }
    }

    fn view(&self) -> Value {
        serde_json::from_str(&self.pgp.view_json(&[(P.to_string(), false)])).unwrap()
    }

    fn mls_protects(&self) -> bool {
        let phase = self.mls.conv_json(M, true)["phase"].clone();
        !matches!(phase.as_str(), Some("idle" | "invited"))
    }

    /// Whether the list has the own key, and is stored.
    fn own_key(v: &Value) -> bool {
        v["own"].as_array().is_some_and(|a| !a.is_empty())
    }

    /// Nothing tells whether a list was written: the file is gone and the keyring is away.
    fn unknowable(&self, path: &Path) -> bool {
        down(&self.keys) && !path.exists()
    }

    /// Runs one step; `Err` names the broken rule.
    fn step(&mut self, a: Act) -> Result<(), String> {
        let before = self.g;
        match a {
            Act::Restart => {
                let (p, m) = open(&self.pgp_path, &self.mls_path, &self.keys);
                self.pgp = p;
                self.mls = m;
                self.mls.set_rule(self.rule);
                self.locked = false;
                self.g.pgp_run = self.g.pgp_dur;
                self.g.mls_run = self.g.mls_dur;
                self.g.secret_run = false;
                let v = self.view();
                if self.g.secret_dur
                    && v["status"] == "stored"
                    && !Self::own_key(&v)
                    && !self.unknowable(&self.pgp_path)
                {
                    return Err("a stored secret key is gone after a restart, silently".into());
                }
            }
            Act::KeyringDown => self.keys.down.store(true, Ordering::SeqCst),
            Act::KeyringUp => self.keys.down.store(false, Ordering::SeqCst),
            Act::Backup => {
                self.backup = (
                    std::fs::read(&self.pgp_path).ok(),
                    std::fs::read(&self.mls_path).ok(),
                );
            }
            Act::Delete => {
                let _ = std::fs::remove_file(&self.pgp_path);
                let _ = std::fs::remove_file(&self.mls_path);
            }
            Act::Corrupt => {
                corrupt(&self.pgp_path);
                corrupt(&self.mls_path);
            }
            Act::PutBack => {
                put(&self.pgp_path, self.backup.0.as_ref());
                put(&self.mls_path, self.backup.1.as_ref());
            }
            Act::Newer => {
                newer(&self.pgp_path, &self.keys, "pgp-v1", false);
                newer(&self.mls_path, &self.keys, "mls-v1", true);
            }
            Act::PgpOn => self.pgp.set_enabled(true),
            Act::PgpOff => self.pgp.set_enabled(false),
            Act::Protect | Act::Unprotect => {
                self.pgp
                    .set_conv(P, a == Act::Protect, &[keys().contact_fp.clone()], None);
            }
            Act::ImportSecret => {
                self.pgp
                    .import_bytes(&keys().own, ImportKind::Secret, Source::File);
            }
            Act::ImportPublic => {
                self.pgp
                    .import_bytes(&keys().contact, ImportKind::Public, Source::File);
            }
            Act::Trust => self.pgp.set_trust(&keys().contact_fp, true),
            Act::SignOut => {
                for acct in ["corp:p", "talk:p"] {
                    self.pgp.forget_account(acct);
                    self.mls.forget_account(acct);
                }
            }
            Act::DeleteAll => {
                self.pgp.destroy();
                self.mls.destroy();
                let _ = std::fs::remove_file(&self.pgp_path);
                let _ = std::fs::remove_file(&self.mls_path);
                self.locked = false;
                self.g = Ghost::default();
            }
            Act::Lock => {
                self.pgp.lock_keys();
                self.locked = true;
            }
            Act::Unlock => {
                self.pgp.unlock_keys();
                self.locked = false;
            }
            Act::StartEmpty => {
                self.pgp.start_empty_list();
                self.mls.forget_unreadable();
            }
            Act::MlsOn => self.mls.set_enabled(true),
            Act::MlsOff => self.mls.set_enabled(false),
            Act::Forbid | Act::Allow => {
                self.rule = if a == Act::Forbid {
                    Rule::Forbidden
                } else {
                    Rule::Free
                };
                self.mls.set_rule(self.rule);
            }
            Act::Session => {
                let peer = Mls::new(None, None, Arc::new(|| {}));
                peer.set_enabled(true);
                if let Ok(invite) = peer.start(M) {
                    self.mls.row_of(M, Some("invite"), &invite, false);
                    if let Ok(accept) = self.mls.accept(M) {
                        peer.row_of(M, None, &accept, false);
                    }
                }
            }
            Act::End => {
                let _ = self.mls.end(M);
            }
            Act::Send => {
                // The hub asks both before every send (`hub/pgp.rs`).
                let _ = self.pgp.plan(P);
                if self.mls.plan(M) == mls::Plan::Encrypt {
                    let _ = self.mls.encrypt(M, "a text");
                }
            }
        }
        self.observe(a, before)
    }

    fn observe(&mut self, a: Act, before: Ghost) -> Result<(), String> {
        // What the person set, as the code shows it.
        let chose_pgp = matches!(
            a,
            Act::Protect | Act::Unprotect | Act::SignOut | Act::StartEmpty | Act::DeleteAll
        );
        let chose_mls = matches!(
            a,
            Act::Session | Act::End | Act::SignOut | Act::StartEmpty | Act::DeleteAll
        );
        if !self.locked {
            let v = self.view();
            let (on, stored) = (v["convs"][P]["enabled"] == true, v["status"] == "stored");
            if chose_pgp {
                self.g.pgp_run = on;
            }
            if stored && (chose_pgp || on) {
                self.g.pgp_dur = on;
            }
            let own = Self::own_key(&v);
            // A list that is lost or not readable says so (its file is kept aside); a stored key
            // the list cannot read now comes back with it. One that was never written is lost.
            let told = matches!(
                v["status"].as_str(),
                Some("unreadable" | "rolled-back" | "missing")
            ) || (before.secret_dur
                && (v["status"] == "blocked" || self.unknowable(&self.pgp_path)));
            if before.secret_run && !own && !told && a != Act::DeleteAll && a != Act::Restart {
                return Err("the own secret key left the list in this run".into());
            }
            self.g.secret_run = own;
            if stored && (own || matches!(a, Act::DeleteAll | Act::StartEmpty)) {
                self.g.secret_dur = own;
            }
        }
        let on = self.mls_protects();
        if chose_mls {
            self.g.mls_run = on;
        }
        if self.mls.status() == mls::Status::Stored && (chose_mls || on) {
            self.g.mls_dur = on;
        }
        // Rule 1.
        if self.g.pgp_run
            && self.pgp.plan(P) == pgp::Plan::Plain
            && !self.unknowable(&self.pgp_path)
        {
            return Err("an OpenPGP conversation would send in the clear".into());
        }
        if self.g.mls_run
            && self.mls.plan(M) == mls::Plan::Plain
            && !self.unknowable(&self.mls_path)
        {
            return Err("an MLS conversation would send in the clear".into());
        }
        Ok(())
    }

    /// Rule 2: what the person can do ends every block (the keyring and the policy stay): in
    /// this run, or after starting the program again.
    fn way_out(&mut self) -> Result<(), String> {
        let mut last = String::new();
        for restart in [false, true] {
            if restart {
                self.step(Act::Restart)?;
            }
            for a in [
                Act::Unlock,
                Act::StartEmpty,
                Act::PgpOn,
                Act::Unprotect,
                Act::End,
            ] {
                self.step(a)?;
            }
            let pgp_ok = [P, PQ].iter().all(|c| self.pgp.plan(c) == pgp::Plan::Plain);
            let mls_ok = [M, MQ].iter().all(|c| self.mls.plan(c) == mls::Plan::Plain);
            if pgp_ok && mls_ok {
                return Ok(());
            }
            last = format!(
                "no way out: OpenPGP {:?}/{:?}, MLS {:?}/{:?}",
                self.pgp.plan(P),
                self.pgp.plan(PQ),
                self.mls.plan(M),
                self.mls.plan(MQ)
            );
        }
        Err(last)
    }
}

/// Runs a walk; the step that broke a rule and why.
fn run(walk: &[Act]) -> Result<(), (usize, String)> {
    let mut w = World::new();
    for (i, a) in walk.iter().enumerate() {
        w.step(*a).map_err(|e| (i, e))?;
    }
    w.way_out().map_err(|e| (walk.len(), e))
}

/// The shortest part of a failing walk that still fails the same way.
fn shrink(mut walk: Vec<Act>, why: &str) -> Vec<Act> {
    let fails = |w: &[Act]| matches!(run(w), Err((_, e)) if e == why);
    let mut i = 0;
    while i < walk.len() {
        let mut shorter = walk.clone();
        shorter.remove(i);
        if fails(&shorter) {
            walk = shorter;
        } else {
            i += 1;
        }
    }
    walk
}

/// A small generator with a fixed seed (xorshift), so every run walks the same paths.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap_or(0)
    }
}

/// What makes a conversation protected and a key worth keeping: a walk starts with some of it.
const SETUP: &[Act] = &[
    Act::PgpOn,
    Act::Protect,
    Act::ImportSecret,
    Act::MlsOn,
    Act::Session,
    Act::Backup,
];

/// The losses and the ways back.
const LOSSES: &[Act] = &[
    Act::Restart,
    Act::KeyringDown,
    Act::KeyringUp,
    Act::Backup,
    Act::Delete,
    Act::Corrupt,
    Act::PutBack,
    Act::Newer,
    Act::Lock,
    Act::Unlock,
    Act::StartEmpty,
    Act::Send,
];

/// The losses and the ways back come three times as often as the rest.
fn weight(a: Act) -> usize {
    if LOSSES.contains(&a) { 3 } else { 1 }
}

fn walk(rng: &mut Rng) -> Vec<Act> {
    let mut out: Vec<Act> = SETUP
        .iter()
        .copied()
        .filter(|_| rng.below(3) != 0)
        .collect();
    let total: usize = ALL.iter().map(|a| weight(*a)).sum();
    for _ in 0..3 + rng.below(8) {
        let mut pick = rng.below(total);
        for a in ALL {
            if pick < weight(*a) {
                out.push(*a);
                break;
            }
            pick -= weight(*a);
        }
    }
    out
}

/// The shortest walks the model found against the code before the fixes (`huntd-report.md`).
const FOUND: &[&[Act]] = &[
    // The list is gone while the keyring did not answer at the start; it answers before the
    // send.
    &[
        Act::PgpOn,
        Act::Protect,
        Act::KeyringDown,
        Act::Delete,
        Act::Restart,
        Act::KeyringUp,
    ],
    &[
        Act::MlsOn,
        Act::Session,
        Act::KeyringDown,
        Act::Delete,
        Act::Restart,
        Act::KeyringUp,
    ],
    // The same behind the panic lock.
    &[
        Act::PgpOn,
        Act::Protect,
        Act::KeyringDown,
        Act::Delete,
        Act::Restart,
        Act::Lock,
        Act::KeyringUp,
    ],
    // A secret key imported while the keyring did not answer: gone at the lock, or when the
    // keyring answers and the stored list is read.
    &[
        Act::PgpOn,
        Act::KeyringDown,
        Act::Restart,
        Act::PgpOn,
        Act::ImportSecret,
        Act::Lock,
        Act::Unlock,
    ],
    &[
        Act::PgpOn,
        Act::KeyringDown,
        Act::Restart,
        Act::PgpOn,
        Act::ImportSecret,
        Act::KeyringUp,
        Act::Send,
    ],
];

#[test]
fn the_end_to_end_state_never_falls_back_to_plain_text_and_always_has_a_way_out() {
    let walks = std::env::var("WHINCHAT_MODEL_WALKS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(150);
    // `WHINCHAT_MODEL_DEPTH=<d>`: also every sequence of `d` losses and ways back after each setup.
    let depth: u32 = std::env::var("WHINCHAT_MODEL_DEPTH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut every = Vec::new();
    for setup in [
        &[Act::PgpOn, Act::Protect, Act::ImportSecret][..],
        &[Act::MlsOn, Act::Session],
    ] {
        for n in 0..LOSSES.len().pow(depth) {
            let mut w = setup.to_vec();
            let mut k = n;
            for _ in 0..depth {
                w.push(LOSSES[k % LOSSES.len()]);
                k /= LOSSES.len();
            }
            every.push(w);
        }
    }
    let mut rng = Rng(0x5eed_1234_abcd_0042);
    let mut found: Vec<(String, Vec<Act>)> = Vec::new();
    let fixed = FOUND.iter().map(|w| w.to_vec()).chain(every);
    for w in fixed.chain((0..walks).map(|_| walk(&mut rng))) {
        if let Err((_, why)) = run(&w)
            && !found.iter().any(|(f, _)| *f == why)
        {
            let short = shrink(w, &why);
            found.push((why, short));
        }
    }
    assert!(
        found.is_empty(),
        "{}",
        found
            .iter()
            .map(|(why, w)| format!("{why}: {w:?}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}
