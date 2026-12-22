//! What the person does with polls: create, vote, close. The capability of the account is looked
//! at again for every call; the interface checks what it can (a closed poll, one answer only),
//! and so does the backend.

use std::sync::Arc;

use whinchat_protocol::{ConversationId, MessageId, NewPoll};

use super::super::Inner;

impl Inner {
    pub(in crate::core::hub) fn convo_poll_create(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        question: &str,
        options: &[String],
        multiple: bool,
    ) {
        let Some((instance, acct)) = self.convo_backend(account, |c| c.polls) else {
            return;
        };
        let poll = NewPoll {
            question: question.trim().to_string(),
            options: options.iter().map(|o| o.trim().to_string()).collect(),
            multiple,
        };
        if !poll.is_valid() {
            return self.update(|s| s.set_error(whinchat_protocol::ErrorKind::InvalidInput));
        }
        // The question and the answers would go out in the clear: a conversation that is meant
        // to be encrypted (or whose state is not known) gets no poll.
        let key = crate::core::state::conv_key(account, conversation);
        if !self.sends_plain(&key) {
            let reason = self.refusal(&key, "error-pgp-poll");
            return self.update(|s| s.set_error_key(reason));
        }
        let (inner, conv) = (self.clone(), ConversationId(conversation.to_string()));
        self.spawn(async move {
            if let Err(e) = instance.create_poll(&acct, &conv, &poll).await {
                inner.update(|s| s.set_error(e.kind()));
            }
        });
    }

    /// Sets the own vote to exactly `options`. The counts change at once; the service's own
    /// state replaces them (an event), and a refusal puts the old state back.
    pub(in crate::core::hub) fn convo_poll_vote(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        message: &str,
        options: &[String],
    ) {
        let Some((instance, acct)) = self.convo_backend(account, |c| c.polls) else {
            return;
        };
        let Some(before) =
            self.update(|s| s.convo_vote_local(account, conversation, message, options))
        else {
            return;
        };
        let (inner, account, conv, id, options) = (
            self.clone(),
            account.to_string(),
            ConversationId(conversation.to_string()),
            MessageId(message.to_string()),
            options.to_vec(),
        );
        self.spawn(async move {
            if let Err(e) = instance.vote_poll(&acct, &conv, &id, &options).await {
                inner.update(|s| {
                    s.convo_set_poll(&account, &conv.0, &id.0, &before);
                    s.set_error(e.kind());
                });
            }
        });
    }

    pub(in crate::core::hub) fn convo_poll_close(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        message: &str,
    ) {
        let Some((instance, acct)) = self.convo_backend(account, |c| c.polls) else {
            return;
        };
        // Only the author closes a poll: the button is theirs, the check is here too.
        if !self.read(|s| {
            s.convo_message(account, conversation, message)
                .is_some_and(|m| m.from_me && m.convo.poll.as_ref().is_some_and(|p| !p.closed))
        }) {
            return;
        }
        let (inner, conv, id) = (
            self.clone(),
            ConversationId(conversation.to_string()),
            MessageId(message.to_string()),
        );
        self.spawn(async move {
            if let Err(e) = instance.close_poll(&acct, &conv, &id).await {
                inner.update(|s| s.set_error(e.kind()));
            }
        });
    }
}
