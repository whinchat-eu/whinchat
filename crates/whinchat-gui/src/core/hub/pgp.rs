//! The hub's side of the OpenPGP messages: the traffic entries of key lookups, the
//! encryption of what goes out, and the view for QML.

// The texts name OpenPGP, GnuPG and the like; they are not code.
#![allow(clippy::doc_markdown)]

use std::sync::Arc;

use whinchat_protocol::{DataCategory, ErrorKind, OutgoingMessage, TrafficRecord};

use super::Inner;
use crate::core::pgp::{Pgp, Plan};
use crate::core::state::{State, now_ms};

impl Inner {
    /// A key lookup contacted `host`: it is shown in the traffic log like any other request.
    pub(super) fn pgp_traffic(
        self: &Arc<Self>,
        host: &str,
        feature: &str,
        out: u64,
        received: u64,
    ) {
        let entry = self.update(|s| {
            s.push_app_traffic(&TrafficRecord {
                time_ms: now_ms(),
                host: host.into(),
                feature: feature.into(),
                category: DataCategory::Contacts,
                bytes_out: out,
                bytes_in: received,
            })
        });
        self.append_traffic(entry);
    }

    /// The message as the backend gets it. A conversation with encryption on never sends
    /// the text in the clear: when it cannot be encrypted, the send fails with the reason.
    pub(super) async fn pgp_wire_text(
        &self,
        key: &str,
        text: &str,
    ) -> Result<String, &'static str> {
        // An MLS session decides first (`hub/mls.rs`); OpenPGP applies without one.
        if let Some(r) = self.mls_wire_text(key, text).await {
            return r;
        }
        match self.pgp.plan(key) {
            Plan::Plain => return Ok(text.to_string()),
            Plan::Refuse => return Err(crate::core::pgp::SendError::Unavailable.key()),
            Plan::Encrypt => {}
        }
        self.pgp
            .encrypt_message(key, text)
            .await
            .map_err(crate::core::pgp::SendError::key)
    }

    /// Whether a text goes out as typed: neither an MLS session nor OpenPGP wants it encrypted.
    pub(super) fn sends_plain(&self, key: &str) -> bool {
        self.mls.plan(key) == crate::core::mls::Plan::Plain && self.pgp.plan(key) == Plan::Plain
    }

    /// Why a file (or poll) is not sent here: the MLS reason when a session holds the
    /// conversation, else the OpenPGP one given.
    pub(super) fn refusal(&self, key: &str, pgp: &'static str) -> &'static str {
        if self.mls.plan(key) == crate::core::mls::Plan::Plain {
            pgp
        } else {
            "error-mls-files"
        }
    }

    /// A send that could not be encrypted: the message shown as failed, and why.
    pub(super) fn pgp_send_failed(&self, local_id: &str, reason: &'static str) {
        self.update(|s| {
            s.finish_send(local_id, Err(ErrorKind::InvalidInput));
            s.set_error_key(reason);
        });
    }

    /// The encrypted form of `out`, or the reason it cannot be sent.
    pub(super) async fn pgp_outgoing(
        &self,
        key: &str,
        out: OutgoingMessage,
    ) -> Result<OutgoingMessage, &'static str> {
        if self.sends_plain(key) {
            return Ok(out);
        }
        let text = self.pgp_wire_text(key, &out.text).await?;
        // A mention's position and the formatting mean nothing in armor.
        Ok(OutgoingMessage {
            text,
            mentions: Vec::new(),
            format: None,
            ..out
        })
    }
}

impl super::Core {
    pub fn pgp(&self) -> Arc<Pgp> {
        self.inner.pgp.clone()
    }

    /// What the key pages, the composer and the dialogs show.
    pub fn pgp_view_json(&self) -> String {
        let convs = self.inner.read(State::pgp_conversations);
        self.inner.pgp.view_json(&convs)
    }
}
