//! What a backend reports on its own.

use crate::model::{AccountId, Message, Presence};

/// State of the live connection to the service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConnectionState {
    /// Connected; messages sent in the meantime are replayed.
    Connected,
    /// The connection broke; the backend tries again by itself.
    Reconnecting,
}

/// An event from the live connection.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    Connection(ConnectionState),
    /// A message arrived (or was edited) in a conversation.
    Message(Message),
    /// Someone's availability changed.
    Presence {
        account: AccountId,
        presence: Presence,
    },
}
