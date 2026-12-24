//! What the contact book and the focus profiles need to know of the accounts.

use std::collections::BTreeMap;

use whinchat_protocol::ConversationKind;
use whinchat_protocol::privacy::feature;

use super::{AccState, Msg, State};
use crate::core::contacts::book::{IdKey, Seed};
use crate::core::focus::Peer;

impl State {
    /// The people the accounts show now: the other side of every direct chat, and the writers of
    /// the conversations that are open (a group or a channel). Each is a contact of its own
    /// until the person merges it with another.
    pub fn contact_seeds(&self) -> Vec<Seed> {
        let mut out: BTreeMap<IdKey, Seed> = BTreeMap::new();
        for slot in &self.slots {
            for c in slot
                .conversations
                .iter()
                .filter(|c| c.kind == ConversationKind::Direct)
            {
                let key = IdKey::new(&slot.meta.id, &format!("dm:{}", c.id.0));
                out.insert(
                    key.clone(),
                    Seed {
                        key,
                        name: self.display_title(c),
                        detail: None,
                        convs: vec![(c.id.0.clone(), self.display_title(c))],
                    },
                );
            }
        }
        let open = [
            self.selected
                .as_ref()
                .map(|s| (&s.account, &s.id, &self.messages)),
            self.second
                .as_ref()
                .map(|p| (&p.sel.account, &p.sel.id, &p.messages)),
        ];
        let in_windows = self
            .wins
            .list
            .iter()
            .map(|w| Some((&w.pane.sel.account, &w.pane.sel.id, &w.pane.messages)));
        for (account, conv, messages) in open.into_iter().chain(in_windows).flatten() {
            let Some(c) = self
                .slot(account)
                .and_then(|s| s.conversations.iter().find(|c| c.id == *conv))
            else {
                continue;
            };
            if matches!(c.kind, ConversationKind::Direct | ConversationKind::Notes) {
                continue;
            }
            let title = self.display_title(c);
            for m in messages
                .iter()
                .filter(|m: &&Msg| !m.from_me && !m.sender.trim().is_empty())
            {
                let person = if m.sender_id.is_empty() {
                    format!("name:{}", m.sender.trim().to_lowercase())
                } else {
                    m.sender_id.clone()
                };
                let key = IdKey::new(account, &person);
                let seed = out.entry(key.clone()).or_insert_with(|| Seed {
                    key,
                    name: m.sender.trim().to_string(),
                    detail: None,
                    convs: Vec::new(),
                });
                if !seed.convs.iter().any(|(id, _)| *id == c.id.0) {
                    seed.convs.push((c.id.0.clone(), title.clone()));
                }
            }
        }
        out.into_values().collect()
    }

    /// How each account is drawn: label, colour and abbreviation.
    pub fn account_briefs(&self) -> crate::core::contacts::Briefs {
        self.slots
            .iter()
            .map(|s| {
                (
                    s.meta.id.clone(),
                    (
                        s.meta.label.clone(),
                        s.meta.color.clone(),
                        s.meta.abbr.clone(),
                    ),
                )
            })
            .collect()
    }

    /// What the focus profiles need to know of every account to publish a presence.
    pub fn focus_peers(&self) -> Vec<Peer> {
        self.slots
            .iter()
            .map(|s| Peer {
                key: s.meta.id.clone(),
                can_set: s.caps.presence,
                blocked: s.state == AccState::Blocked,
                privacy_off: s.meta.disabled_features.contains(feature::PRESENCE),
            })
            .collect()
    }

    /// The account is still coming up: its start is under way, or it runs but is not connected
    /// (yet). An account parked after a failed start (signed out, not allowed) is not waited for.
    pub fn account_waiting(&self, key: &str) -> bool {
        self.starting.iter().any(|k| k == key)
            || self
                .slot(key)
                .is_some_and(|s| s.state != AccState::Connected)
    }

    /// The account is up, so a presence can be written now.
    pub fn account_connected(&self, key: &str) -> bool {
        self.slot(key)
            .is_some_and(|s| s.state == AccState::Connected)
    }
}
