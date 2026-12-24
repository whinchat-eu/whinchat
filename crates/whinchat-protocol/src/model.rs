//! The data every backend hands to an interface.

use std::fmt;

use crate::attachment::Attachment;

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
    /// Opaque identifier of an attachment, unique within its conversation.
    AttachmentId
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
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Sender {
    pub id: Option<AccountId>,
    pub name: String,
}

/// A message as plain text. `Default` exists so that code builds one with
/// `..Default::default()` and stays valid when fields are added.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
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
    /// The attached files in detail (the names are also in `attachments`).
    #[serde(default)]
    pub attachment_info: Vec<Attachment>,
    /// Reactions, one entry per emoji.
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    /// The text was changed after it was sent.
    #[serde(default)]
    pub edited: bool,
    /// The message was deleted; `text` is empty. Backends that keep a
    /// tombstone report it so the interface can show "deleted".
    #[serde(default)]
    pub deleted: bool,
    /// The message this one answers (a quote).
    #[serde(default)]
    pub reply_to: Option<ReplyRef>,
    /// People mentioned in `text`.
    #[serde(default)]
    pub mentions: Vec<Mention>,
    /// The message mentions the signed-in account, as the service says it (an id in the
    /// message's mention data, never a guess from the text). Set by the backend that
    /// knows the own id; `false` when the service does not tell.
    #[serde(default)]
    pub mentions_me: bool,
    /// The root of the thread this message belongs to (`Capabilities::threads`); `None`
    /// for a message outside a thread and for the root itself.
    #[serde(default)]
    pub thread_root: Option<MessageId>,
    /// The poll this message is (`Capabilities::polls`); `text` then holds the question.
    #[serde(default)]
    pub poll: Option<Poll>,
    /// An own message that did not reach the service: its send failed after the call
    /// that sent it had returned (Telegram sends a queued message later).
    #[serde(default)]
    pub failed: bool,
}

/// A poll as a message shows it.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Poll {
    pub question: String,
    pub options: Vec<PollOption>,
    /// A voter may pick more than one option.
    pub multiple: bool,
    /// Voting has ended; the counts are final.
    pub closed: bool,
}

/// One answer of a [`Poll`].
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct PollOption {
    /// Names the option within its poll (`vote_poll` takes these).
    pub id: String,
    pub text: String,
    /// Votes for this option, as far as the service tells.
    pub votes: u32,
    /// The signed-in account voted for it.
    pub mine: bool,
}

/// A poll to create (`Backend::create_poll`).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct NewPoll {
    pub question: String,
    pub options: Vec<String>,
    pub multiple: bool,
}

/// The most options a poll has (the smallest limit among the services).
pub const MAX_POLL_OPTIONS: usize = 10;

impl NewPoll {
    /// Whether the poll can be created: a question and two to [`MAX_POLL_OPTIONS`] options,
    /// none empty or equal to another, each of reasonable length.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let ok = |t: &str| !t.trim().is_empty() && t.chars().count() <= 300;
        ok(&self.question)
            && (2..=MAX_POLL_OPTIONS).contains(&self.options.len())
            && self.options.iter().all(|o| ok(o))
            && self
                .options
                .iter()
                .enumerate()
                .all(|(i, o)| self.options[..i].iter().all(|p| p.trim() != o.trim()))
    }
}

/// The message an answer refers to, with what an interface needs to show a
/// quote without fetching it.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct ReplyRef {
    pub id: MessageId,
    /// Name of the quoted message's sender, when known.
    pub sender_name: Option<String>,
    /// A short text of the quoted message, when known.
    pub preview: Option<String>,
}

/// A mention inside a text. `start` and `len` count Unicode scalar values
/// (Rust `char`s), not bytes and not UTF-16 units, so they mean the same on
/// both sides of an IPC boundary. The range covers the text that shows the
/// mention (usually including the `@`).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Mention {
    pub start: usize,
    pub len: usize,
    /// The mentioned person: an account id of the backend, as found by
    /// `search_people`.
    pub account_or_user_id: AccountId,
}

