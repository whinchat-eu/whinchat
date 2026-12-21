//! Pinned messages: `pinChatMessage`, `unpinChatMessage` and the list by the filter
//! `searchMessagesFilterPinned`. Telegram does not push a list of pins, so the interface asks
//! again after its own change and when a conversation is opened.

use std::sync::Arc;

use serde_json::json;
use whinchat_protocol::{AccountId, ConversationId, Message, MessageId, Result};

use super::{Core, MAX_PINS, chat_id, message_id};

impl Core {
    /// Pins a message for everyone in the chat, without a notification, or takes the pin away.
    /// Who may do it is Telegram's rule (in a group an administrator); a refusal is the error.
    pub async fn pin(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        message: &MessageId,
        pin: bool,
    ) -> Result<()> {
        self.ready(account).await?;
        let (chat, id) = (chat_id(conversation)?, message_id(message)?);
        let request = if pin {
            json!({"@type": "pinChatMessage", "chat_id": chat, "message_id": id,
                "disable_notification": true, "only_for_self": false})
        } else {
            json!({"@type": "unpinChatMessage", "chat_id": chat, "message_id": id})
        };
        self.call(request).await?;
        Ok(())
    }

    /// The pinned messages of a chat, oldest first, at most [`MAX_PINS`].
    pub async fn pinned(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
    ) -> Result<Vec<Message>> {
        self.ready(account).await?;
        let chat = chat_id(conversation)?;
        let found = self
            .call(
                json!({"@type": "searchChatMessages", "chat_id": chat, "query": "",
                "from_message_id": 0, "offset": 0, "limit": MAX_PINS,
                "filter": {"@type": "searchMessagesFilterPinned"}}),
            )
            .await?;
        let mut st = self.st();
        let mut out: Vec<Message> = found["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_PINS)
            .filter_map(|m| Self::convert(&mut st, m))
            .collect();
        // TDLib lists the newest first.
        out.sort_by_key(|m| m.id.0.parse::<i64>().unwrap_or(0));
        Ok(out)
    }
}
