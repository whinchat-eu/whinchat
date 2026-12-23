//! The person's actions on the key list: import, lookups, trust, removal, the answer to a
//! key change, and the settings of the feature.

use std::path::Path;
use std::sync::atomic::Ordering;

use std::sync::Arc;
use whinchat_pgp::Error;
use whinchat_pgp::discovery::{self, Query, ServerBase, ServerKind};
use whinchat_pgp::keyring::{Imported, Resolution, Source, Trust};
use whinchat_pgp::keys::{MAX_IMPORT_BYTES, normalize_fingerprint};

use super::fetch::FetchError;
use super::{FEATURE_KEYSERVER, FEATURE_WKD, Notice, Pgp};

/// A short code for an error, for the translated sentence of the interface.
pub(super) fn code(e: &Error) -> &'static str {
    match e {
        Error::Empty => "empty",
        Error::TooLarge => "too-large",
        Error::TooMany => "too-many",
        Error::Malformed => "malformed",
        Error::UnsupportedSecret => "unsupported-secret",
        Error::NoSecret => "no-secret",
        Error::UnsupportedRecipient(_) => "unsupported-recipient",
        Error::NoRecipients => "no-recipients",
        Error::UnknownRecipient(_) => "unknown-recipient",
        Error::Expired(_) => "expired",
        Error::Revoked(_) => "revoked",
        Error::NoEncryptionKey(_) => "no-encryption-key",
        Error::Blocked(_) => "blocked",
        Error::WeakPassphrase => "weak-passphrase",
        Error::KeyChangePending(_) => "key-change",
        Error::NoSigningKey(_) => "no-signing-key",
        Error::UnknownOwnKey(_) => "unknown-own-key",
        Error::NeedSecret(..) => "locked",
        Error::Token(_) => "token",
        Error::NotText => "not-text",
        Error::Failed => "failed",
    }
}

/// What kind of key a file import brings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportKind {
    /// A contact's public key.
    Public,
    /// An own secret key (a file; it may have a passphrase).
    Secret,
    /// The public part of an own key whose secret part is in the `GnuPG` agent.
    Agent,
}

impl ImportKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "public" => Some(Self::Public),
            "secret" => Some(Self::Secret),
            "agent" => Some(Self::Agent),
            _ => None,
        }
    }
}

pub(super) fn notice(kind: &'static str, detail: impl Into<String>, count: usize) -> Notice {
    Notice {
        kind,
        detail: detail.into(),
        count,
        fingerprint: String::new(),
    }
}

/// The notice for the outcomes of an import: a key change comes first.
fn import_notice(done: &[Imported]) -> Notice {
    let changes: Vec<&Imported> = done
        .iter()
        .filter(|i| matches!(i, Imported::KeyChange { .. }))
        .collect();
    if let Some(Imported::KeyChange { email, .. }) = changes.first() {
        return notice("key-change", email.clone(), changes.len());
    }
    let added = done
        .iter()
        .filter(|i| matches!(i, Imported::Added(_)))
        .count();
    let updated = done
        .iter()
        .filter(|i| matches!(i, Imported::Updated(_)))
        .count();
    if added + updated > 0 {
        notice("imported", String::new(), added + updated)
    } else {
        notice("unchanged", String::new(), done.len())
    }
}

impl Pgp {
    /// Runs `f` on the key list and writes it; `None` while the list is locked or blocked.
    pub(super) fn with_ring<R>(
        &self,
        f: impl FnOnce(&mut whinchat_pgp::keyring::Keyring, std::time::SystemTime) -> R,
    ) -> Option<R> {
        let now = self.now();
        let mut g = self.lock();
        // While the keyring does not answer, a key put in the list in memory is dropped when the
        // stored list is read (or by the panic lock): a secret key made or imported would be lost.
        if g.locked || g.store.is_blocked() {
            return None;
        }
        let r = f(&mut g.file.ring, now);
        Self::persist(&mut g);
        Some(r)
    }

    pub(super) fn set_notice(&self, n: Notice) {
        self.lock().notice = Some(n);
        self.changed();
    }

