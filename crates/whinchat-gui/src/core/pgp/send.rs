//! Encrypting an outgoing message, before it reaches the backend.
//!
//! A message of a conversation that has encryption on is never sent in the clear: when
//! anything fails here, the send fails and the text stays in the composer. The own key
//! is added as a recipient, so the person can read the message later, and (unless the
//! person switched it off) signs it.

use std::sync::Arc;

use whinchat_pgp::Error;
use whinchat_pgp::engine::{self, Env, Secrets, Signature};
use whinchat_pgp::keyring::OwnKind;
use zeroize::Zeroizing;

use std::sync::atomic::Ordering;

use super::keys::code;
use super::{Entry, Pgp, Prompt, Snapshot, hash_of};

/// What a send in a conversation does about encryption.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    Plain,
    Encrypt,
    /// Nothing is sent, for this reason: it cannot be told whether the text may go in the
    /// clear, or the conversation is set to OpenPGP while the feature is off.
    Refuse(SendError),
}

/// Why a message was not encrypted. Each has a translated sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendError {
    /// The feature is off or the conversation does not use it.
    Disabled,
    NoOwnKey,
    NoRecipients,
    /// A new key for a recipient's address waits for the person's decision.
    KeyChange,
    Expired,
    Revoked,
    /// A chosen key is blocked by the person.
    Blocked,
    UnknownRecipient,
    NoEncryptionKey,
    /// The own key needs a passphrase or PIN first.
    Locked,
    TooLarge,
    Token,
    Failed,
    /// The key list is locked (panic lock).
    Unavailable,
    /// The key list is gone, does not open, is an older copy, or the keyring does not answer: the
    /// person puts back a copy or starts with an empty list (settings page).
    Lost,
}

impl SendError {
    /// The key of the translated error text (`core.ftl`).
    pub fn key(self) -> &'static str {
        match self {
            Self::Disabled => "error-pgp-disabled",
            Self::NoOwnKey => "error-pgp-no-own-key",
            Self::NoRecipients => "error-pgp-no-recipients",
            Self::KeyChange => "error-pgp-key-change",
            Self::Expired => "error-pgp-expired",
            Self::Revoked => "error-pgp-revoked",
            Self::Blocked => "error-pgp-blocked",
            Self::UnknownRecipient => "error-pgp-unknown-recipient",
            Self::NoEncryptionKey => "error-pgp-no-encryption-key",
            Self::Locked => "error-pgp-locked",
            Self::TooLarge => "error-pgp-too-large",
            Self::Token => "error-pgp-token",
            Self::Failed => "error-pgp-failed",
            Self::Unavailable => "error-pgp-unavailable",
            Self::Lost => "error-pgp-lost",
        }
    }
}

fn map(e: &Error) -> SendError {
    match code(e) {
        "no-recipients" => SendError::NoRecipients,
        "key-change" => SendError::KeyChange,
        "expired" => SendError::Expired,
        "revoked" => SendError::Revoked,
        "blocked" => SendError::Blocked,
        "unknown-recipient" | "unknown-own-key" => SendError::UnknownRecipient,
        "no-encryption-key" | "unsupported-recipient" | "no-signing-key" => {
            SendError::NoEncryptionKey
        }
        "locked" => SendError::Locked,
        "too-large" => SendError::TooLarge,
        "token" => SendError::Token,
        _ => SendError::Failed,
    }
}

impl Pgp {
    /// Whether messages of this conversation are encrypted.
    #[cfg(test)]
    pub fn encrypts(&self, conv: &str) -> bool {
        self.plan(conv) == Plan::Encrypt
    }

    /// What a send in this conversation must do. When it is not known whether the
    /// conversation is meant to be encrypted (the panic lock took the key list, the keyring did
    /// not answer, the file did not open or is gone), the text is never sent in the clear; nor
    /// in a conversation set to OpenPGP while the feature is switched off as a whole.
    pub fn plan(&self, conv: &str) -> Plan {
        let mut g = self.lock();
        // No file and a keyring that did not answer at the start: it may tell of a lost list now.
        if let Some(lost) = g.store.recheck() {
            g.status = lost;
            g.refuse_all = true;
        }
        if g.locked {
            return if g.refuse_all || g.known.contains(conv) {
                Plan::Refuse(SendError::Unavailable)
            } else {
                Plan::Plain
            };
        }
        // A keyring that did not answer at the start may answer now.
        if g.store.is_blocked() {
            let (file, status) = g.store.reload();
            if !g.store.is_blocked() {
                self.enabled.store(file.config.enabled, Ordering::Relaxed);
                g.file = file;
                g.status = status;
            }
        }
        if g.store.is_blocked()
            || matches!(
                g.status,
                super::store::Status::Unreadable
                    | super::store::Status::RolledBack
                    // Gone: which conversations were set to OpenPGP was in it, so none sends
                    // until the person chose to start with an empty list.
                    | super::store::Status::Missing
            )
        {
            return Plan::Refuse(SendError::Lost);
        }
        match (
            g.file.conv.get(conv).is_some_and(|c| c.enabled),
            self.enabled(),
        ) {
            (true, true) => Plan::Encrypt,
            // Off as a whole: the composer no longer shows the conversation's switch, so its
            // text is refused, not sent in the clear.
            (true, false) => Plan::Refuse(SendError::Disabled),
            (false, _) => Plan::Plain,
        }
    }

