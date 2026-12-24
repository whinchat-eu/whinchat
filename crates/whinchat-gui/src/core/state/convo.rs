//! What the state knows of the conversation features: the "@ me" flag, the thread a message
//! belongs to and polls, as they ride on the shown messages, and the lookups the hub needs
//! for the thread panel, the pins and the "@ me" list.

use std::collections::HashMap;

use serde_json::{Value, json};
use whinchat_protocol::{Message, Poll};

use super::{Msg, State, conv_key};

/// The conversation features of one shown message.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConvoBits {
    /// The service says the message mentions the account.
    pub mentions_me: bool,
    /// The root of the thread the message answers in (`None` for the root itself).
    pub thread_root: Option<String>,
    pub poll: Option<Poll>,
    /// The message is a poll, a voice note or only a file: the text of an edit has nothing to
    /// replace there, so the interface offers no edit (`"editable": false` in the row). The
    /// same for the stand-in of a message too large to transfer: an edit would replace the
    /// real text.
    pub no_edit: bool,
}

pub fn poll_json(p: &Poll) -> Value {
    let total = p
        .options
        .iter()
        .map(|o| o.votes)
        .fold(0, u32::saturating_add);
    json!({
        "question": p.question,
        "multiple": p.multiple,
        "closed": p.closed,
        "total": total,
        "options": p.options.iter().map(|o| json!({
            "id": o.id, "text": o.text, "votes": o.votes, "mine": o.mine,
        })).collect::<Vec<_>>(),
    })
}

impl ConvoBits {
    pub fn of(m: &Message) -> Self {
        Self {
            mentions_me: m.mentions_me && !m.from_me && !m.deleted,
            thread_root: m
                .thread_root
                .as_ref()
                .map(|r| r.0.clone())
                .filter(|r| !r.is_empty()),
            poll: m.poll.clone().filter(|_| !m.deleted),
            no_edit: m.poll.is_some()
                || m.text == whinchat_ipc::wire::STAND_IN_TEXT
                || (m.text.trim().is_empty()
                    && (!m.attachments.is_empty() || !m.attachment_info.is_empty()))
                || m.attachment_info
                    .iter()
                    .any(|a| super::media::is_voice(a.kind, &a.mime, &a.name)),
        }
    }

    /// The JSON role of the row; `""` for a plain message. `replies` is how many shown
    /// messages answer in the thread this message roots.
    pub fn json(&self, replies: usize) -> String {
        if !self.mentions_me
            && self.thread_root.is_none()
            && self.poll.is_none()
            && replies == 0
            && !self.no_edit
        {
            return String::new();
        }
        let mut v = json!({"mentionsMe": self.mentions_me, "replies": replies});
        if self.no_edit {
            v["editable"] = json!(false);
        }
        if let Some(r) = &self.thread_root {
            v["threadRoot"] = json!(r);
        }
        if let Some(p) = &self.poll {
            v["poll"] = poll_json(p);
        }
        v.to_string()
    }
}

/// How many messages of `list` answer in the thread of each root.
pub fn reply_counts(list: &[Msg]) -> HashMap<String, usize> {
    let mut out: HashMap<String, usize> = HashMap::new();
    for m in list {
        if let Some(r) = &m.convo.thread_root {
            *out.entry(r.clone()).or_insert(0) += 1;
        }
    }
    out
}

/// The poll as it is once the own vote is exactly `options`; `None` when that vote is not
/// possible (the poll is closed, too many answers, an option that is not there).
pub fn voted(poll: &Poll, options: &[String]) -> Option<Poll> {
    if poll.closed
        || (options.len() > 1 && !poll.multiple)
        || options
            .iter()
            .any(|o| !poll.options.iter().any(|p| p.id == *o))
    {
        return None;
    }
    let mut after = poll.clone();
    for o in &mut after.options {
        let now = options.contains(&o.id);
        if now && !o.mine {
            o.votes = o.votes.saturating_add(1);
        } else if !now && o.mine {
            o.votes = o.votes.saturating_sub(1);
        }
        o.mine = now;
    }
    Some(after)
}

impl State {
    /// What the "@ me" list needs of a conversation: its title, whether it is muted, and the
    /// area of its account. `None` when the account is gone or blocked.
    pub fn convo_line(&self, key: &str, conversation: &str) -> Option<(String, bool, String)> {
        let slot = self
            .slot(key)
            .filter(|s| s.state != super::AccState::Blocked)?;
        let area = slot.meta.area.clone().unwrap_or_default();
        Some(
            slot.conversations
                .iter()
                .find(|c| c.id.0 == conversation)
                .map_or((String::new(), false, area.clone()), |c| {
                    (self.display_title(c), c.muted, area)
                }),
        )
    }

