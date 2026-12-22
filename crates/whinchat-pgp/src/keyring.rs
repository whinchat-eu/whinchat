//! The key list: the public keys of the people one writes to (with the
//! fingerprint pinned), the own keys, and key changes that wait for the
//! person. A pure data model with no files and no clock of its own: the
//! interface seals [`Keyring::to_bytes`] on disk.
//!
//! Key changes: a key whose address matches a stored contact but whose
//! fingerprint differs is never stored silently. It becomes a [`Pending`]
//! change, and while one waits for an address, encryption to that contact is
//! refused ([`Error::KeyChangePending`]). Only [`Keyring::resolve`] with the
//! person's decision changes the stored keys.

use std::time::SystemTime;

use sequoia_openpgp::Cert;
use sequoia_openpgp::packet::key::SecretKeyMaterial;
use sequoia_openpgp::parse::Parse;
use sequoia_openpgp::policy::{Policy as _, S2KContext};
use sequoia_openpgp::serialize::SerializeInto;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::keys::{
    self, KeyInfo, KeyState, emails, fp_hex, ms, parse_certs, secret_algorithm_allowed,
};
use crate::policy::policy;
use crate::{Error, SecretKind};

mod mgmt;

/// The most contacts, own keys and waiting changes kept.
pub const MAX_CONTACTS: usize = 2000;
pub const MAX_OWN: usize = 16;
pub const MAX_PENDING: usize = 32;
/// The largest serialized key list read back.
pub const MAX_STORED_BYTES: usize = 64 * 1024 * 1024;

/// What the person decided about a contact's key. Kept on this computer only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Trust {
    /// Never looked at (older lists called this `unverified`).
    #[default]
    #[serde(alias = "unverified")]
    Unknown,
    /// The person saw the key and its fingerprint but did not compare it with the owner.
    Seen,
    /// The person compared the fingerprint with the owner ("I checked this fingerprint").
    Verified,
    /// Never used: no encryption to it, no signature of it counts as checked.
    Blocked,
}

impl Trust {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "unknown" => Some(Self::Unknown),
            "seen" => Some(Self::Seen),
            "verified" => Some(Self::Verified),
            "blocked" => Some(Self::Blocked),
            _ => None,
        }
    }
}

/// Where a key came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// A key file the person chose.
    #[default]
    File,
    Wkd,
    Keyserver,
    /// A key that came as an attachment of a message.
    Received,
    /// Pasted or typed by the person.
    Manual,
}

/// How an own key does its secret operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OwnKind {
    /// The secret key is in the key list (as imported, still protected by its passphrase).
    Software,
    /// The secret key is in the GnuPG agent (a file, a smartcard or a YubiKey); only the public key is here.
    Agent,
}

#[derive(Serialize, Deserialize, Clone)]
struct Contact {
    cert: Zeroizing<String>,
    #[serde(default)]
    trust: Trust,
    #[serde(default)]
    source: Source,
    #[serde(default)]
    added_ms: i64,
}

#[derive(Serialize, Deserialize, Clone)]
struct Own {
    /// Armored. The secret key material is in it for `Software`.
    cert: Zeroizing<String>,
    kind: OwnKind,
    #[serde(default)]
    added_ms: i64,
}

/// A key that appeared for an address that already has a different key.
#[derive(Serialize, Deserialize, Clone)]
struct PendingRec {
    email: String,
    new_cert: Zeroizing<String>,
    #[serde(default)]
    source: Source,
    #[serde(default)]
    since_ms: i64,
}

/// The key list.
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Keyring {
    v: u32,
    contacts: Vec<Contact>,
    own: Vec<Own>,
    pending: Vec<PendingRec>,
}

/// What an import did with one key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Imported {
    Added(String),
    /// Same fingerprint: new signatures, subkeys, expiry or a revocation were merged in.
    Updated(String),
    Unchanged(String),
    /// A key for an address that has another key: stored as waiting, nothing is used.
    KeyChange {
        email: String,
        old: Vec<String>,
        new: String,
    },
}

