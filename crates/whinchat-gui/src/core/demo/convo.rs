//! The demo account's pinned messages, threads and polls (`Capabilities::pins`, `threads`,
//! `polls`), in memory.

use whinchat_protocol::{
    ConversationId, Error, ErrorKind, Event, Message, MessageId, NewPoll, OutgoingMessage, Poll,
    PollOption, Result,
};

use super::{Shared, lock};

/// The most pinned messages one demo conversation holds (as in the Matrix backend).
const MAX_PINS: usize = 50;

/// What the seeded conversations show: two pinned messages in the second one (the list of pins
/// has something to list).
pub(super) fn seeded_pins(messages: &[Message], index: usize) -> Vec<MessageId> {
    match (index, messages.get(2), messages.get(5)) {
        (1, Some(a), Some(b)) => vec![a.id.clone(), b.id.clone()],
        _ => Vec::new(),
    }
}

/// A thread in the fifth conversation: the answers of two messages to the third.
pub(super) fn seed_thread(messages: &mut [Message]) {
    if messages.len() >= 8 {
        let root = messages[3].id.clone();
        messages[5].thread_root = Some(root.clone());
        messages[6].thread_root = Some(root);
    }
}

/// A poll in the third conversation (`c2`): the fifth message asks where to have lunch.
pub(super) fn seed_poll(messages: &mut [Message]) {
    if let Some(m) = messages.get_mut(4) {
        let option = |i: usize, text: &str, votes: u32| PollOption {
            id: i.to_string(),
            text: text.to_string(),
            votes,
            mine: false,
        };
        m.text = "Where do we go for lunch?".into();
        m.attachments.clear();
        m.attachment_info.clear();
        m.poll = Some(Poll {
            question: m.text.clone(),
            options: vec![
                option(0, "Soup", 2),
                option(1, "Pizza", 1),
                option(2, "Salad", 0),
            ],
            multiple: false,
            closed: false,
        });
    }
}

impl Shared {
    /// An own message with a poll. The message reaches the interface through the event stream,
    /// like a message of a real service.
    pub(super) fn create_poll(&self, conversation: &ConversationId, poll: &NewPoll) -> Result<()> {
        if !poll.is_valid() {
            return Err(Error::new(ErrorKind::InvalidInput, "not a poll"));
        }
        self.push_own(conversation, |m, _| {
            m.text = poll.question.trim().to_string();
            m.poll = Some(Poll {
                question: m.text.clone(),
                options: poll
                    .options
                    .iter()
                    .enumerate()
                    .map(|(i, o)| PollOption {
                        id: i.to_string(),
                        text: o.trim().to_string(),
                        votes: 0,
                        mine: false,
                    })
                    .collect(),
                multiple: poll.multiple,
                closed: false,
            });
        })?;
        let mut d = lock(&self.data);
        let sent = d
            .convs
            .iter()
            .find(|c| c.info.id == *conversation)
            .and_then(|c| c.messages.last().cloned());
        d.outbox.extend(sent.map(Event::Message));
        Ok(())
    }

    /// Sets the own vote to exactly `options`; the new state is told as an event.
    pub(super) fn vote_poll(
        &self,
        conversation: &ConversationId,
        message: &MessageId,
        options: &[String],
    ) -> Result<()> {
        let mut d = lock(&self.data);
        Self::require_sign_in(&d)?;
        let m = Self::find(&mut d, conversation, message)?;
        let poll = m
            .poll
            .as_mut()
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such poll"))?;
        if poll.closed {
            return Err(Error::new(ErrorKind::Conflict, "the poll is closed"));
        }
        let mut picked: Vec<&str> = options.iter().map(String::as_str).collect();
        picked.dedup();
        if picked.len() > 1 && !poll.multiple {
            return Err(Error::new(ErrorKind::InvalidInput, "one answer only"));
        }
        if picked
            .iter()
            .any(|p| !poll.options.iter().any(|o| o.id == *p))
        {
            return Err(Error::new(ErrorKind::InvalidInput, "no such option"));
        }
        for o in &mut poll.options {
            let now = picked.contains(&o.id.as_str());
            if now && !o.mine {
                o.votes += 1;
            } else if !now && o.mine {
                o.votes = o.votes.saturating_sub(1);
            }
            o.mine = now;
        }
        let event = Event::PollChanged {
            conversation: conversation.clone(),
            message: message.clone(),
            poll: poll.clone(),
        };
        d.outbox.push(event);
        Ok(())
    }

