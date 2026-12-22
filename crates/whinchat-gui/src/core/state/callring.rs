//! What the rules for notifications need to know about an incoming call (docs/calls.md).

use whinchat_protocol::{ConversationKind, Presence};

use super::{AccState, State, conv_key};
use crate::core::notify::Incoming;

impl State {
    /// The facts about an incoming call for `core::notify::Notifier::decide`, the same ones a
    /// message of this conversation would give: mute, block, presence, area. `viewed` is false
    /// on purpose: a call rings even when its conversation is open. `None` for an account that
    /// is gone.
    pub fn call_incoming_of(&self, key: &str, conversation: &str, peer: &str) -> Option<Incoming> {
        let slot = self.slot(key)?;
        let conv = slot.conversations.iter().find(|c| c.id.0 == conversation);
        Some(Incoming {
            account: key.to_string(),
            conversation: conversation.to_string(),
            title: conv.map_or_else(|| peer.to_string(), |c| self.display_title(c)),
            sender: peer.to_string(),
            group: conv.is_some_and(|c| {
                matches!(c.kind, ConversationKind::Group | ConversationKind::Channel)
            }),
            muted: conv.is_some_and(|c| c.muted) || self.local_muted(&conv_key(key, conversation)),
            blocked: slot.state == AccState::Blocked,
            presence_dnd: slot.presence == Presence::DoNotDisturb,
            area: slot.meta.area.clone(),
            ..Incoming::default()
        })
    }

    /// The label, colour and abbreviation of an account, for the call windows and the call list.
    pub fn call_account_label(&self, key: &str) -> Option<(String, String, String)> {
        let m = &self.slot(key)?.meta;
        Some((m.label.clone(), m.color.clone(), m.abbr.clone()))
    }

    /// The first `n` conversations of an account as `(id, title)`: the demo's call history is
    /// made from them (`--demo --view callList`).
    pub fn call_demo_targets(&self, key: &str, n: usize) -> Vec<(String, String)> {
        self.slot(key).map_or_else(Vec::new, |s| {
            s.conversations
                .iter()
                .filter(|c| c.kind == ConversationKind::Direct)
                .take(n)
                .map(|c| (c.id.0.clone(), self.display_title(c)))
                .collect()
        })
    }

    /// What kind of conversation this is, for the call buttons of its header: `direct`, `group`
    /// (a group or a channel), or `""` for one that is not there or has nobody to call (notes).
    pub fn call_conversation_kind(&self, key: &str, conversation: &str) -> &'static str {
        let conv = self
            .slot(key)
            .and_then(|s| s.conversations.iter().find(|c| c.id.0 == conversation));
        match conv.map(|c| c.kind) {
            Some(ConversationKind::Direct) => "direct",
            Some(ConversationKind::Group | ConversationKind::Channel) => "group",
            _ => "",
        }
    }
}