    /// Imports keys from bytes the person gave (a file or pasted text).
    pub fn import_bytes(&self, data: &[u8], kind: ImportKind, source: Source) {
        if !self.enabled() {
            return self.set_notice(notice("disabled", "", 0));
        }
        let n = match kind {
            ImportKind::Public => self
                .with_ring(|r, now| r.import_public(data, source, now))
                .map(|r| r.map(|done| import_notice(&done))),
            ImportKind::Secret => self
                .with_ring(|r, now| r.import_secret(data, now))
                .map(|r| r.map(|_| notice("own-imported", String::new(), 1))),
            ImportKind::Agent => self
                .with_ring(|r, now| r.import_agent_key(data, now))
                .map(|r| r.map(|_| notice("own-imported", String::new(), 1))),
        };
        let n = match n {
            None => notice("locked", "", 0),
            Some(Ok(n)) => n,
            Some(Err(e)) => notice(code(&e), "", 0),
        };
        // The first own key becomes the signing key.
        if n.kind == "own-imported" {
            let mut g = self.lock();
            if g.file.config.own_key.is_empty()
                && let Some(first) = g.file.ring.own_keys(self.now()).first()
            {
                g.file.config.own_key = first.key.fingerprint.clone();
                Self::persist(&mut g);
            }
        }
        self.set_notice(n);
    }

    /// Imports pasted text (an armored key).
    pub fn import_text(&self, text: &str, kind: ImportKind) {
        if text.len() > MAX_IMPORT_BYTES {
            return self.set_notice(notice("too-large", "", 0));
        }
        self.import_bytes(text.as_bytes(), kind, Source::Manual);
    }

