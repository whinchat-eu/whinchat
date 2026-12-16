//! The data every backend hands to an interface.

use std::fmt;

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub String);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
    };
}

id_type!(
    /// Opaque identifier of an account, unique within one backend.
    AccountId
);
id_type!(
    /// Opaque identifier of a conversation, unique within one backend.
    ConversationId
);
id_type!(
    /// Opaque identifier of a message, unique within its conversation.
    MessageId
);

/// The kind of an account.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AccountKind {
    /// An account of an organisation (work or school).
    Work,
    /// A private account.
    Personal,
}

/// An account that is signed in on this device.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: AccountId,
    pub display_name: String,
    pub kind: AccountKind,
    /// The account this process works with.
    pub active: bool,
}

/// What a conversation is.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConversationKind {
    /// A chat with one other person.
    Direct,
    /// A chat with several people.
    Group,
    /// A channel of a team or community.
    Channel,
    /// The notes to oneself.
    Notes,
}

/// A conversation the account takes part in.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    pub id: ConversationId,
    pub title: String,
    pub kind: ConversationKind,
    /// Milliseconds since the Unix epoch, when known.
    pub last_activity_ms: Option<i64>,
    /// A short text of the latest message, when known.
    pub preview: Option<String>,
    pub muted: bool,
    /// Messages the person has not read yet.
    pub unread: u32,
}

/// Who wrote a message.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Sender {
    pub id: Option<AccountId>,
    pub name: String,
}

/// A message as plain text.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: MessageId,
    pub conversation: ConversationId,
    pub sender: Sender,
    pub text: String,
    /// Milliseconds since the Unix epoch, when known.
    pub sent_at_ms: Option<i64>,
    /// Names of attached files.
    pub attachments: Vec<String>,
    /// Written by the signed-in account.
    pub from_me: bool,
}

/// Availability of an account as shown to other people.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Presence {
    Available,
    Busy,
    DoNotDisturb,
    Away,
    BeRightBack,
    Offline,
    Unknown,
}

/// How a person signs in.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SignInMethod {
    /// A code is typed on the service's page; works on any device.
    DeviceCode,
    /// The service's page is opened in a browser and its return address is
    /// handed back.
    Browser,
}

/// What a person has to do to finish a sign-in.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SignInPrompt {
    /// Names the sign-in at the backend.
    pub id: u64,
    pub method: SignInMethod,
    /// The page to open.
    pub url: String,
    /// The code to type there (device code only).
    pub user_code: Option<String>,
    /// How long the prompt stays valid, when known.
    pub expires_in_secs: Option<u64>,
    /// The interface has to pass the address the browser ended on to
    /// `complete_sign_in`.
    pub needs_response: bool,
}

/// What a backend can do. An interface hides what a backend lacks; the
/// default offers nothing.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub calendar: bool,
    pub calls: bool,
    pub reactions: bool,
    pub attachments: bool,
    pub read_receipts: bool,
    pub typing_indicator: bool,
    pub presence: bool,
    /// The service resolves link previews (a feature that can be switched off).
    pub link_previews: bool,
}
