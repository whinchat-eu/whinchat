//! What the notifications need to know about a new message and its surroundings.

use whinchat_protocol::{ConversationKind, Message, Presence};

use super::{Msg, State, conv_key};
use crate::core::markdown;
use crate::core::notify::Incoming;

impl State {
    /// Unread messages of all accounts (muted conversations not counted).
    pub fn unread_total(&self) -> u32 {
        self.slots
            .iter()
            .map(|s| self.account_unread(s))
            .fold(0, u32::saturating_add)
    }

    /// The facts about a new message for `core::notify`; `None` for an account that is gone.
    /// Call before the message is applied.
    pub fn incoming_of(&self, key: &str, m: &Message) -> Option<Incoming> {
        let slot = self.slot(key)?;
        let conv = slot.conversations.iter().find(|c| c.id == m.conversation);
        let sender = m.sender.name.clone();
        Some(Incoming {
            account: key.to_string(),
            conversation: m.conversation.0.clone(),
            id: m.id.0.clone(),
            revised: m.edited || m.deleted,
            // A conversation that is not in the list yet is announced by who wrote.
            title: conv.map_or_else(|| sender.clone(), |c| self.display_title(c)),
            sender,
            sender_id: m.sender.id.as_ref().map_or_default(|i| i.0.clone()),
            // What the person reads, not the source syntax: notification, alarm and rules see this.
            text: markdown::strip(&Msg::from_message(m).text),
            group: conv.is_some_and(|c| {
                matches!(c.kind, ConversationKind::Group | ConversationKind::Channel)
            }),
            from_me: m.from_me,
            muted: conv.is_some_and(|c| c.muted)
                || self.local_muted(&conv_key(key, &m.conversation.0)),
            viewed: self.reading(&conv_key(key, &m.conversation.0)),
            blocked: slot.state == super::AccState::Blocked,
            presence_dnd: slot.presence == Presence::DoNotDisturb,
            area: slot.meta.area.clone(),
            alarm: false,
        })
    }
}
