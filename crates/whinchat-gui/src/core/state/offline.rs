//! The state side of the message cache: showing what the cache holds while an
//! account is not connected, merging it with what the service says, applying
//! edits and deletions, and the data the search and the cache settings show.

use super::{AccState, Msg, SelectJob, State, conv_key, preview_of};
use whinchat_protocol::{Conversation, ConversationId, Message};

/// What the interface shows about the cache and the search.
#[derive(Default)]
pub struct CacheUi {
    pub search_json: String,
    pub cache_json: String,
    /// The message to scroll to, once.
    pub jump: String,
}

impl State {
    pub fn set_search_json(&mut self, json: String) {
        self.cache_ui.search_json = json;
    }

    pub fn set_cache_json(&mut self, json: String) {
        self.cache_ui.cache_json = json;
    }

    pub fn set_jump(&mut self, message: &str) {
        self.cache_ui.jump = message.to_string();
    }

    /// Whether the account exists and is not blocked.
    pub fn account_usable(&self, key: &str) -> bool {
        self.slot(key).is_some_and(|s| s.state != AccState::Blocked)
    }

    /// Whether the account is connected to its service.
    pub fn is_connected(&self, key: &str) -> bool {
        self.slot(key)
            .is_some_and(|s| s.state == AccState::Connected)
    }

    /// The title of a conversation as it is shown, when the account lists it.
    pub fn conversation_title(&self, key: &str, conversation: &str) -> Option<String> {
        let c = self
            .slot(key)?
            .conversations
            .iter()
            .find(|c| c.id.0 == conversation)?;
        Some(self.display_title(c))
    }

    /// The account's name, colour, abbreviation (what a search hit shows).
    pub fn account_card(&self, key: &str) -> Option<(String, String, String)> {
        let m = &self.slot(key)?.meta;
        Some((m.label.clone(), m.color.clone(), m.abbr.clone()))
    }

    /// The accounts of an area (`""` is all of them).
    pub fn accounts_in_area(&self, area: &str) -> Vec<String> {
        self.slots
            .iter()
            .filter(|s| area.is_empty() || s.meta.area.as_deref() == Some(area))
            .map(|s| s.meta.id.clone())
            .collect()
    }

    /// The conversation list from the cache, only while the account has none.
    pub fn set_cached_conversations(&mut self, key: &str, list: Vec<Conversation>) {
        if list.is_empty() || self.slot(key).is_none_or(|s| !s.conversations.is_empty()) {
            return;
        }
        self.set_conversations(key, list);
    }

    /// A history read from the cache. Messages that are shown already stay.
    pub fn set_history_cached(
        &mut self,
        account: &str,
        conversation: &ConversationId,
        loaded: &[Message],
    ) -> bool {
        let merge = |current: Vec<Msg>| {
            let mut merged: Vec<Msg> = loaded
                .iter()
                .map(|m| Msg {
                    cached: true,
                    ..Msg::from_message(m)
                })
                .collect();
            for m in current {
                match merged.iter().position(|x| x.id == m.id) {
                    Some(i) => merged[i] = m,
                    None => merged.push(m),
                }
            }
            merged
        };
        let is = |s: &super::Selected| s.account == account && s.id == *conversation;
        if self.selected.as_ref().is_some_and(is) {
            self.messages = merge(std::mem::take(&mut self.messages));
            true
        } else if let Some(p) = self.second.as_mut().filter(|p| is(&p.sel)) {
            p.messages = merge(std::mem::take(&mut p.messages));
            true
        } else {
            false
        }
    }

    /// Puts the cached neighbours of a message into the shown history (the one the
    /// person jumps to may be older than what the service sent), by time.
    pub fn merge_around(
        &mut self,
        account: &str,
        conversation: &ConversationId,
        around: &[Message],
    ) {
        let cached = !self.is_connected(account);
        let is = |s: &super::Selected| s.account == account && s.id == *conversation;
        let list = if self.selected.as_ref().is_some_and(is) {
            &mut self.messages
        } else if let Some(p) = self.second.as_mut().filter(|p| is(&p.sel)) {
            &mut p.messages
        } else {
            return;
        };
        for m in around {
            if list.iter().any(|x| x.id == m.id.0) {
                continue;
            }
            let new = Msg {
                cached,
                ..Msg::from_message(m)
            };
            insert_by_time(list, new);
        }
    }

    /// The history jobs of the panes that show a conversation of this account.
    pub fn pane_jobs(&self, key: &str) -> Vec<SelectJob> {
        let Some(slot) = self.slot(key) else {
            return Vec::new();
        };
        self.selected
            .iter()
            .chain(self.second.iter().map(|p| &p.sel))
            .filter(|s| s.account == key)
            .map(|s| SelectJob {
                account_key: key.to_string(),
                account: slot.account.id.clone(),
                conversation: s.id.clone(),
            })
            .collect()
    }

    /// A message of a shown conversation changed (one that is not shown is not added).
    pub(super) fn apply_edit(&mut self, key: &str, m: &Message) {
        let ck = conv_key(key, &m.conversation.0);
        let replace = |list: &mut Vec<Msg>| {
            if let Some(at) = list.iter().position(|x| x.id == m.id.0) {
                list[at] = Msg::from_message(m);
            }
        };
        if self.selected.as_ref().is_some_and(|s| s.key == ck) {
            replace(&mut self.messages);
        }
        if let Some(p) = self.second.as_mut().filter(|p| p.sel.key == ck) {
            replace(&mut p.messages);
        }
        let Some(conv) = self
            .slot_mut(key)
            .and_then(|s| s.conversations.iter_mut().find(|c| c.id == m.conversation))
        else {
            return;
        };
        // Only the latest message changes what the list shows.
        if conv
            .last_activity_ms
            .is_none_or(|t| m.sent_at_ms.is_none_or(|a| a >= t))
        {
            conv.preview = Some(preview_of(&m.text));
        }
    }

    /// A message of a shown conversation is gone.
    pub(super) fn apply_delete(&mut self, key: &str, conversation: &ConversationId, id: &str) {
        let ck = conv_key(key, &conversation.0);
        if self.selected.as_ref().is_some_and(|s| s.key == ck) {
            self.messages.retain(|m| m.id != id);
        }
        if let Some(p) = self.second.as_mut().filter(|p| p.sel.key == ck) {
            p.messages.retain(|m| m.id != id);
        }
    }
}

/// Puts a message where its time says; a message without a time goes last.
pub(super) fn insert_by_time(list: &mut Vec<Msg>, new: Msg) {
    let at = if new.sent_at_ms > 0 {
        list.iter()
            .position(|x| x.sent_at_ms > new.sent_at_ms && !x.is_local())
            .unwrap_or(list.len())
    } else {
        list.len()
    };
    list.insert(at, new);
}