    /// Whether the person works in this conversation now (it is open in the focused pane).
    pub fn convo_reading(&self, key: &str, conversation: &str) -> bool {
        self.reading(&conv_key(key, conversation))
    }

    /// The shown messages of a conversation (either pane or a window), oldest first.
    pub fn convo_shown(&self, key: &str, conversation: &str) -> Option<&[Msg]> {
        let ck = conv_key(key, conversation);
        if self.selected.as_ref().is_some_and(|s| s.key == ck) {
            Some(&self.messages)
        } else if let Some(p) = self.second.as_ref().filter(|p| p.sel.key == ck) {
            Some(&p.messages)
        } else {
            self.win_by_key(&ck).map(|w| w.pane.messages.as_slice())
        }
    }

    /// The thread panel: the root and the shown messages that answer in it, oldest first, as
    /// `{accountId, convId, rootId, root, replies, count}`. `root` is `null` while the root is
    /// not among the shown messages (an old message the history has not loaded).
    pub fn convo_thread_json(&self, key: &str, conversation: &str, root: &str) -> String {
        let shown = self.convo_shown(key, conversation).unwrap_or(&[]);
        let row = |m: &Msg| {
            json!({
                "id": m.id, "sender": m.sender, "text": m.text, "html": m.html,
                "sentAtMs": m.sent_at_ms, "fromMe": m.from_me, "pending": m.pending,
                "failed": m.failed, "edited": m.edited, "deleted": m.deleted,
            })
        };
        let replies: Vec<Value> = shown
            .iter()
            .filter(|m| m.convo.thread_root.as_deref() == Some(root))
            .map(row)
            .collect();
        json!({
            "accountId": key, "convId": conversation, "rootId": root,
            "root": shown.iter().find(|m| m.id == root).map(row),
            "count": replies.len(), "replies": replies,
        })
        .to_string()
    }

    /// Marks a message just sent (still pending) as an answer in a thread, so the panel shows
    /// it at once.
    pub fn convo_mark_thread(&mut self, local_id: &str, root: &str) {
        let mark = |list: &mut Vec<Msg>| {
            if let Some(m) = list.iter_mut().find(|m| m.id == local_id) {
                m.convo.thread_root = Some(root.to_string());
            }
        };
        mark(&mut self.messages);
        if let Some(p) = self.second.as_mut() {
            mark(&mut p.messages);
        }
        for w in &mut self.wins.list {
            mark(&mut w.pane.messages);
        }
    }

    /// Runs `f` on every shown list of the conversation (both panes and a window may show it).
    fn convo_each(&mut self, key: &str, conversation: &str, mut f: impl FnMut(&mut Msg)) {
        let ck = conv_key(key, conversation);
        if self.selected.as_ref().is_some_and(|s| s.key == ck) {
            self.messages.iter_mut().for_each(&mut f);
        }
        if let Some(p) = self.second.as_mut().filter(|p| p.sel.key == ck) {
            p.messages.iter_mut().for_each(&mut f);
        }
        if let Some(w) = self.win_by_key_mut(&ck) {
            w.pane.messages.iter_mut().for_each(&mut f);
        }
    }

    /// The poll of a shown message as the service tells it now.
    pub fn convo_set_poll(&mut self, key: &str, conversation: &str, id: &str, poll: &Poll) {
        self.convo_each(key, conversation, |m| {
            if m.id == id && m.convo.poll.is_some() {
                m.convo.poll = Some(poll.clone());
            }
        });
    }

    /// The own vote as it will be once the service confirms it (the event that follows
    /// replaces it). Returns the poll as it was, to put back when the vote fails; `None` when
    /// there is nothing to vote on.
    pub fn convo_vote_local(
        &mut self,
        key: &str,
        conversation: &str,
        id: &str,
        options: &[String],
    ) -> Option<Poll> {
        let before = self
            .convo_message(key, conversation, id)?
            .convo
            .poll
            .clone()?;
        let after = voted(&before, options)?;
        self.convo_set_poll(key, conversation, id, &after);
        Some(before)
    }

