//! The state's side of the MLS sessions (`docs/mls.md`): what a row shows of a wire message,
//! the lock level of a conversation with an active session, and which conversations may have
//! one (one-to-one chats of Nextcloud Talk and Mattermost).

use std::sync::Arc;

use serde_json::json;
use whinchat_protocol::ConversationKind;

use super::{Msg, Slot, State, conv_key, markdown};
use crate::core::mls::{Body, Mls};

/// The notes that are warnings, not information.
const WARN: &[&str] = &["out-of-step", "damaged", "other-session", "other-device"];

impl State {
    pub fn set_mls(&mut self, mls: Arc<Mls>) {
        self.mls = Some(mls);
    }

    /// The demo (`WHINCHAT_DEMO_MLS`): a conversation is open and its history has come, so the
    /// demo's encrypted messages are not replaced by the history that loads after them.
    pub fn mls_demo_ready(&self) -> bool {
        self.selected.is_some() && !self.messages.is_empty()
    }

    /// The row of a wire message: its plaintext or a line about the session, and the badge.
    pub(super) fn mls_shown(&self, conv: &str, m: &Msg) -> Option<(Option<Msg>, String)> {
        let body = self
            .mls
            .as_ref()?
            .row_of(conv, Some(&m.id), &m.text, m.from_me)?;
        let (text, badge) = match body {
            Body::Text(t) => (t, "text"),
            Body::Note(n) => (
                self.tr(&format!("mls-row-{n}"), None),
                if WARN.contains(&n) { "warn" } else { "note" },
            ),
            Body::Hint(h) => (h.to_string(), "hint"),
        };
        let mut shown = m.clone();
        let rendered = markdown::render(&text, &[]);
        shown.html = rendered.html;
        shown.plain = rendered.plain;
        shown.text = text;
        shown.mentions.clear();
        Some((Some(shown), json!({"mls": badge}).to_string()))
    }

    /// Marks the rows of plain-text messages that came while the conversation's session was
    /// active or broken ("not end-to-end encrypted", `Mls::unprotected`): the service can put
    /// any text into the conversation, and only the wire messages are protected.
    pub(super) fn mls_mark_plain(
        &self,
        conv: &str,
        messages: &[Msg],
        mut rows: Vec<super::MsgRow>,
    ) -> Vec<super::MsgRow> {
        let (Some(mls), Some((account, id))) = (&self.mls, conv.split_once('|')) else {
            return rows;
        };
        if !self.mls_eligible(account, id) {
            return rows;
        }
        let list: Vec<(&str, &str)> = messages
            .iter()
            .filter(|m| !m.is_local() && !m.deleted)
            .map(|m| (m.id.as_str(), m.text.as_str()))
            .collect();
        let marked = mls.unprotected(conv, &list);
        for r in rows.iter_mut().filter(|r| marked.contains(r.id.as_str())) {
            r.pgp_json = json!({"mls": "plain"}).to_string();
        }
        rows
    }

    /// The lock level of a conversation: end-to-end while its MLS session is active.
    pub(super) fn level_of(&self, slot: &Slot, raw: &str) -> &'static str {
        let active = self
            .mls
            .as_ref()
            .and_then(|m| m.active(&conv_key(&slot.meta.id, raw)));
        if active.is_some() && slot.state != super::AccState::Blocked {
            "e2e"
        } else {
            slot.conv_level(raw)
        }
    }

    /// Whether the conversation may have a session: a one-to-one chat of Talk or Mattermost
    /// (and the demo backend in a demo run).
    pub fn mls_eligible(&self, account: &str, conversation: &str) -> bool {
        let Some(slot) = self.slot(account) else {
            return false;
        };
        matches!(slot.meta.backend.as_str(), "talk" | "teamserver" | "demo")
            && slot
                .conversations
                .iter()
                .any(|c| c.id.0 == conversation && c.kind == ConversationKind::Direct)
    }

    /// The shown conversations (`account|conversation` keys) with whether each may have a session.
    /// The title of a conversation (`account|id`), for the key manager.
    pub fn mls_title(&self, key: &str) -> Option<String> {
        let (account, id) = key.split_once('|')?;
        self.slot(account)?
            .conversations
            .iter()
            .find(|c| c.id.0 == id)
            .map(|c| c.title.clone())
    }

    pub fn mls_conversations(&self) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        let mut add = |sel: &super::Selected| {
            out.push((sel.key.clone(), self.mls_eligible(&sel.account, &sel.id.0)));
        };
        if let Some(sel) = &self.selected {
            add(sel);
        }
        if let Some(p) = &self.second {
            add(&p.sel);
        }
        for w in &self.wins.list {
            add(&w.pane.sel);
        }
        out
    }
}
