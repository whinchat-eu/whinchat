//! What the comfort data (`core::comfort`) means for the lists and the counters: a
//! conversation that is muted on this computer counts as muted, one marked as unread shows a
//! dot until it is opened. The hub hands in the keys that are in force; nothing here has a clock.

use std::collections::HashSet;

use super::{State, conv_key};

#[derive(Default)]
pub struct Marks {
    muted: HashSet<String>,
    unread: HashSet<String>,
}

impl State {
    /// Replaces the keys of the conversations muted here and marked as unread.
    pub fn set_comfort_marks(&mut self, muted: HashSet<String>, unread: HashSet<String>) {
        self.marks = Marks { muted, unread };
    }

    /// Whether these are the keys muted here now.
    pub fn comfort_muted_is(&self, muted: &HashSet<String>) -> bool {
        self.marks.muted == *muted
    }

    /// Whether the person muted the conversation on this computer.
    pub(super) fn local_muted(&self, key: &str) -> bool {
        self.marks.muted.contains(key)
    }

    /// Whether the person marked the conversation as unread.
    pub(super) fn marked_unread(&self, key: &str) -> bool {
        self.marks.unread.contains(key)
    }

    /// Whether the conversation is in the list of the account.
    pub fn conversation_known(&self, account: &str, conversation: &str) -> bool {
        self.slot(account)
            .is_some_and(|s| s.conversations.iter().any(|c| c.id.0 == conversation))
    }

    /// The conversation is read: its unread count goes.
    pub fn clear_unread(&mut self, account: &str, conversation: &str) {
        self.unread.remove(&conv_key(account, conversation));
    }

    /// The label of the account (`""` when it is not known).
    pub fn account_label(&self, account: &str) -> String {
        self.slot(account)
            .map_or_else(String::new, |s| s.meta.label.clone())
    }
}