    /// A shown message of a conversation.
    pub fn convo_message(&self, key: &str, conversation: &str, id: &str) -> Option<&Msg> {
        self.convo_shown(key, conversation)?
            .iter()
            .find(|m| m.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::{MessageId, PollOption};

    fn poll() -> Poll {
        Poll {
            question: "Lunch?".into(),
            options: vec![
                PollOption {
                    id: "1".into(),
                    text: "Soup".into(),
                    votes: 2,
                    mine: true,
                },
                PollOption {
                    id: "2".into(),
                    text: "Salad".into(),
                    votes: 1,
                    mine: false,
                },
            ],
            multiple: false,
            closed: false,
        }
    }

    #[test]
    fn the_stand_in_of_a_message_too_large_to_transfer_is_not_editable() {
        let m = Msg::from_message(&Message {
            text: whinchat_ipc::wire::STAND_IN_TEXT.into(),
            from_me: true,
            ..Message::default()
        });
        assert!(m.convo.no_edit);
        assert!(m.convo.json(0).contains(r#""editable":false"#));
    }

    #[test]
    fn the_vote_total_stops_at_the_largest_count_instead_of_wrapping() {
        let mut p = poll();
        p.options[0].votes = u32::MAX;
        assert_eq!(poll_json(&p)["total"], u32::MAX);
    }

    #[test]
    fn a_plain_message_has_no_json_and_the_features_show() {
        let plain = Msg::from_message(&Message::default());
        assert_eq!(plain.convo.json(0), "");
        let m = Message {
            mentions_me: true,
            thread_root: Some(MessageId("r".into())),
            poll: Some(poll()),
            ..Message::default()
        };
        let v: Value = serde_json::from_str(&Msg::from_message(&m).convo.json(0)).unwrap();
        assert_eq!(v["mentionsMe"], true);
        assert_eq!(v["threadRoot"], "r");
        assert_eq!(v["poll"]["total"], 3);
        assert_eq!(v["poll"]["options"][0]["mine"], true);
        // A root shows how many answers it has.
        let v: Value = serde_json::from_str(&plain.convo.json(3)).unwrap();
        assert_eq!(v["replies"], 3);
    }

    #[test]
    fn own_and_deleted_messages_never_mention_me_and_an_empty_root_is_none() {
        let own = Message {
            mentions_me: true,
            from_me: true,
            ..Message::default()
        };
        assert!(!Msg::from_message(&own).convo.mentions_me);
        let gone = Message {
            mentions_me: true,
            deleted: true,
            poll: Some(poll()),
            thread_root: Some(MessageId(String::new())),
            ..Message::default()
        };
        let b = Msg::from_message(&gone).convo;
        assert!(!b.mentions_me && b.poll.is_none() && b.thread_root.is_none());
    }

    #[test]
    fn a_local_vote_moves_the_counts() {
        let ids = |xs: &[&str]| xs.iter().map(ToString::to_string).collect::<Vec<_>>();
        let counts = |p: &Poll| {
            p.options
                .iter()
                .map(|o| (o.votes, o.mine))
                .collect::<Vec<_>>()
        };
        let p = voted(&poll(), &ids(&["2"])).unwrap();
        assert_eq!(counts(&p), [(1, false), (2, true)]);
        // Changing the vote, withdrawing it.
        assert_eq!(
            counts(&voted(&p, &ids(&["1"])).unwrap()),
            [(2, true), (1, false)]
        );
        assert_eq!(counts(&voted(&p, &[]).unwrap()), [(1, false), (1, false)]);
        // Nothing to vote on: two answers to a single-choice poll, no such option, a closed poll.
        assert!(voted(&poll(), &ids(&["1", "2"])).is_none());
        assert!(voted(&poll(), &ids(&["9"])).is_none());
        let mut closed = poll();
        closed.closed = true;
        assert!(voted(&closed, &ids(&["1"])).is_none());
        let mut many = poll();
        many.multiple = true;
        assert_eq!(
            counts(&voted(&many, &ids(&["1", "2"])).unwrap()),
            [(2, true), (2, true)]
        );
    }

    #[test]
    fn replies_are_counted_per_root() {
        let reply = |root: &str| Msg {
            convo: ConvoBits {
                thread_root: Some(root.into()),
                ..ConvoBits::default()
            },
            ..Msg::default()
        };
        let list = [reply("a"), reply("a"), reply("b"), Msg::default()];
        let c = reply_counts(&list);
        assert_eq!((c["a"], c["b"], c.len()), (2, 1, 2));
    }
}
