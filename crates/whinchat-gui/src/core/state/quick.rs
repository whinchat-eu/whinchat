//! What the quick-access features (`core::quick`, `hub/quick.rs`) need to know about the
//! accounts and conversations. Read only.

use std::collections::HashMap;

use whinchat_protocol::{ConversationKind, Presence};

use super::{AccState, State, conv_key};
use crate::core::notify::Incoming;

/// A list of `(id, name)`.
pub type Pairs = Vec<(String, String)>;

/// What the lists show about an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountInfo {
    pub name: String,
    pub color: String,
    pub abbr: String,
}

/// A conversation as the lists of reply later and bookmarks show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvInfo {
    pub title: String,
    pub kind: &'static str,
    pub account_name: String,
    pub account_color: String,
    pub account_abbr: String,
}

impl State {
    /// All conversations of all accounts that are not blocked, by conversation key (the
    /// area that is shown does not matter here).
    pub fn quick_convs(&self) -> HashMap<String, ConvInfo> {
        let mut out = HashMap::new();
        for s in self.slots.iter().filter(|s| s.state != AccState::Blocked) {
            for c in &s.conversations {
                out.insert(
                    conv_key(&s.meta.id, &c.id.0),
                    ConvInfo {
                        title: self.display_title(c),
                        kind: super::conversation_kind_name(c.kind),
                        account_name: s.meta.label.clone(),
                        account_color: s.meta.color.clone(),
                        account_abbr: s.meta.abbr.clone(),
                    },
                );
            }
        }
        out
    }

    /// The accounts by id, for lists that show an entry whose conversation is not known.
    pub fn quick_account_infos(&self) -> HashMap<String, AccountInfo> {
        self.slots
            .iter()
            .map(|s| {
                (
                    s.meta.id.clone(),
                    AccountInfo {
                        name: s.meta.label.clone(),
                        color: s.meta.color.clone(),
                        abbr: s.meta.abbr.clone(),
                    },
                )
            })
            .collect()
    }

    /// The name of the conversation and the name of the account (`{name}` and `{me}` of a
    /// snippet); empty for what is not known.
    pub fn quick_names(&self, account: &str, conversation: &str) -> (String, String) {
        let Some(slot) = self.slot(account) else {
            return (String::new(), String::new());
        };
        let name = slot
            .conversations
            .iter()
            .find(|c| c.id.0 == conversation)
            .map_or_default(|c| self.display_title(c));
        (name, slot.meta.label.clone())
    }

    /// The `(id, label)` of the accounts that may be used, and the `(id, name)` of the areas.
    pub fn quick_accounts_and_areas(&self) -> (Pairs, Pairs) {
        let accounts = self
            .slots
            .iter()
            .filter(|s| !s.meta.placeholder && s.state != AccState::Blocked)
            .map(|s| (s.meta.id.clone(), s.meta.label.clone()))
            .collect();
        let areas = self
            .areas
            .iter()
            .map(|a| (a.id.clone(), a.name.clone()))
            .collect();
        (accounts, areas)
    }

    /// A conversation is selected.
    pub fn quick_has_selection(&self) -> bool {
        self.selected.is_some()
    }

    /// The facts the notifier needs for a reminder about a conversation: it follows the same
    /// rules as a message (pause, quiet hours, the area, the account's presence), but the
    /// conversation being muted does not silence it: the person asked for this one.
    /// `None` for an account that is gone or blocked.
    pub fn quick_reminder_incoming(&self, account: &str, conversation: &str) -> Option<Incoming> {
        let slot = self.slot(account)?;
        let conv = slot.conversations.iter().find(|c| c.id.0 == conversation);
        Some(Incoming {
            account: account.to_string(),
            conversation: conversation.to_string(),
            id: String::new(),
            revised: false,
            title: conv.map_or_default(|c| self.display_title(c)),
            sender: String::new(),
            text: String::new(),
            group: conv.is_some_and(|c| {
                matches!(c.kind, ConversationKind::Group | ConversationKind::Channel)
            }),
            from_me: false,
            muted: false,
            viewed: self.reading(&conv_key(account, conversation)),
            blocked: slot.state == AccState::Blocked,
            presence_dnd: slot.presence == Presence::DoNotDisturb,
            area: slot.meta.area.clone(),
            alarm: false,
            sender_id: String::new(),
        })
    }
}