/// One emoji reaction on a message.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Reaction {
    pub emoji: String,
    pub count: u32,
    /// The signed-in account reacted with this emoji.
    pub mine: bool,
}

/// Add or remove an own reaction.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReactionAction {
    Add,
    Remove,
}

/// How long a conversation stays muted (`Backend::set_muted`).
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MuteSetting {
    /// Notifications are on again.
    Off,
    /// Muted until this moment (milliseconds since the Unix epoch).
    Until(u64),
    /// Muted until the person turns it off.
    Forever,
}

/// A message to send: the text plus what makes it more than plain text.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct OutgoingMessage {
    /// The text without markup; what a service that shows no formatting gets. When
    /// `format` is set it is the plain text of that document, and `mentions` count
    /// characters of it.
    pub text: String,
    /// Quote this message.
    pub reply_to: Option<MessageId>,
    pub mentions: Vec<Mention>,
    /// The formatted message, already reduced to what the service shows
    /// (`Document::degrade`); `None` for plain text. A backend that takes formatting
    /// (`Capabilities::rich_text`) writes this in its own form and sends `text` as the
    /// fallback; every other backend ignores it.
    #[serde(default)]
    pub format: Option<crate::richtext::Document>,
}

impl OutgoingMessage {
    /// Nothing but text: what `send_message` can carry. (`format` is an extra the
    /// text already stands in for.)
    #[must_use]
    pub fn is_plain(&self) -> bool {
        self.reply_to.is_none() && self.mentions.is_empty()
    }
}

/// A person found by `search_people`, for mention completion.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Person {
    pub id: AccountId,
    pub display_name: String,
    /// A secondary line to tell people apart (address, user name), when known.
    pub detail: Option<String>,
}

/// A person in a conversation and whether the person has verified that
/// member's keys (`list_members`).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub person: Person,
    /// `NotApplicable` when the conversation is not end-to-end encrypted.
    pub verification: crate::security::Verification,
}

/// Availability of an account as shown to other people. Serialisable like
/// everything else; `set_presence` names the account, so a local feature
/// (status sync from the calendar) can drive several accounts.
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
    /// Text the person's own account set for this step and that helps them
    /// answer it (Telegram: the hint of the two-step password). Never a
    /// secret; empty when there is none. Shown as plain text, never logged.
    pub hint: String,
}

/// How a step of a sign-in with several inputs ended
/// (`Backend::continue_sign_in`).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum SignInOutcome {
    /// The input was taken; the person has to give the next one.
    Next(SignInPrompt),
    /// The sign-in is complete.
    Done(Account),
}

