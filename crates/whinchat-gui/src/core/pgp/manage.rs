//! Key management: the trust level of a contact's key, export, a new key, renewal,
//! revocation, the passphrase-protected backup of a secret key and the check of a
//! verification payload (QR text). The decisions are kept in the sealed key list, on
//! this computer only: nothing here is uploaded and nothing here asks a server.
//!
//! A secret key never reaches a disk unprotected: the backup is the stored key (still
//! locked by its own passphrase) inside an age file under a second passphrase, written
//! like every private file of the program (mode 0600, atomic replace).

use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use whinchat_pgp::Error;
use whinchat_pgp::keyring::Trust;
use whinchat_pgp::keys::MAX_IMPORT_BYTES;
use whinchat_pgp::payload::KeyPayload;
use zeroize::Zeroizing;

use super::keys::{code, notice};
use super::{Notice, Pgp, qr};
use crate::core::{agefile, fsutil};

/// A secret that did not open the key is not an "ask again" here: the dialog stays open.
fn failure(e: &Error) -> Notice {
    match e {
        Error::NeedSecret(..) => notice("wrong-passphrase", "", 0),
        e => notice(code(e), "", 0),
    }
}

fn age_failure(e: agefile::Error) -> Notice {
    notice(
        match e {
            agefile::Error::WrongPassphrase => "wrong-passphrase",
            agefile::Error::WeakPassphrase => "weak-passphrase",
            agefile::Error::TooBig => "too-large",
            agefile::Error::WorkFactor => "work-factor",
            _ => "malformed",
        },
        "",
        0,
    )
}

impl Pgp {
    /// `false` (and the notice) while the feature is off.
    fn usable(&self) -> bool {
        if self.enabled() {
            return true;
        }
        self.set_notice(notice("disabled", "", 0));
        false
    }

    /// The first own key becomes the signing key.
    fn adopt_first_own(&self) {
        let mut g = self.lock();
        if g.file.config.own_key.is_empty()
            && let Some(first) = g.file.ring.own_keys(self.now()).first()
        {
            g.file.config.own_key = first.key.fingerprint.clone();
            Self::persist(&mut g);
        }
    }

    /// Sets what the person decided about a contact's key: `unknown`, `seen`, `verified`
    /// or `blocked`.
    pub fn set_trust_level(&self, fingerprint: &str, level: &str) {
        if let Some(t) = Trust::parse(level) {
            self.with_ring(|r, _| r.set_trust(fingerprint, t));
        }
        self.changed();
    }

    /// The armored public key of a contact or an own key, to copy; empty when unknown.
    pub fn public_key_text(&self, fingerprint: &str) -> String {
        self.lock()
            .file
            .ring
            .export_public(fingerprint)
            .unwrap_or_default()
    }

    /// Writes the public key to a file the person chose.
    pub fn export_public_file(&self, fingerprint: &str, path: &str) {
        let text = self.public_key_text(fingerprint);
        let n = if text.is_empty() || path.is_empty() {
            notice("unknown-own-key", "", 0)
        } else if fsutil::write_private_atomic(Path::new(path), text.as_bytes()).is_ok() {
            notice("exported", "", 1)
        } else {
            notice("write-failed", "", 0)
        };
        self.set_notice(n);
    }

    /// Makes a new key (Curve25519) protected by `passphrase`; `days` 0 never expires.
    pub fn generate_key(&self, user_id: &str, passphrase: &str, days: u32) {
        if !self.usable() {
            return;
        }
        let n = match self.with_ring(|r, now| r.generate_own(user_id, passphrase, days, now)) {
            None => notice("locked", "", 0),
            Some(Ok(_)) => {
                self.adopt_first_own();
                notice("generated", "", 1)
            }
            Some(Err(e)) => failure(&e),
        };
        self.set_notice(n);
    }

    /// Moves the expiry of an own software key; `days` 0 removes it.
    pub fn renew_key(&self, fingerprint: &str, passphrase: &str, days: u32) {
        if !self.usable() {
            return;
        }
        let n = match self.with_ring(|r, now| r.renew_own(fingerprint, passphrase, days, now)) {
            None => notice("locked", "", 0),
            Some(Ok(())) => notice("renewed", "", 1),
            Some(Err(e)) => failure(&e),
        };
        self.set_notice(n);
    }