/// The person's decision on a waiting key change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// Drop the new key; the old one stays.
    Reject,
    /// The new key replaces the old one(s) of that address (the new one starts unverified).
    Replace,
    /// Keep both; the new one starts unverified.
    KeepBoth,
}

/// A waiting key change, for the dialog: both fingerprints side by side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PendingView {
    pub email: String,
    /// The pinned keys of that address.
    pub old: Vec<KeyInfo>,
    pub new: KeyInfo,
    pub since_ms: i64,
}

/// A contact for the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContactView {
    #[serde(flatten)]
    pub key: KeyInfo,
    pub trust: Trust,
    pub source: Source,
    pub added_ms: i64,
    /// A key change waits for one of its addresses.
    pub change_pending: bool,
}

/// An own key for the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OwnView {
    #[serde(flatten)]
    pub key: KeyInfo,
    pub kind: OwnKind,
    /// The secret key needs a passphrase before it can be used.
    pub locked: bool,
    pub added_ms: i64,
}

fn armor_public(cert: &Cert) -> Result<Zeroizing<String>, Error> {
    let stripped = cert.clone().strip_secret_key_material();
    let bytes = stripped.armored().to_vec().map_err(|_| Error::Failed)?;
    String::from_utf8(bytes)
        .map(Zeroizing::new)
        .map_err(|_| Error::Failed)
}

fn armor_secret(cert: &Cert) -> Result<Zeroizing<String>, Error> {
    let bytes = Zeroizing::new(
        cert.as_tsk()
            .armored()
            .to_vec()
            .map_err(|_| Error::Failed)?,
    );
    String::from_utf8(bytes.to_vec())
        .map(Zeroizing::new)
        .map_err(|_| Error::Failed)
}

fn read_cert(s: &str) -> Option<Cert> {
    Cert::from_bytes(s.as_bytes()).ok()
}

impl Keyring {
    pub fn new() -> Self {
        Self {
            v: 1,
            ..Self::default()
        }
    }

    /// The key list as bytes (JSON). The buffer is wiped when dropped.
    pub fn to_bytes(&self) -> Result<Zeroizing<Vec<u8>>, Error> {
        serde_json::to_vec(self)
            .map(Zeroizing::new)
            .map_err(|_| Error::Failed)
    }

