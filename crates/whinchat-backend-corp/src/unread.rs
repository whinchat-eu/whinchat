// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Unread counts of conversations.
//!
//! The chat list tells only whether a conversation is unread (a message of
//! someone else newer than the read horizon, see
//! [`crate::api::messages::is_unread`]), not how many. The backend reads
//! the count from the messages after the horizon when it lists the
//! conversations ([`count_after`]), and an [`UnreadTracker`] keeps it from
//! there on: a pushed message of someone else adds one, a read horizon
//! pushed for the account's own other devices clears it, and `mark_read`
//! clears it. When read receipts are off the server's read horizon is not
//! moved, so `mark_read` keeps a read-until time of its own per
//! conversation: the next list does not make the messages up to it unread
//! again.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use whinchat_protocol::{ConversationId, Event};

use crate::event_hub;
use crate::instance::Scoped;

/// The unread count per conversation, as far as known. A clone shares it.
#[derive(Clone, Default)]
pub struct UnreadTracker(Arc<Tracked>);

#[derive(Default)]
struct Tracked {
    counts: Mutex<HashMap<String, u32>>,
    /// Per conversation: the time (ms) up to which its messages were read
    /// here without telling the server.
    read_until: Mutex<HashMap<String, i64>>,
}

/// The tracker of each instance.
static TRACKER: Scoped<UnreadTracker> = Scoped::new(UnreadTracker::new);

