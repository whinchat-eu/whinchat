//! What a backend reports on its own.

use crate::calendar::CalendarId;
use crate::model::{
    AccountId, ConversationId, Message, MessageId, Poll, Presence, Reaction, Sender,
};
use crate::privacy::TrafficRecord;
use crate::verification::VerificationInfo;

/// State of the live connection to the service.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConnectionState {
    /// Connected; messages sent in the meantime are replayed.
    Connected,
    /// The connection broke; the backend tries again by itself.
    Reconnecting,
}

/// An event from the live connection.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    Connection(ConnectionState),
    /// A message arrived in a conversation.
    Message(Message),
    /// A message was edited; carries its new state (`edited` is set).
    MessageEdited(Message),
    /// A message was deleted.
    MessageDeleted {
        conversation: ConversationId,
        message: MessageId,
    },
    /// The reactions of a message changed; `reactions` is the new full list.
    ReactionsChanged {
        conversation: ConversationId,
        message: MessageId,
        reactions: Vec<Reaction>,
    },
    /// Events of a calendar changed (or of any, when `calendar` is `None`);
    /// the interface fetches the range it shows again.
    CalendarChanged {
        calendar: Option<CalendarId>,
    },
    /// Someone's availability changed.
    Presence {
        account: AccountId,
        presence: Presence,
    },
    /// The unread count of a conversation changed (read elsewhere, or new
    /// messages); `count` is the new total.
    Unread {
        conversation: ConversationId,
        count: u32,
    },
    /// Someone starts or stops typing in a conversation.
    Typing {
        conversation: ConversationId,
        sender: Sender,
        active: bool,
    },
    /// A verification of keys changed its state (see `docs/backend-contract.md`).
    Verification(VerificationInfo),
    /// The backend opened an outgoing connection (for the local log).
    Traffic(TrafficRecord),
    /// The pinned messages of a conversation changed; `pinned` is the new full list,
    /// newest pin last (`Capabilities::pins`).
    PinsChanged {
        conversation: ConversationId,
        pinned: Vec<MessageId>,
    },
    /// A poll got votes or was closed; `poll` is its new full state
    /// (`Capabilities::polls`).
    PollChanged {
        conversation: ConversationId,
        message: MessageId,
        poll: Poll,
    },
    /// Something about a call (`Capabilities::call_audio`): somebody rings, the other end
    /// changed it, a signalling message for the media process arrived.
    Call(crate::calls::CallEvent),
}