    /// Revokes an own software key. Nothing can be encrypted to it afterwards.
    pub fn revoke_key(&self, fingerprint: &str, passphrase: &str) {
        if !self.usable() {
            return;
        }
        let n = match self.with_ring(|r, now| r.revoke_own(fingerprint, passphrase, now)) {
            None => notice("locked", "", 0),
            Some(Ok(())) => notice("revoked-own", "", 1),
            Some(Err(e)) => failure(&e),
        };
        self.set_notice(n);
    }

    /// Applies a revocation certificate (pasted text or the bytes of a file).
    pub fn apply_revocation(&self, data: &[u8]) {
        if !self.usable() {
            return;
        }
        let n = match self.with_ring(|r, now| r.apply_revocation(data, now)) {
            None => notice("locked", "", 0),
            Some(Ok(fp)) => {
                let mut n = notice("revocation-applied", "", 1);
                n.fingerprint = fp;
                n
            }
            Some(Err(e)) => failure(&e),
        };
        self.set_notice(n);
    }

    pub fn apply_revocation_file(&self, path: &str) {
        let p = Path::new(path);
        let data = std::fs::metadata(p)
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|_| fsutil::read_bytes_bounded(p, 64 * 1024 + 1));
        match data {
            Some(d) => self.apply_revocation(&d),
            None => self.set_notice(notice("unreadable-file", "", 0)),
        }
    }

    /// Writes the secret key of `fingerprint` to `path` as an age file under `passphrase`
    /// (at least 12 characters). `key_passphrase` is the key's own: the copy in the file is
    /// locked again with it the way GnuPG reads it (`Keyring::export_secret`). It runs in the
    /// background: the key derivations take a second.
    pub fn backup_key(
        self: &Arc<Self>,
        fingerprint: &str,
        path: &str,
        passphrase: &str,
        key_passphrase: &str,
    ) {
        if !self.usable() {
            return;
        }
        let secret = {
            let g = self.lock();
            if g.locked {
                drop(g);
                return self.set_notice(notice("locked", "", 0));
            }
            g.file.ring.stored_secret(fingerprint)
        };
        let secret = match secret {
            Ok(s) => s,
            Err(e) => return self.set_notice(failure(&e)),
        };
        if path.is_empty() {
            return self.set_notice(notice("write-failed", "", 0));
        }
        let (me, path, fp) = (self.clone(), path.to_string(), fingerprint.to_string());
        let pass = Zeroizing::new(passphrase.to_string());
        let key_pass = Zeroizing::new(key_passphrase.to_string());
        self.rt.spawn_blocking(move || {
            // The copy in the file is locked the way GnuPG reads it; the stored key stays.
            let secret = match whinchat_pgp::keyring::Keyring::for_export(&secret, &fp, &key_pass) {
                Ok(s) => s,
                Err(e) => return me.set_notice(failure(&e)),
            };
            let n = match agefile::encrypt(secret.as_bytes(), &pass) {
                Ok(file) => {
                    if fsutil::write_private_atomic(Path::new(&path), &file).is_ok() {
                        notice("backup-written", "", 1)
                    } else {
                        notice("write-failed", "", 0)
                    }
                }
                Err(e) => age_failure(e),
            };
            me.set_notice(n);
        });
    }

    /// What restoring the file at `path` costs, before the passphrase is asked: `0` opens
    /// without a question (also for a file that is no backup: the restore reports it), more is
    /// the MiB of memory its key needs, which the person has to allow, `-1` refuses the file
    /// (more than 1 GiB). Reads the header only.
    pub fn backup_cost(path: &str) -> i64 {
        let p = Path::new(path);
        std::fs::metadata(p)
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|_| fsutil::read_bytes_bounded(p, agefile::MAX_HEADER as u64))
            .and_then(|d| agefile::parse_header(&d).ok())
            .map_or(0, |h| agefile::import_cost(h.log_n))
    }

    /// Reads a backup file made by [`Pgp::backup_key`] (or a plain secret key file under
    /// an age passphrase) and adds the key. `cost_agreed`: the person allowed the memory the
    /// file asks for ([`Pgp::backup_cost`]); without it more than 256 MiB is refused.
    pub fn restore_key(self: &Arc<Self>, path: &str, passphrase: &str, cost_agreed: bool) {
        if !self.usable() {
            return;
        }
        let p = Path::new(path);
        let data = std::fs::metadata(p)
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|_| fsutil::read_bytes_bounded(p, MAX_IMPORT_BYTES as u64));
        let Some(data) = data else {
            return self.set_notice(notice("unreadable-file", "", 0));
        };
        if !agefile::is_age(&data) {
            return self.set_notice(notice("malformed", "", 0));
        }
        let me = self.clone();
        let pass = Zeroizing::new(passphrase.to_string());
        self.rt.spawn_blocking(move || {
            let limit = agefile::import_limit(cost_agreed);
            let n = match agefile::decrypt(&data, &pass, limit, MAX_IMPORT_BYTES) {
                Err(e) => age_failure(e),
                Ok(plain) => match me.with_ring(|r, now| r.import_secret(&plain, now)) {
                    None => notice("locked", "", 0),
                    Some(Ok(_)) => {
                        me.adopt_first_own();
                        notice("restored", "", 1)
                    }
                    Some(Err(e)) => failure(&e),
                },
            };
            me.set_notice(n);
        });
    }

    /// The payload text and the QR code rows of a key, as JSON; empty when the key is unknown.
    pub fn qr_json(&self, fingerprint: &str) -> String {
        let now = self.now();
        let g = self.lock();
        let uid = g
            .file
            .ring
            .contacts(now)
            .into_iter()
            .map(|c| c.key)
            .chain(g.file.ring.own_keys(now).into_iter().map(|o| o.key))
            .find(|k| k.fingerprint == fingerprint)
            .map(|k| k.user_ids.first().cloned().unwrap_or_default());
        drop(g);
        let Some(uid) = uid else {
            return String::new();
        };
        let Ok(payload) = KeyPayload::encode(fingerprint, Some(&uid)) else {
            return String::new();
        };
        let rows = qr::rows(&payload).unwrap_or_default();
        json!({ "payload": payload, "rows": rows }).to_string()
    }

    /// Compares a payload (pasted or read from a file; never from a camera here) with the
    /// key list. The answer is a notice: `payload-match` (a key with this fingerprint is in
    /// the list), `payload-mismatch` (the address is known with another fingerprint:
    /// a warning), `payload-unknown` or `payload-invalid`. Nothing is imported or marked.
    pub fn check_payload(&self, text: &str) {
        let n = match KeyPayload::parse(text) {
            Err(_) => notice("payload-invalid", "", 0),
            Ok(p) => {
                let now = self.now();
                let g = self.lock();
                let contacts = g.file.ring.contacts(now);
                let own = g.file.ring.own_keys(now);
                drop(g);
                let who = p.uid.clone().unwrap_or_else(|| p.fingerprint.clone());
                let mut n = if own.iter().any(|o| o.key.fingerprint == p.fingerprint) {
                    notice("payload-own", who, 0)
                } else if contacts.iter().any(|c| c.key.fingerprint == p.fingerprint) {
                    notice("payload-match", who, 1)
                } else if p
                    .email()
                    .is_some_and(|e| contacts.iter().any(|c| c.key.emails.contains(&e)))
                {
                    notice("payload-mismatch", who, 0)
                } else {
                    notice("payload-unknown", who, 0)
                };
                n.fingerprint = p.fingerprint;
                n
            }
        };
        self.set_notice(n);
    }

    /// Reads a payload from a file (a text file; a picture is not decoded, see the docs).
    pub fn check_payload_file(&self, path: &str) {
        let p = Path::new(path);
        let text = std::fs::metadata(p)
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|_| fsutil::read_bounded(p, 4096));
        match text {
            Some(t) => self.check_payload(&t),
            None => self.set_notice(notice("unreadable-file", "", 0)),
        }
    }
}