    /// The armored message for `text`, for the conversation `conv`.
    pub async fn encrypt_message(
        self: &Arc<Self>,
        conv: &str,
        text: &str,
    ) -> Result<String, SendError> {
        let (me, conv) = (self.clone(), conv.to_string());
        let text = Zeroizing::new(text.to_string());
        self.rt
            .spawn_blocking(move || me.encrypt_blocking(&conv, &text))
            .await
            .unwrap_or(Err(SendError::Failed))
    }

    fn encrypt_blocking(&self, conv: &str, text: &str) -> Result<String, SendError> {
        let now = self.now();
        let (mut ring, snapshot, cfg, settings) = {
            let mut g = self.lock();
            if g.locked || !self.enabled() {
                return Err(SendError::Disabled);
            }
            if matches!(
                g.status,
                super::store::Status::Missing
                    | super::store::Status::Unreadable
                    | super::store::Status::RolledBack
            ) {
                return Err(SendError::Lost);
            }
            let at = std::time::Instant::now();
            g.secrets
                .retain(|_, (_, t)| at.duration_since(*t) < super::SECRET_TTL);
            let snapshot = Snapshot(
                g.secrets
                    .iter()
                    .map(|(k, (s, _))| (k.clone(), s.clone()))
                    .collect(),
            );
            let settings = g.file.conv.get(conv).cloned().unwrap_or_default();
            (
                g.file.ring.clone(),
                snapshot,
                g.file.config.clone(),
                settings,
            )
        };
        let result = (|| {
            if !settings.enabled {
                return Err(SendError::Disabled);
            }
            if cfg.own_key.is_empty() {
                return Err(SendError::NoOwnKey);
            }
            let own = ring.own_public(&cfg.own_key, now).map_err(|e| map(&e))?;
            let mut recipients = ring
                .recipients(&settings.recipients, now)
                .map_err(|e| map(&e))?;
            recipients.push(own);
            let sign = settings.sign.unwrap_or(cfg.sign);
            let kind = ring
                .own_keys(now)
                .into_iter()
                .find(|k| k.key.fingerprint == cfg.own_key)
                .map(|k| k.kind);
            let token = (sign && kind == Some(OwnKind::Agent))
                .then(|| self.wiring.agent.token(cfg.agent_loopback))
                .flatten();
            if sign && kind == Some(OwnKind::Agent) && token.is_none() {
                return Err(SendError::Token);
            }
            let env = Env {
                keyring: &ring,
                secrets: &snapshot,
                token: token.as_deref(),
                now,
            };
            engine::encrypt(
                &env,
                text,
                &recipients,
                sign.then_some(cfg.own_key.as_str()),
            )
            .map(|armor| (armor, sign))
            .map_err(|e| {
                if let Error::NeedSecret(fp, k) = &e {
                    let wrong = snapshot.secret(fp).is_some();
                    let mut g = self.lock();
                    if wrong {
                        g.secrets.remove(fp);
                    }
                    g.prompt = Some(Prompt {
                        fingerprint: fp.clone(),
                        kind: k.name(),
                        wrong,
                        purpose: "sign",
                    });
                }
                map(&e)
            })
        })();
        ring.wipe();
        match result {
            Ok((armor, signed)) => {
                // The service echoes the message back as the armor; it is read from here.
                let signature = if signed {
                    Signature::Good {
                        fingerprint: cfg.own_key.clone(),
                        user_id: None,
                        verified: true,
                    }
                } else {
                    Signature::None
                };
                let mut g = self.lock();
                Self::put(
                    &mut g,
                    &hash_of(&armor),
                    Entry::Done {
                        text: Zeroizing::new(text.to_string()),
                        signature,
                        key: cfg.own_key,
                    },
                );
                drop(g);
                self.changed();
                Ok(armor)
            }
            Err(e) => {
                self.changed();
                Err(e)
            }
        }
    }
}