    /// The opposite of [`Keyring::to_bytes`]; anything that does not read, or
    /// is over a limit, is an error (the caller keeps its list).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_STORED_BYTES {
            return Err(Error::TooLarge);
        }
        let k: Self = serde_json::from_slice(bytes).map_err(|_| Error::Malformed)?;
        if k.v != 1 {
            return Err(Error::Malformed);
        }
        if k.contacts.len() > MAX_CONTACTS || k.own.len() > MAX_OWN || k.pending.len() > MAX_PENDING
        {
            return Err(Error::TooMany);
        }
        Ok(k)
    }

    // ---- contacts ----

    fn contact_certs(&self) -> impl Iterator<Item = (usize, Cert)> + '_ {
        self.contacts
            .iter()
            .enumerate()
            .filter_map(|(i, c)| read_cert(&c.cert).map(|cert| (i, cert)))
    }

    /// Imports public keys (armored or binary). Secret key material in the
    /// data is dropped. See [`Imported`] for the outcomes.
    pub fn import_public(
        &mut self,
        data: &[u8],
        source: Source,
        now: SystemTime,
    ) -> Result<Vec<Imported>, Error> {
        let certs = parse_certs(data)?;
        let mut out = Vec::new();
        for cert in certs {
            out.push(self.import_one(cert, source, now)?);
        }
        Ok(out)
    }

    /// Imports keys a lookup returned (their secret parts are dropped).
    pub fn import_certs(
        &mut self,
        certs: &[Cert],
        source: Source,
        now: SystemTime,
    ) -> Result<Vec<Imported>, Error> {
        certs
            .iter()
            .map(|c| self.import_one(c.clone(), source, now))
            .collect()
    }

    fn import_one(
        &mut self,
        cert: Cert,
        source: Source,
        now: SystemTime,
    ) -> Result<Imported, Error> {
        let cert = cert.strip_secret_key_material();
        let fp = fp_hex(&cert.fingerprint());
        // The key must have a valid self-signature under the policy: a key
        // that merely looks like one is not stored.
        if cert.with_policy(&policy(), now).is_err()
            && keys::state_of(&cert, now) == KeyState::Invalid
        {
            return Err(Error::Malformed);
        }
        // Known fingerprint: merge.
        let known = self
            .contact_certs()
            .find(|(_, c)| fp_hex(&c.fingerprint()) == fp);
        if let Some((i, old)) = known {
            let merged = old
                .clone()
                .merge_public(cert)
                .map_err(|_| Error::Malformed)?;
            let text = armor_public(&merged)?;
            if text.as_str() == self.contacts[i].cert.as_str() {
                return Ok(Imported::Unchanged(fp));
            }
            // A key that gains an address that another contact's key is pinned to is a key
            // change as well: it waits for the person, the stored key stays as it was.
            let had = emails(&old, now);
            for email in emails(&merged, now)
                .into_iter()
                .filter(|e| !had.contains(e))
            {
                let others: Vec<String> = self
                    .contact_certs()
                    .filter(|(j, c)| *j != i && emails(c, now).contains(&email))
                    .map(|(_, c)| fp_hex(&c.fingerprint()))
                    .collect();
                if others.is_empty() {
                    continue;
                }
                let waiting = self.pending.iter().any(|p| {
                    p.email == email
                        && read_cert(&p.new_cert).is_some_and(|c| fp_hex(&c.fingerprint()) == fp)
                });
                if !waiting {
                    if self.pending.len() >= MAX_PENDING {
                        return Err(Error::TooMany);
                    }
                    self.pending.push(PendingRec {
                        email: email.clone(),
                        new_cert: text,
                        source,
                        since_ms: ms(now),
                    });
                }
                return Ok(Imported::KeyChange {
                    email,
                    old: others,
                    new: fp,
                });
            }
            self.contacts[i].cert = text;
            // A revocation or new expiry is a change of state, not of identity.
            return Ok(Imported::Updated(fp));
        }
        // A different fingerprint for a known address: wait for the person.
        let new_emails = emails(&cert, now);
        let mut clash: Option<(String, Vec<String>)> = None;
        for email in &new_emails {
            let old: Vec<String> = self
                .contact_certs()
                .filter(|(_, c)| emails(c, now).contains(email))
                .map(|(_, c)| fp_hex(&c.fingerprint()))
                .collect();
            if !old.is_empty() {
                clash = Some((email.clone(), old));
                break;
            }
        }
        if let Some((email, old)) = clash {
            if self
                .pending
                .iter()
                .any(|p| read_cert(&p.new_cert).is_some_and(|c| fp_hex(&c.fingerprint()) == fp))
            {
                return Ok(Imported::KeyChange {
                    email,
                    old,
                    new: fp,
                });
            }
            if self.pending.len() >= MAX_PENDING {
                return Err(Error::TooMany);
            }
            self.pending.push(PendingRec {
                email: email.clone(),
                new_cert: armor_public(&cert)?,
                source,
                since_ms: ms(now),
            });
            return Ok(Imported::KeyChange {
                email,
                old,
                new: fp,
            });
        }
        if self.contacts.len() >= MAX_CONTACTS {
            return Err(Error::TooMany);
        }
        self.contacts.push(Contact {
            cert: armor_public(&cert)?,
            trust: Trust::Unknown,
            source,
            added_ms: ms(now),
        });
        Ok(Imported::Added(fp))
    }

    /// The waiting key changes.
    pub fn pending(&self, now: SystemTime) -> Vec<PendingView> {
        self.pending
            .iter()
            .filter_map(|p| {
                let new = read_cert(&p.new_cert)?;
                let old = self
                    .contact_certs()
                    .filter(|(_, c)| emails(c, now).contains(&p.email))
                    .map(|(_, c)| keys::info(&c, now))
                    .collect();
                Some(PendingView {
                    email: p.email.clone(),
                    old,
                    new: keys::info(&new, now),
                    since_ms: p.since_ms,
                })
            })
            .collect()
    }

    /// Settles the waiting change whose new key has fingerprint `new_fp`.
    /// Returns the fingerprints that were removed (for `Replace`), so the
    /// interface can move conversations that used them.
    pub fn resolve(
        &mut self,
        new_fp: &str,
        how: Resolution,
        now: SystemTime,
    ) -> Result<Vec<String>, Error> {
        let at = self
            .pending
            .iter()
            .position(|p| {
                read_cert(&p.new_cert).is_some_and(|c| fp_hex(&c.fingerprint()) == new_fp)
            })
            .ok_or(Error::UnknownRecipient(new_fp.into()))?;
        let rec = self.pending.remove(at);
        if how == Resolution::Reject {
            return Ok(Vec::new());
        }
        let cert = read_cert(&rec.new_cert).ok_or(Error::Malformed)?;
        let mut removed = Vec::new();
        if how == Resolution::Replace {
            let doomed: Vec<String> = self
                .contact_certs()
                .filter(|(_, c)| emails(c, now).contains(&rec.email))
                .map(|(_, c)| fp_hex(&c.fingerprint()))
                .collect();
            for fp in &doomed {
                self.remove_contact(fp);
            }
            removed = doomed;
        }
        // A known key that gained the address: its stored key is updated and keeps its level.
        let fp = fp_hex(&cert.fingerprint());
        let known = self
            .contact_certs()
            .find(|(_, c)| fp_hex(&c.fingerprint()) == fp)
            .map(|(i, _)| i);
        if let Some(i) = known {
            self.contacts[i].cert = armor_public(&cert)?;
            return Ok(removed);
        }
        if self.contacts.len() >= MAX_CONTACTS {
            return Err(Error::TooMany);
        }
        self.contacts.push(Contact {
            cert: armor_public(&cert)?,
            trust: Trust::Unknown,
            source: rec.source,
            added_ms: ms(now),
        });
        Ok(removed)
    }

    pub fn set_trust(&mut self, fp: &str, trust: Trust) -> bool {
        let Some(i) = self
            .contact_certs()
            .find(|(_, c)| fp_hex(&c.fingerprint()) == fp)
            .map(|(i, _)| i)
        else {
            return false;
        };
        self.contacts[i].trust = trust;
        true
    }

    pub fn remove_contact(&mut self, fp: &str) -> bool {
        let Some(i) = self
            .contact_certs()
            .find(|(_, c)| fp_hex(&c.fingerprint()) == fp)
            .map(|(i, _)| i)
        else {
            return false;
        };
        self.contacts.remove(i);
        true
    }

    pub fn contacts(&self, now: SystemTime) -> Vec<ContactView> {
        let waiting: Vec<&str> = self.pending.iter().map(|p| p.email.as_str()).collect();
        self.contact_certs()
            .map(|(i, c)| {
                let key = keys::info(&c, now);
                let change_pending = key.emails.iter().any(|e| waiting.contains(&e.as_str()));
                ContactView {
                    key,
                    trust: self.contacts[i].trust,
                    source: self.contacts[i].source,
                    added_ms: self.contacts[i].added_ms,
                    change_pending,
                }
            })
            .collect()
    }

    pub fn contact(&self, fp: &str) -> Option<Cert> {
        self.contact_certs()
            .map(|(_, c)| c)
            .find(|c| fp_hex(&c.fingerprint()) == fp)
    }

    /// The public keys to encrypt to, for the fingerprints chosen. Refuses a
    /// key that is expired, revoked, cannot encrypt, or whose address has a
    /// key change waiting.
    pub fn recipients(&self, fps: &[String], now: SystemTime) -> Result<Vec<Cert>, Error> {
        if fps.is_empty() {
            return Err(Error::NoRecipients);
        }
        let mut out = Vec::new();
        for fp in fps {
            let cert = self
                .contact(fp)
                .ok_or_else(|| Error::UnknownRecipient(fp.clone()))?;
            self.check_encryptable(&cert, fp, now)?;
            out.push(cert);
        }
        Ok(out)
    }

    fn check_encryptable(&self, cert: &Cert, fp: &str, now: SystemTime) -> Result<(), Error> {
        let em = emails(cert, now);
        if let Some(p) = self.pending.iter().find(|p| em.contains(&p.email)) {
            return Err(Error::KeyChangePending(p.email.clone()));
        }
        if self.trust_of(fp) == Some(Trust::Blocked) {
            return Err(Error::Blocked(fp.into()));
        }
        let info = keys::info(cert, now);
        match info.state {
            KeyState::Revoked => Err(Error::Revoked(fp.into())),
            KeyState::Expired => Err(Error::Expired(fp.into())),
            KeyState::Invalid => Err(Error::NoEncryptionKey(fp.into())),
            KeyState::Valid if info.can_encrypt => Ok(()),
            KeyState::Valid => Err(Error::NoEncryptionKey(fp.into())),
        }
    }

    // ---- own keys ----

    /// Imports a secret key from a file. It stays protected by the passphrase
    /// it has. Only Curve25519 keys are used by this program; others are
    /// refused here (use the GnuPG agent for those).
    pub fn import_secret(&mut self, data: &[u8], now: SystemTime) -> Result<String, Error> {
        let mut certs = parse_certs(data)?;
        if certs.len() != 1 {
            return Err(Error::TooMany);
        }
        let cert = certs.remove(0);
        if !cert.is_tsk() {
            return Err(Error::NoSecret);
        }
        let p = policy();
        for k in cert.keys().secret() {
            if !secret_algorithm_allowed(k.key().parts_as_public().role_as_unspecified()) {
                return Err(Error::UnsupportedSecret);
            }
            // A key whose passphrase derivation asks for more than the policy allows (Argon2
            // beyond 256 MiB) could never be unlocked here: refused now, not at every use.
            if let SecretKeyMaterial::Encrypted(e) = k.key().secret()
                && p.s2k(e.s2k(), S2KContext::Key).is_err()
            {
                return Err(Error::UnsupportedSecret);
            }
        }
        let fp = fp_hex(&cert.fingerprint());
        if self.own.len() >= MAX_OWN && !self.own.iter().any(|o| own_fp(o) == fp) {
            return Err(Error::TooMany);
        }
        // A key the list already holds is merged, not replaced: an older backup must not undo
        // a revocation or a later expiry date the list knows of. The secret parts of the
        // stored key win (Sequoia prefers those of the argument): a backup, exported with the
        // older protection for other programs, does not replace the Argon2 lock.
        let cert = match self
            .own
            .iter()
            .find(|o| o.kind == OwnKind::Software && own_fp(o) == fp)
            .and_then(|o| read_cert(&o.cert))
        {
            Some(old) => cert
                .merge_public_and_secret(old)
                .map_err(|_| Error::Malformed)?,
            None => cert,
        };
        let text = armor_secret(&cert)?;
        let rec = Own {
            cert: text,
            kind: OwnKind::Software,
            added_ms: ms(now),
        };
        match self.own.iter().position(|o| own_fp(o) == fp) {
            Some(i) => self.own[i] = rec,
            None => self.own.push(rec),
        }
        Ok(fp)
    }

    /// Registers a key whose secret part lives in the GnuPG agent. Only the
    /// public key is kept.
    pub fn import_agent_key(&mut self, data: &[u8], now: SystemTime) -> Result<String, Error> {
        let mut certs = parse_certs(data)?;
        if certs.len() != 1 {
            return Err(Error::TooMany);
        }
        let cert = certs.remove(0);
        let fp = fp_hex(&cert.fingerprint());
        if self.own.len() >= MAX_OWN && !self.own.iter().any(|o| own_fp(o) == fp) {
            return Err(Error::TooMany);
        }
        let rec = Own {
            cert: armor_public(&cert)?,
            kind: OwnKind::Agent,
            added_ms: ms(now),
        };
        match self.own.iter().position(|o| own_fp(o) == fp) {
            Some(i) => self.own[i] = rec,
            None => self.own.push(rec),
        }
        Ok(fp)
    }

    pub fn remove_own(&mut self, fp: &str) -> bool {
        let before = self.own.len();
        self.own.retain(|o| own_fp(o) != fp);
        self.own.len() != before
    }

    /// Removes every secret key (software keys), keeps the public keys: for
    /// the panic lock and for "forget secret keys". Returns how many went.
    pub fn drop_secret_keys(&mut self) -> usize {
        let n = self
            .own
            .iter()
            .filter(|o| o.kind == OwnKind::Software)
            .count();
        self.own.retain(|o| o.kind != OwnKind::Software);
        n
    }

    pub fn own_keys(&self, now: SystemTime) -> Vec<OwnView> {
        self.own
            .iter()
            .filter_map(|o| {
                let cert = read_cert(&o.cert)?;
                let locked = o.kind == OwnKind::Software
                    && cert
                        .keys()
                        .secret()
                        .next()
                        .is_some_and(|k| !k.key().has_unencrypted_secret());
                Some(OwnView {
                    key: keys::info(&cert, now),
                    kind: o.kind,
                    locked,
                    added_ms: o.added_ms,
                })
            })
            .collect()
    }

    /// The own keys with their kind, as parsed certificates (secret material
    /// included for software keys). For the engine.
    pub(crate) fn own_certs(&self) -> Vec<(OwnKind, Cert)> {
        self.own
            .iter()
            .filter_map(|o| read_cert(&o.cert).map(|c| (o.kind, c)))
            .collect()
    }

    /// An own key by fingerprint.
    pub(crate) fn own_cert(&self, fp: &str) -> Option<(OwnKind, Cert)> {
        self.own_certs()
            .into_iter()
            .find(|(_, c)| fp_hex(&c.fingerprint()) == fp)
    }

    /// The public key of an own key, for "encrypt to myself".
    pub fn own_public(&self, fp: &str, now: SystemTime) -> Result<Cert, Error> {
        let (_, cert) = self
            .own_cert(fp)
            .ok_or_else(|| Error::UnknownOwnKey(fp.into()))?;
        let cert = cert.strip_secret_key_material();
        let info = keys::info(&cert, now);
        match info.state {
            KeyState::Revoked => Err(Error::Revoked(fp.into())),
            KeyState::Expired => Err(Error::Expired(fp.into())),
            KeyState::Invalid => Err(Error::NoEncryptionKey(fp.into())),
            KeyState::Valid if info.can_encrypt => Ok(cert),
            KeyState::Valid => Err(Error::NoEncryptionKey(fp.into())),
        }
    }

    /// Every public key known (contacts and own), for signature lookup.
    pub(crate) fn all_public(&self) -> Vec<Cert> {
        let mut v: Vec<Cert> = self.contact_certs().map(|(_, c)| c).collect();
        v.extend(
            self.own_certs()
                .into_iter()
                .map(|(_, c)| c.strip_secret_key_material()),
        );
        v
    }

    /// Whether the key `fp` was seen as a contact with this trust.
    pub fn trust_of(&self, fp: &str) -> Option<Trust> {
        self.contact_certs()
            .find(|(_, c)| fp_hex(&c.fingerprint()) == fp)
            .map(|(i, _)| self.contacts[i].trust)
    }

    /// Wipes secret material from memory before the list is dropped.
    pub fn wipe(&mut self) {
        for o in &mut self.own {
            o.cert.zeroize();
        }
    }
}

fn own_fp(o: &Own) -> String {
    read_cert(&o.cert).map_or_default(|c| fp_hex(&c.fingerprint()))
}

impl SecretKind {
    /// What the interface asks for, by kind.
    pub fn name(self) -> &'static str {
        match self {
            Self::Passphrase => "passphrase",
            Self::Pin => "pin",
        }
    }
}