    /// Closes a poll; the votes stay. Only an own poll can be closed.
    pub(super) fn close_poll(
        &self,
        conversation: &ConversationId,
        message: &MessageId,
    ) -> Result<()> {
        let mut d = lock(&self.data);
        Self::require_sign_in(&d)?;
        let m = Self::find(&mut d, conversation, message)?;
        if !m.from_me {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "only the author closes a poll",
            ));
        }
        let poll = m
            .poll
            .as_mut()
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such poll"))?;
        poll.closed = true;
        let event = Event::PollChanged {
            conversation: conversation.clone(),
            message: message.clone(),
            poll: poll.clone(),
        };
        d.outbox.push(event);
        Ok(())
    }

    /// Pins or unpins a message that is there; pinning twice or unpinning a message that is
    /// not pinned changes nothing.
    pub(super) fn pin(
        &self,
        conversation: &ConversationId,
        message: &MessageId,
        pin: bool,
    ) -> Result<()> {
        let mut d = lock(&self.data);
        Self::require_sign_in(&d)?;
        let conv = d
            .convs
            .iter_mut()
            .find(|c| c.info.id == *conversation)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such conversation"))?;
        if !conv.messages.iter().any(|m| m.id == *message && !m.deleted) {
            return Err(Error::new(ErrorKind::NotFound, "no such message"));
        }
        let at = conv.pins.iter().position(|p| p == message);
        match (pin, at) {
            (true, None) if conv.pins.len() >= MAX_PINS => {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "too many pinned messages",
                ));
            }
            (true, None) => conv.pins.push(message.clone()),
            (false, Some(i)) => {
                conv.pins.remove(i);
            }
            _ => {}
        }
        Ok(())
    }

    /// The pinned messages that still exist, oldest pin first.
    pub(super) fn pinned(&self, conversation: &ConversationId) -> Result<Vec<Message>> {
        let d = lock(&self.data);
        Self::require_sign_in(&d)?;
        let conv = d
            .convs
            .iter()
            .find(|c| c.info.id == *conversation)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such conversation"))?;
        Ok(conv
            .pins
            .iter()
            .filter_map(|id| conv.messages.iter().find(|m| m.id == *id && !m.deleted))
            .cloned()
            .collect())
    }

    /// An own message that answers in the thread of `root`.
    pub(super) fn send_in_thread(
        &self,
        conversation: &ConversationId,
        root: &MessageId,
        message: &OutgoingMessage,
    ) -> Result<()> {
        if message.text.trim().is_empty() {
            return Err(Error::new(ErrorKind::InvalidInput, "empty message"));
        }
        {
            let mut d = lock(&self.data);
            let exists = Self::find(&mut d, conversation, root).is_ok();
            if !exists {
                return Err(Error::new(ErrorKind::NotFound, "no such message"));
            }
        }
        self.push_own(conversation, |m, _| {
            m.text.clone_from(&message.text);
            m.mentions.clone_from(&message.mentions);
            m.thread_root = Some(root.clone());
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures::StreamExt;
    use whinchat_protocol::{AccountId, Backend};

    use super::super::{DemoBackend, SPECS};
    use super::*;

    fn demo() -> DemoBackend {
        DemoBackend::with_timing(
            &SPECS[0],
            SPECS[0].profile,
            true,
            Duration::ZERO,
            Duration::from_millis(5),
        )
    }

    fn acct() -> AccountId {
        AccountId("demo-alpha-account".into())
    }

    #[test]
    fn the_account_offers_pins_threads_and_polls() {
        let c = demo().capabilities();
        assert!(c.pins && c.threads && c.polls);
    }

    fn two() -> NewPoll {
        NewPoll {
            question: "Tea or coffee?".into(),
            options: vec!["Tea".into(), "Coffee".into()],
            multiple: false,
        }
    }

    async fn poll_message(b: &DemoBackend, conv: &ConversationId) -> Message {
        b.messages(&acct(), conv, 100)
            .await
            .unwrap()
            .into_iter()
            .rev()
            .find(|m| m.poll.is_some())
            .expect("a poll")
    }

    #[tokio::test]
    async fn a_poll_is_seeded_and_votes_move_between_options() {
        let b = demo();
        let conv = ConversationId("c2".into());
        let m = poll_message(&b, &conv).await;
        let v = |xs: &[&str]| xs.iter().map(ToString::to_string).collect::<Vec<_>>();
        b.vote_poll(&acct(), &conv, &m.id, &v(&["0"]))
            .await
            .unwrap();
        let p = poll_message(&b, &conv).await.poll.unwrap();
        assert_eq!(
            p.options
                .iter()
                .map(|o| (o.votes, o.mine))
                .collect::<Vec<_>>(),
            [(3, true), (1, false), (0, false)]
        );
        b.vote_poll(&acct(), &conv, &m.id, &v(&["2"]))
            .await
            .unwrap();
        let p = poll_message(&b, &conv).await.poll.unwrap();
        assert_eq!(
            p.options
                .iter()
                .map(|o| (o.votes, o.mine))
                .collect::<Vec<_>>(),
            [(2, false), (1, false), (1, true)]
        );
        b.vote_poll(&acct(), &conv, &m.id, &[]).await.unwrap();
        let p = poll_message(&b, &conv).await.poll.unwrap();
        assert!(p.options.iter().all(|o| !o.mine));
        assert_eq!(p.options.iter().map(|o| o.votes).sum::<u32>(), 3);
        // Two answers to a single-choice poll, an option that is not there.
        let e = b.vote_poll(&acct(), &conv, &m.id, &v(&["0", "1"])).await;
        assert_eq!(e.unwrap_err().kind(), ErrorKind::InvalidInput);
        let e = b.vote_poll(&acct(), &conv, &m.id, &v(&["9"])).await;
        assert_eq!(e.unwrap_err().kind(), ErrorKind::InvalidInput);
        // A message without a poll.
        let plain = b.messages(&acct(), &conv, 100).await.unwrap()[0].id.clone();
        let e = b.vote_poll(&acct(), &conv, &plain, &v(&["0"])).await;
        assert_eq!(e.unwrap_err().kind(), ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn an_own_poll_arrives_through_the_stream_and_can_be_closed() {
        let b = demo();
        let conv = ConversationId("c2".into());
        let mut s = b.events(&acct()).await.unwrap();
        b.create_poll(&acct(), &conv, &two()).await.unwrap();
        let sent = loop {
            if let Some(Event::Message(m)) = s.next().await
                && m.from_me
                && m.poll.is_some()
            {
                break m;
            }
        };
        assert_eq!(sent.text, "Tea or coffee?");
        let p = sent.poll.clone().unwrap();
        assert_eq!(
            p.options
                .iter()
                .map(|o| o.text.as_str())
                .collect::<Vec<_>>(),
            ["Tea", "Coffee"]
        );
        b.close_poll(&acct(), &conv, &sent.id).await.unwrap();
        let closed = loop {
            if let Some(Event::PollChanged { message, poll, .. }) = s.next().await
                && message == sent.id
            {
                break poll;
            }
        };
        assert!(closed.closed);
        let e = b
            .vote_poll(&acct(), &conv, &sent.id, &["0".to_string()])
            .await;
        assert_eq!(e.unwrap_err().kind(), ErrorKind::Conflict);
    }

    #[tokio::test]
    async fn an_invalid_poll_is_refused_and_only_the_author_closes_one() {
        let b = demo();
        let conv = ConversationId("c2".into());
        let mut bad = two();
        bad.options.truncate(1);
        let e = b.create_poll(&acct(), &conv, &bad).await;
        assert_eq!(e.unwrap_err().kind(), ErrorKind::InvalidInput);
        let e = b
            .create_poll(&acct(), &ConversationId("nope".into()), &two())
            .await;
        assert_eq!(e.unwrap_err().kind(), ErrorKind::NotFound);
        let theirs = poll_message(&b, &conv).await;
        let e = b.close_poll(&acct(), &conv, &theirs.id).await;
        assert_eq!(e.unwrap_err().kind(), ErrorKind::PermissionDenied);
    }

    #[tokio::test]
    async fn pins_are_listed_oldest_first_and_pinning_twice_changes_nothing() {
        let b = demo();
        let conv = ConversationId("c1".into());
        let seeded = b.list_pinned(&acct(), &conv).await.unwrap();
        assert_eq!(seeded.len(), 2, "the seeded pins");
        let all = b.messages(&acct(), &conv, 100).await.unwrap();
        let other = all[4].id.clone();
        b.pin_message(&acct(), &conv, &other).await.unwrap();
        b.pin_message(&acct(), &conv, &other).await.unwrap();
        let pins = b.list_pinned(&acct(), &conv).await.unwrap();
        assert_eq!(pins.len(), 3);
        assert_eq!(pins[0].id, seeded[0].id);
        assert_eq!(pins[2].id, other);
        b.unpin_message(&acct(), &conv, &other).await.unwrap();
        b.unpin_message(&acct(), &conv, &other).await.unwrap();
        assert_eq!(b.list_pinned(&acct(), &conv).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_missing_message_or_conversation_cannot_be_pinned() {
        let b = demo();
        let conv = ConversationId("c1".into());
        let err = b
            .pin_message(&acct(), &conv, &MessageId("nope".into()))
            .await
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound);
        let err = b
            .pin_message(
                &acct(),
                &ConversationId("nope".into()),
                &MessageId("m1-0".into()),
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound);
        let err = b
            .list_pinned(&acct(), &ConversationId("nope".into()))
            .await
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn a_deleted_message_drops_out_of_the_pins() {
        let b = demo();
        let conv = ConversationId("c1".into());
        let own = b
            .messages(&acct(), &conv, 100)
            .await
            .unwrap()
            .into_iter()
            .find(|m| m.from_me && !m.deleted)
            .unwrap();
        b.pin_message(&acct(), &conv, &own.id).await.unwrap();
        b.delete_message(&acct(), &conv, &own.id).await.unwrap();
        let pins = b.list_pinned(&acct(), &conv).await.unwrap();
        assert!(pins.iter().all(|m| m.id != own.id));
    }

    #[tokio::test]
    async fn the_thread_is_seeded_and_an_answer_joins_it() {
        let b = demo();
        let conv = ConversationId("c4".into());
        let all = b.messages(&acct(), &conv, 100).await.unwrap();
        let root = all[3].id.clone();
        let answers = all
            .iter()
            .filter(|m| m.thread_root.as_ref() == Some(&root))
            .count();
        assert_eq!(answers, 2);
        let out = OutgoingMessage {
            text: "in the thread".into(),
            ..OutgoingMessage::default()
        };
        b.send_in_thread(&acct(), &conv, &root, &out).await.unwrap();
        let last = b
            .messages(&acct(), &conv, 100)
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert!(last.from_me);
        assert_eq!(last.thread_root, Some(root.clone()));
        assert_eq!(last.text, "in the thread");
        // Not an empty text, not a root that is not there.
        let empty = OutgoingMessage::default();
        assert_eq!(
            b.send_in_thread(&acct(), &conv, &root, &empty)
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
        let err = b
            .send_in_thread(&acct(), &conv, &MessageId("nope".into()), &out)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound);
    }
}
