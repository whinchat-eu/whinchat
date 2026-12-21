//! Polls: `sendMessage` with `inputMessagePoll`, `setPollAnswer` and `stopPoll`. The counts
//! come back as `updatePoll` (see `Core::update`). The question and the options go out as
//! plain strings, the shape of TDLib 1.8.21 and later up to the one before 1.8.46; a newer
//! TDLib that wants formatted text refuses it with its own error.

use std::sync::Arc;

use serde_json::json;
use whinchat_protocol::{AccountId, ConversationId, ErrorKind, MessageId, NewPoll, Poll, Result};

use super::{Core, chat_id, decode, message_id, word};

impl Core {
    /// Sends a poll. Anonymous: nobody sees who voted for what (Telegram's rule for
    /// channels, and the one that tells nothing about people elsewhere). One answer, or
    /// several when `multiple`.
    pub async fn create_poll(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        poll: &NewPoll,
    ) -> Result<()> {
        self.ready(account).await?;
        let chat = chat_id(conversation)?;
        if !poll.is_valid() {
            return Err(word(ErrorKind::InvalidInput, "This is not a poll"));
        }
        let options: Vec<&str> = poll.options.iter().map(|o| o.trim()).collect();
        let request = json!({"@type": "sendMessage", "chat_id": chat,
            "input_message_content": {"@type": "inputMessagePoll",
                "question": poll.question.trim(), "options": options, "is_anonymous": true,
                "type": {"@type": "pollTypeRegular", "allow_multiple_answers": poll.multiple},
                "open_period": 0, "close_date": 0, "is_closed": false}});
        self.deliver(request, self.env.timing.confirm).await?;
        Ok(())
    }

    /// The poll of a message, as Telegram holds it now.
    async fn poll_of(&self, chat: i64, message: i64) -> Result<Poll> {
        let m = self
            .call(json!({"@type": "getMessage", "chat_id": chat, "message_id": message}))
            .await?;
        decode::poll(&m["content"]["poll"])
            .filter(|_| decode::poll_id(&m["content"]).is_some())
            .ok_or_else(|| word(ErrorKind::NotFound, "No such poll"))
    }

    /// Sets the vote to exactly `options`; none withdraws it.
    pub async fn vote_poll(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        message: &MessageId,
        options: &[String],
    ) -> Result<()> {
        self.ready(account).await?;
        let (chat, id) = (chat_id(conversation)?, message_id(message)?);
        let poll = self.poll_of(chat, id).await?;
        if poll.closed {
            return Err(word(ErrorKind::Conflict, "The poll is closed"));
        }
        let mut picked: Vec<usize> = Vec::new();
        for o in options {
            let i = o
                .parse::<usize>()
                .ok()
                .filter(|i| *i < poll.options.len())
                .ok_or_else(|| word(ErrorKind::InvalidInput, "No such option"))?;
            if !picked.contains(&i) {
                picked.push(i);
            }
        }
        if picked.len() > 1 && !poll.multiple {
            return Err(word(ErrorKind::InvalidInput, "The poll takes one answer"));
        }
        self.call(
            json!({"@type": "setPollAnswer", "chat_id": chat, "message_id": id,
            "option_ids": picked}),
        )
        .await?;
        Ok(())
    }

    /// Stops a poll of the account; Telegram refuses the poll of somebody else.
    pub async fn close_poll(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        message: &MessageId,
    ) -> Result<()> {
        self.ready(account).await?;
        let (chat, id) = (chat_id(conversation)?, message_id(message)?);
        if self.poll_of(chat, id).await?.closed {
            return Ok(());
        }
        self.call(json!({"@type": "stopPoll", "chat_id": chat, "message_id": id}))
            .await?;
        Ok(())
    }
}
