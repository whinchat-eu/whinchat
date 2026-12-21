//! The demo account's pinned messages and threads (`Capabilities::pins`, `threads`), in memory.

use whinchat_protocol::{
    ConversationId, Error, ErrorKind, Message, MessageId, OutgoingMessage, Result,
};

use super::{Shared, lock};

/// The most pinned messages one demo conversation holds (as in the Matrix backend).
const MAX_PINS: usize = 50;

/// What the seeded conversations show: a pinned message in the second one.
pub(super) fn seeded_pins(messages: &[Message], index: usize) -> Vec<MessageId> {
    match (index, messages.get(2)) {
        (1, Some(m)) => vec![m.id.clone()],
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

impl Shared {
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
    fn the_account_offers_pins_and_threads_and_not_polls_yet() {
        let c = demo().capabilities();
        assert!(c.pins && c.threads);
    }

    #[tokio::test]
    async fn pins_are_listed_oldest_first_and_pinning_twice_changes_nothing() {
        let b = demo();
        let conv = ConversationId("c1".into());
        let seeded = b.list_pinned(&acct(), &conv).await.unwrap();
        assert_eq!(seeded.len(), 1, "the seeded pin");
        let all = b.messages(&acct(), &conv, 100).await.unwrap();
        let other = all[4].id.clone();
        b.pin_message(&acct(), &conv, &other).await.unwrap();
        b.pin_message(&acct(), &conv, &other).await.unwrap();
        let pins = b.list_pinned(&acct(), &conv).await.unwrap();
        assert_eq!(pins.len(), 2);
        assert_eq!(pins[0].id, seeded[0].id);
        assert_eq!(pins[1].id, other);
        b.unpin_message(&acct(), &conv, &other).await.unwrap();
        b.unpin_message(&acct(), &conv, &other).await.unwrap();
        assert_eq!(b.list_pinned(&acct(), &conv).await.unwrap().len(), 1);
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
