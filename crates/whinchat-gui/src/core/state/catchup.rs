//! Catching up (`docs/comfort.md`): the line "New" above the first unread message of a
//! conversation that was opened with unread messages, and the conversations "mark all as read"
//! reaches. The line lives in memory only. It comes from the unread count of the service: the
//! protocol knows no read position, so the line goes above as many of the newest messages of
//! others as were unread.

use whinchat_protocol::ConversationId;

use super::{AccState, Msg, State, conv_key};

/// Where the line "New" of a conversation goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FirstNew {
    /// This many messages were unread; the history does not show the first of them yet.
    Count(u32),
    /// Above this message. Messages that arrive later do not move it.
    At(String),
}

impl State {
    /// The conversation is read now: its count goes, and the line "New" goes above as many of
    /// its newest messages. `opened` (a new selection) takes an older line away when nothing
    /// was unread. Returns the count that was there.
    pub(super) fn take_unread(&mut self, key: &str, opened: bool) -> Option<u32> {
        let n = self.unread.remove(key);
        match n {
            Some(n) if n > 0 => {
                self.first_new.insert(key.to_string(), FirstNew::Count(n));
            }
            _ if opened => {
                self.first_new.remove(key);
            }
            _ => {}
        }
        n
    }

    /// The history of the conversation changed: a line that waits for its message finds it
    /// once enough messages of others are there.
    pub(super) fn resolve_first_new(&mut self, account: &str, conversation: &ConversationId) {
        let key = conv_key(account, &conversation.0);
        let Some(FirstNew::Count(n)) = self.first_new.get(&key) else {
            return;
        };
        let back = usize::try_from(*n).unwrap_or(usize::MAX).saturating_sub(1);
        let found = self.pane_list(account, conversation).and_then(|list| {
            list.iter()
                .rev()
                .filter(|m| !m.is_local() && !m.from_me)
                .nth(back)
                .map(|m| m.id.clone())
        });
        if let Some(id) = found {
            self.first_new.insert(key, FirstNew::At(id));
        }
    }

    /// The row the line "New" goes above: the message it was found at, or the first one held
    /// while the first unread one is not loaded yet.
    pub(super) fn first_new_index(&self, key: &str, messages: &[Msg]) -> Option<usize> {
        match self.first_new.get(key)? {
            FirstNew::At(id) => messages.iter().position(|m| m.id == *id),
            FirstNew::Count(_) => messages.iter().position(|m| !m.is_local()),
        }
    }

    /// The conversations "mark all as read" reaches, as (account, conversation): those of the
    /// space `space` of `account`, else of `account`, else of the area `area` (`""`: all
    /// areas), that have unread messages or the mark. Blocked accounts are left out; muted
    /// conversations are in.
    pub fn read_targets(&self, account: &str, area: &str, space: &str) -> Vec<(String, String)> {
        let members =
            (!account.is_empty() && !space.is_empty()).then(|| self.space_members(account, space));
        let mut out = Vec::new();
        for s in &self.slots {
            let reached = if account.is_empty() {
                area.is_empty() || s.meta.area.as_deref() == Some(area)
            } else {
                s.meta.id == account
            };
            if !reached || s.state == AccState::Blocked {
                continue;
            }
            for c in &s.conversations {
                if members.as_ref().is_some_and(|m| !m.contains(&c.id.0)) {
                    continue;
                }
                let key = conv_key(&s.meta.id, &c.id.0);
                if self.unread.get(&key).is_some_and(|n| *n > 0) || self.marked_unread(&key) {
                    out.push((s.meta.id.clone(), c.id.0.clone()));
                }
            }
        }
        out
    }
}