    /// Imports from a file. Only a regular file of at most 1 MiB is read (never a pipe or
    /// a device).
    pub fn import_file(&self, path: &str, kind: ImportKind) {
        let p = Path::new(path);
        let data = std::fs::metadata(p)
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|_| crate::core::fsutil::read_bytes_bounded(p, MAX_IMPORT_BYTES as u64));
        match data {
            Some(d) => self.import_bytes(&d, kind, Source::File),
            None => self.set_notice(notice("unreadable-file", "", 0)),
        }
    }

    pub fn set_trust(&self, fingerprint: &str, verified: bool) {
        // The switch only moves between "verified" and "not verified": switching it off
        // leaves "seen" and "blocked" as they are.
        self.with_ring(|r, _| match (verified, r.trust_of(fingerprint)) {
            (true, _) => r.set_trust(fingerprint, Trust::Verified),
            (false, Some(Trust::Verified)) => r.set_trust(fingerprint, Trust::Unknown),
            _ => false,
        });
        self.changed();
    }

    pub fn remove_contact(&self, fingerprint: &str) {
        let fp = fingerprint.to_string();
        let mut g = self.lock();
        if g.locked {
            return;
        }
        g.file.ring.remove_contact(&fp);
        for c in g.file.conv.values_mut() {
            c.recipients.retain(|r| *r != fp);
        }
        Self::persist(&mut g);
        drop(g);
        self.changed();
    }

    pub fn remove_own(&self, fingerprint: &str) {
        let mut g = self.lock();
        if g.locked {
            return;
        }
        g.file.ring.remove_own(fingerprint);
        g.secrets.remove(fingerprint);
        if g.file.config.own_key == fingerprint {
            let first = g.file.ring.own_keys(self.now());
            g.file.config.own_key = first
                .first()
                .map_or_else(String::new, |k| k.key.fingerprint.clone());
        }
        Self::persist(&mut g);
        drop(g);
        self.changed();
    }

    pub fn set_own_key(&self, fingerprint: &str) {
        let mut g = self.lock();
        if g.locked {
            return;
        }
        let known = g
            .file
            .ring
            .own_keys(self.now())
            .iter()
            .any(|k| k.key.fingerprint == fingerprint);
        if known {
            g.file.config.own_key = fingerprint.to_string();
            Self::persist(&mut g);
        }
        drop(g);
        self.changed();
    }

    /// The answer to a waiting key change (`how`: `reject`, `replace` or `keep-both`).
    pub fn resolve(&self, new_fingerprint: &str, how: &str) {
        let how = match how {
            "reject" => Resolution::Reject,
            "replace" => Resolution::Replace,
            "keep-both" => Resolution::KeepBoth,
            _ => return,
        };
        let new_fp = new_fingerprint.to_string();
        let mut g = self.lock();
        if g.locked {
            return;
        }
        let now = self.now();
        if let Ok(removed) = g.file.ring.resolve(&new_fp, how, now) {
            // Conversations that chose a replaced key now choose the new one.
            for c in g.file.conv.values_mut() {
                let mut changed = false;
                for r in &mut c.recipients {
                    if removed.contains(r) {
                        r.clone_from(&new_fp);
                        changed = true;
                    }
                }
                if changed {
                    {
                        let mut seen = std::collections::HashSet::new();
                        c.recipients.retain(|r| seen.insert(r.clone()));
                    }
                }
            }
            Self::persist(&mut g);
        }
        drop(g);
        self.changed();
    }

    /// Chooses the keys of a conversation and whether it is encrypted.
    pub fn set_conv(&self, conv: &str, enabled: bool, recipients: &[String], sign: Option<bool>) {
        let mut g = self.lock();
        // While the keyring does not answer, the list in memory is dropped when the stored one
        // is read: a conversation set to OpenPGP in it would then send in the clear.
        if g.locked
            || g.store.is_blocked()
            || !self.enabled()
            || conv.is_empty()
            || conv.len() > 512
        {
            return;
        }
        if !g.file.conv.contains_key(conv) && g.file.conv.len() >= super::store::MAX_CONVERSATIONS {
            return;
        }
        let mut list: Vec<String> = Vec::new();
        for r in recipients.iter().take(32) {
            if let Some(fp) = normalize_fingerprint(r)
                && !list.contains(&fp)
            {
                list.push(fp);
            }
        }
        let entry = g.file.conv.entry(conv.to_string()).or_default();
        entry.enabled = enabled;
        entry.recipients = list;
        entry.sign = sign;
        if !enabled && entry.recipients.is_empty() {
            g.file.conv.remove(conv);
        }
        Self::persist(&mut g);
        drop(g);
        self.changed();
    }

    pub fn set_sign_default(&self, on: bool) {
        self.config(|c| c.sign = on);
    }

    pub fn set_agent_loopback(&self, on: bool) {
        self.config(|c| c.agent_loopback = on);
    }

    pub fn set_wkd_enabled(&self, on: bool) {
        self.config(|c| c.wkd_enabled = on);
    }

    /// The key server: `kind` is `vks` or `hkp`; the address must pass the checks of the
    /// library (https, or plain http for this computer). Nothing is asked here.
    pub fn set_keyserver(&self, enabled: bool, url: &str, kind: &str) {
        if let (Ok(_), Some(_)) = (ServerBase::parse(url), ServerKind::parse(kind)) {
            let (url, kind) = (url.trim().to_string(), kind.to_string());
            self.config(move |c| {
                c.keyserver_enabled = enabled;
                c.keyserver_url = url;
                c.keyserver_kind = kind;
            });
        } else {
            self.set_notice(notice("bad-server", "", 0));
        }
    }

    /// The data sheet switch of the key server only.
    pub fn set_keyserver_enabled(&self, on: bool) {
        self.config(|c| c.keyserver_enabled = on);
    }

    /// Handles the data sheet switches of this module; `false` for another feature.
    pub fn set_feature(&self, feature: &str, on: bool) -> bool {
        match feature {
            FEATURE_WKD => self.set_wkd_enabled(on),
            FEATURE_KEYSERVER => self.set_keyserver_enabled(on),
            _ => return false,
        }
        true
    }

    fn config(&self, f: impl FnOnce(&mut super::Config)) {
        {
            let mut g = self.lock();
            if g.locked {
                return;
            }
            f(&mut g.file.config);
            Self::persist(&mut g);
        }
        self.changed();
    }

    // ---- lookups, only on the person's request ----

    /// The policy hook: `true` refuses every lookup on the network.
    pub fn set_network_forbidden(&self, forbidden: bool) {
        self.net_forbidden.store(forbidden, Ordering::Relaxed);
    }

    /// Asks the Web Key Directory of the address' domain for its key.
    pub fn fetch_wkd(self: &Arc<Self>, address: &str) {
        if self.net_forbidden.load(Ordering::Relaxed) {
            return self.set_notice(notice("policy", "", 0));
        }
        let (cfg_ok, busy) = {
            let g = self.lock();
            (
                self.enabled() && g.file.config.wkd_enabled && !g.locked,
                g.busy,
            )
        };
        if !cfg_ok {
            return self.set_notice(notice("disabled", "", 0));
        }
        if busy {
            return;
        }
        let urls = match discovery::wkd_urls(address.trim()) {
            Ok(u) => u,
            Err(e) => return self.set_notice(notice(code(&e), "", 0)),
        };
        let address = address.trim().to_string();
        self.begin_lookup();
        let me = self.clone();
        self.rt.spawn(async move {
            let mut result = notice("not-found", "", 0);
            let mut failed = false;
            for (url, host) in [
                (urls.advanced.clone(), urls.hosts[0].clone()),
                (urls.direct.clone(), urls.hosts[1].clone()),
            ] {
                match me.wiring.fetcher.get(url.clone()).await {
                    Ok(body) => {
                        me.record(&host, FEATURE_WKD, url.len() as u64, body.len() as u64);
                        match discovery::accept_wkd(&body, &address, me.now()) {
                            Ok(certs) => {
                                result = me.import_found(&certs, Source::Wkd);
                                break;
                            }
                            Err(e) => result = notice(code(&e), "", 0),
                        }
                    }
                    Err(FetchError::NotFound) => {
                        me.record(&host, FEATURE_WKD, url.len() as u64, 0);
                    }
                    Err(FetchError::Failed) => {
                        me.record(&host, FEATURE_WKD, url.len() as u64, 0);
                        failed = true;
                    }
                }
            }
            if result.kind == "not-found" && failed {
                result = notice("fetch-failed", "", 0);
            }
            me.end_lookup(result);
        });
    }

    /// Asks the configured key server for a fingerprint or an address.
    pub fn fetch_keyserver(self: &Arc<Self>, query: &str) {
        if self.net_forbidden.load(Ordering::Relaxed) {
            return self.set_notice(notice("policy", "", 0));
        }
        let (url, host, enabled, busy) = {
            let g = self.lock();
            let c = &g.file.config;
            let base = ServerBase::parse(&c.keyserver_url);
            let kind = ServerKind::parse(&c.keyserver_kind);
            let q = Query::parse(query.trim());
            let url = match (&base, kind, &q) {
                (Ok(b), Some(k), Ok(q)) => Some(discovery::keyserver_url(b, k, q)),
                _ => None,
            };
            (
                url,
                base.map_or_else(|_| String::new(), |b| b.host().to_string()),
                self.enabled() && c.keyserver_enabled && !g.locked,
                g.busy,
            )
        };
        if !enabled {
            return self.set_notice(notice("disabled", "", 0));
        }
        let (Some(url), Ok(q)) = (url, Query::parse(query.trim())) else {
            return self.set_notice(notice("malformed", "", 0));
        };
        if busy {
            return;
        }
        self.begin_lookup();
        let me = self.clone();
        self.rt.spawn(async move {
            let result = match me.wiring.fetcher.get(url.clone()).await {
                Ok(body) => {
                    me.record(
                        &host,
                        FEATURE_KEYSERVER,
                        url.len() as u64,
                        body.len() as u64,
                    );
                    match discovery::accept_keyserver(&body, &q, me.now()) {
                        Ok(certs) => me.import_found(&certs, Source::Keyserver),
                        Err(e) => notice(code(&e), "", 0),
                    }
                }
                Err(FetchError::NotFound) => {
                    me.record(&host, FEATURE_KEYSERVER, url.len() as u64, 0);
                    notice("not-found", "", 0)
                }
                Err(FetchError::Failed) => {
                    me.record(&host, FEATURE_KEYSERVER, url.len() as u64, 0);
                    notice("fetch-failed", "", 0)
                }
            };
            me.end_lookup(result);
        });
    }

    fn begin_lookup(&self) {
        let mut g = self.lock();
        g.busy = true;
        g.notice = None;
        drop(g);
        self.changed();
    }

    fn end_lookup(&self, n: Notice) {
        let mut g = self.lock();
        g.busy = false;
        g.notice = Some(n);
        drop(g);
        self.changed();
    }

    /// Stores keys a lookup returned, as public keys (secret parts were dropped before).
    fn import_found(&self, certs: &[whinchat_pgp::Cert], source: Source) -> Notice {
        match self.with_ring(|ring, now| ring.import_certs(certs, source, now)) {
            Some(Ok(done)) => import_notice(&done),
            Some(Err(e)) => notice(code(&e), "", 0),
            None => notice("locked", "", 0),
        }
    }
}