/// What a backend can do. An interface hides what a backend lacks; the
/// default offers nothing.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(default)]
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
    /// `send_message_with` carries quotes (`reply_to`).
    pub replies: bool,
    /// `send_message_with` and `edit_message` carry mentions.
    pub mentions: bool,
    /// `search_people` works.
    pub people_search: bool,
    /// `edit_message` works.
    pub edit_messages: bool,
    /// `delete_message` works.
    pub delete_messages: bool,
    /// `list_calendars` and `list_events` work.
    pub calendar_read: bool,
    /// `create_event`, `update_event` and `delete_event` work.
    pub calendar_write: bool,
    /// The largest file `send_attachment` takes and `fetch_attachment` hands
    /// out, in bytes; 0 when the backend has no attachments. Never above
    /// [`MAX_ATTACHMENT_BYTES`](crate::attachment::MAX_ATTACHMENT_BYTES).
    pub max_attachment_bytes: u64,
    /// `sign_in_with_password` works (the sign-in asks for a user name and a
    /// password instead of a browser or a device code).
    pub password_sign_in: bool,
    /// The verification methods work (emoji comparison of keys).
    pub device_verification: bool,
    /// `key_backup_state`, `enable_key_backup` and `restore_key_backup` work.
    pub key_backup: bool,
    /// The sign-in asks for one input after the other (a phone number, a
    /// code, a password): the interface drives it with `continue_sign_in`
    /// instead of `complete_sign_in`.
    pub stepwise_sign_in: bool,
    /// Which text formatting the service shows (see [`RichText`]); all off means plain text.
    pub rich_text: RichText,
    /// Replies form threads the service knows (`reply_to` opens or continues one).
    pub threads: bool,
    /// The service has polls (create, vote, close).
    pub polls: bool,
    /// The service has pinned messages.
    pub pins: bool,
    /// A conversation can be muted on the service, for a time or for good.
    pub mute_chats: bool,
    /// A conversation can be marked unread on the service.
    pub mark_unread: bool,
    /// The service takes voice messages (recorded audio as a file with a duration).
    pub voice_messages: bool,
    /// The service groups conversations in spaces (Matrix).
    pub spaces: bool,
    /// The sign-in can go through the service's single sign-on page in the browser.
    pub sso_sign_in: bool,
    /// Voice calls: `start_call`, `accept_call`, `decline_call`, `hangup`, `send_call_signal`
    /// and `call_ice_servers` work. (Not `calls`, which is about meetings in the calendar.)
    pub call_audio: bool,
    /// Video calls (needs `call_audio`).
    pub call_video: bool,
    /// A video track of the screen can be added to a call (needs `call_video`).
    pub call_screen_share: bool,
    /// Calls with more than two people.
    pub call_group: bool,
    /// The backend can carry a new offer on a running call (an ICE restart after a long outage
    /// or a changed address). Without it the interface never asks the media engine for one: a
    /// call that cannot heal by itself ends when its reconnect timer runs out.
    pub call_reoffer: bool,
    /// The strongest protection the backend can reach for a call; what a call really has is
    /// told per call. `CallSecurity::None` when it offers no calls.
    pub call_security: crate::calls::CallSecurity,
    /// The conversation list comes in pages (`Backend::conversations_page`): the interface
    /// loads the first page, the next ones when the person scrolls, and a few in the
    /// background. Without it the list holds what `conversations` returns.
    pub conversation_paging: bool,
    /// `Backend::search_conversations` finds conversations by title among all of the account's
    /// conversations, also those the interface has not loaded yet.
    pub conversation_search: bool,
}

/// The text formatting a service can show. The composer offers only what is on; whatever
/// a service cannot show is turned into plain text before sending, never dropped.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct RichText {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Inline code.
    pub code: bool,
    /// A block of code.
    pub code_block: bool,
    pub quote: bool,
    /// Bulleted and numbered lists.
    pub lists: bool,
    /// A link with its own text (`[text](url)`); bare addresses are plain text.
    pub links: bool,
    /// Text colour, from the fixed palette only.
    pub color: bool,
    pub headings: bool,
}

impl RichText {
    /// Every kind of formatting on (for tests and the demo).
    #[must_use]
    pub const fn all() -> Self {
        Self {
            bold: true,
            italic: true,
            underline: true,
            strike: true,
            code: true,
            code_block: true,
            quote: true,
            lists: true,
            links: true,
            color: true,
            headings: true,
        }
    }

    /// Whether any formatting is on.
    #[must_use]
    pub fn any(self) -> bool {
        self != Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poll(options: &[&str]) -> NewPoll {
        NewPoll {
            question: "Lunch?".into(),
            options: options.iter().map(|o| (*o).to_string()).collect(),
            multiple: false,
        }
    }

    #[test]
    fn a_poll_needs_a_question_and_two_to_ten_distinct_options() {
        assert!(poll(&["a", "b"]).is_valid());
        assert!(!poll(&["a"]).is_valid());
        assert!(!poll(&["a", "a"]).is_valid());
        assert!(!poll(&["a", " a "]).is_valid());
        assert!(!poll(&["a", " "]).is_valid());
        let many: Vec<String> = (0..=MAX_POLL_OPTIONS).map(|i| i.to_string()).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(!poll(&refs).is_valid());
        assert!(poll(&refs[..MAX_POLL_OPTIONS]).is_valid());
        let mut p = poll(&["a", "b"]);
        p.question = " ".into();
        assert!(!p.is_valid());
        p.question = "x".repeat(301);
        assert!(!p.is_valid());
    }
}
