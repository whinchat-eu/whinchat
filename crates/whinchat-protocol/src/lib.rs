//! Backend-independent protocol layer.
//!
//! A service backend implements [`Backend`]; the interface only ever talks
//! to this trait and never to a concrete service.

use std::future::Future;

pub mod i18n;

/// Opaque identifier of an account, unique within one backend.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AccountId(pub String);

/// Opaque identifier of a conversation (direct chat, group chat or channel).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ConversationId(pub String);

/// Opaque identifier of a message, unique within its conversation.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MessageId(pub String);

/// A signed-in or known account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: AccountId,
    pub display_name: String,
}

/// A conversation the account takes part in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    pub id: ConversationId,
    pub title: String,
}

/// A single message. `body` is plain text; backends sanitise markup before
/// they hand a message over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: MessageId,
    pub conversation: ConversationId,
    pub sender: AccountId,
    pub body: String,
    /// Milliseconds since the Unix epoch.
    pub sent_at_ms: i64,
}

/// Availability of an account as shown to other people.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Available,
    Busy,
    Away,
    DoNotDisturb,
    Offline,
    Unknown,
}

/// What a service backend has to provide.
pub trait Backend {
    /// Error type of the backend. Must not contain credentials or tokens.
    type Error: std::error::Error + Send + Sync + 'static;

    /// The signed-in account.
    fn account(&self) -> impl Future<Output = Result<Account, Self::Error>> + Send;

    /// Conversations of the signed-in account.
    fn conversations(&self) -> impl Future<Output = Result<Vec<Conversation>, Self::Error>> + Send;

    /// Messages of one conversation, oldest first.
    fn messages(
        &self,
        conversation: &ConversationId,
    ) -> impl Future<Output = Result<Vec<Message>, Self::Error>> + Send;

    /// Sends a plain-text message and returns the stored message.
    fn send_message(
        &self,
        conversation: &ConversationId,
        body: &str,
    ) -> impl Future<Output = Result<Message, Self::Error>> + Send;

    /// Current presence of an account.
    fn presence(
        &self,
        account: &AccountId,
    ) -> impl Future<Output = Result<Presence, Self::Error>> + Send;
}