impl UnreadTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The current instance's tracker (see [`crate::instance`]).
    #[must_use]
    pub fn current() -> Self {
        TRACKER.clone()
    }

    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, u32>> {
        self.0.counts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn markers(&self) -> std::sync::MutexGuard<'_, HashMap<String, i64>> {
        self.0
            .read_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The messages of `conversation` up to `ms` were read here (and not
    /// reported to the server).
    pub fn read_until(&self, conversation: &str, ms: i64) {
        let mut m = self.markers();
        let t = m.entry(conversation.to_string()).or_insert(ms);
        *t = (*t).max(ms);
    }

    /// The time up to which `conversation` was read here, if it was.
    #[must_use]
    pub fn read_until_of(&self, conversation: &str) -> Option<i64> {
        self.markers().get(conversation).copied()
    }

    /// Forgets what was read here (the account signed out).
    pub fn forget_read(&self) {
        self.markers().clear();
    }

    /// Replaces what is known with the counts of a fresh conversation list.
    pub fn replace_all(&self, counts: impl IntoIterator<Item = (String, u32)>) {
        *self.map() = counts.into_iter().filter(|(_, n)| *n > 0).collect();
    }

    /// One more unread message; the new count.
    pub fn bump(&self, conversation: &str) -> u32 {
        let mut m = self.map();
        let n = m.entry(conversation.to_string()).or_insert(0);
        *n = n.saturating_add(1);
        *n
    }

    /// Marks the conversation read; whether it had unread messages.
    pub fn clear(&self, conversation: &str) -> bool {
        self.map().remove(conversation).is_some()
    }

    #[must_use]
    pub fn get(&self, conversation: &str) -> u32 {
        self.map().get(conversation).copied().unwrap_or(0)
    }
}

/// How many messages `(sender MRI, sent time in ms)` came from someone else
/// after the read horizon. Never less than 1: the chat list says the
/// conversation is unread (the newest message can be one the list names but
/// the page of messages does not reach, or the person marked it unread).
#[must_use]
pub fn count_after(messages: &[(String, Option<i64>)], horizon_ms: i64, me: Option<&str>) -> u32 {
    let n = messages
        .iter()
        .filter(|(from, at)| {
            !from.is_empty()
                && !me.is_some_and(|m| m.eq_ignore_ascii_case(from))
                && at.is_some_and(|t| t > horizon_ms)
        })
        .count();
    u32::try_from(n).unwrap_or(u32::MAX).max(1)
}

/// The unread changes a pushed chat-service event makes: a new message of
/// someone else adds one to its conversation, a read horizon of the
/// account itself (it read on another device) clears it.
pub fn events_from_push(json: &str, me: Option<&str>, tracker: &UnreadTracker) -> Vec<Event> {
    let mut out = Vec::new();
    for ev in event_hub::chat_events(json) {
        if event_hub::is_read_horizon(&ev) {
            let content = ev
                .pointer("/resource/content")
                .and_then(|c| c.as_str())
                .and_then(|c| serde_json::from_str::<serde_json::Value>(c).ok());
            let user = content
                .as_ref()
                .and_then(|c| c.get("user"))
                .and_then(|u| u.as_str());
            let mine = matches!((user, me), (Some(u), Some(m)) if u.eq_ignore_ascii_case(m));
            if let Some(id) = event_hub::event_conversation_id(&ev).filter(|_| mine)
                && tracker.clear(&id)
            {
                out.push(unread(id, 0));
            }
        }
    }
    for m in event_hub::message_events(json) {
        if me.is_some_and(|me| me.eq_ignore_ascii_case(&m.sender_mri)) {
            continue;
        }
        let count = tracker.bump(&m.conversation_id);
        out.push(unread(m.conversation_id, count));
    }
    out
}

fn unread(conversation: String, count: u32) -> Event {
    Event::Unread {
        conversation: ConversationId(conversation),
        count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "8:orgid:me";

    fn message(from: &str, conversation: &str) -> String {
        format!(
            r#"{{"resourceType":"NewMessage","resource":{{"id":"1","messagetype":"Text","content":"hello","from":"https://x/v1/users/ME/contacts/{from}","originalarrivaltime":"2026-12-04T20:00:00.000Z","conversationLink":"https://x/v1/users/ME/conversations/{conversation}"}}}}"#
        )
    }

    #[test]
    fn the_count_is_what_others_wrote_after_the_horizon() {
        let list = vec![
            ("8:orgid:a".to_string(), Some(100)),
            ("8:orgid:a".to_string(), Some(300)),
            ("8:orgid:ME".to_string(), Some(400)),
            ("8:orgid:b".to_string(), Some(500)),
            (String::new(), Some(600)),
            ("8:orgid:b".to_string(), None),
        ];
        assert_eq!(count_after(&list, 200, Some(ME)), 2);
        // The list says unread, so at least one, whatever the page shows.
        assert_eq!(count_after(&list, 1000, Some(ME)), 1);
        assert_eq!(count_after(&[], 0, None), 1);
    }

    #[test]
    fn pushed_messages_of_others_count_up_and_own_ones_do_not() {
        let t = UnreadTracker::new();
        t.replace_all([("19:a@thread.v2".to_string(), 2)]);
        let other = message("8:orgid:them", "19:a@thread.v2");
        assert_eq!(
            events_from_push(&other, Some(ME), &t),
            vec![unread("19:a@thread.v2".into(), 3)]
        );
        assert!(events_from_push(&message(ME, "19:a@thread.v2"), Some(ME), &t).is_empty());
        let batch = format!(
            r#"{{"eventMessages":[{},{}]}}"#,
            other,
            message("8:orgid:x", "19:b@thread.v2")
        );
        assert_eq!(
            events_from_push(&batch, Some(ME), &t),
            vec![
                unread("19:a@thread.v2".into(), 4),
                unread("19:b@thread.v2".into(), 1)
            ]
        );
        assert_eq!(t.get("19:a@thread.v2"), 4);
    }

    #[test]
    fn reading_on_another_device_clears_the_count() {
        let t = UnreadTracker::new();
        t.replace_all([("19:a@thread.v2".to_string(), 3)]);
        let horizon = |user: &str| {
            format!(
                r#"{{"resourceType":"NewMessage","resource":{{"messagetype":"ThreadActivity/MemberConsumptionHorizonUpdate","conversationLink":"https://x/v1/users/ME/conversations/19:a@thread.v2","content":"{{\"user\":\"{user}\",\"consumptionhorizon\":\"1;2;3\"}}"}}}}"#
            )
        };
        // Someone else's reading changes nothing.
        assert!(events_from_push(&horizon("8:orgid:them"), Some(ME), &t).is_empty());
        assert_eq!(t.get("19:a@thread.v2"), 3);
        assert_eq!(
            events_from_push(&horizon("8:orgid:ME"), Some(ME), &t),
            vec![unread("19:a@thread.v2".into(), 0)]
        );
        // Already read: nothing to tell.
        assert!(events_from_push(&horizon(ME), Some(ME), &t).is_empty());
    }

    #[test]
    fn marking_read_clears_and_says_whether_it_changed() {
        let t = UnreadTracker::new();
        assert!(!t.clear("c"));
        t.bump("c");
        assert!(t.clear("c") && t.get("c") == 0);
    }
}
