//! The wire format: frames, messages and the codec.
//!
//! One connection is one byte stream. It carries length-prefixed frames: a
//! big-endian `u32` length (1 ..= [`MAX_FRAME_BYTES`]) and then a
//! `postcard`-encoded [`Frame`]. Every decoder here is total: hostile input
//! yields a [`WireError`], never a panic, and memory stays bounded by the
//! frame limit (the length is checked before anything is allocated, and the
//! payload buffer grows only with bytes that really arrived).

use std::collections::BTreeMap;
use std::fmt;
use std::io;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use whinchat_protocol::{
    Account, AccountId, AccountKind, AttachmentChunk, AttachmentId, AttachmentUpload, CHUNK_BYTES,
    Calendar, CalendarEvent, CalendarEventId, CalendarId, CallId, CallInfo, CallKind, CallSignal,
    Capabilities, Conversation, ConversationId, ConversationPage, DataSheet, Error, Event,
    IceServer, KeyBackupState, MAX_INLINE_BYTES, Member, Mention, Message, MessageId, MuteSetting,
    NewPoll, OutgoingMessage, Person, Presence, PrivacySettings, ReactionAction, RecoveryKey,
    SecurityInfo, SecurityPolicy, SignInMethod, SignInPrompt, Space, SpaceRoom, SsoOptions,
    TimeRange, VerificationEmoji, VerificationId,
};
use whinchat_sandbox::SandboxReport;

/// Version of the wire format. A peer with another version is refused in the
/// handshake. Bump it with every change of a type that crosses the wire
/// (including the types of `whinchat-protocol`: postcard is not
/// self-describing, so a new field or variant is a new wire version).
pub const WIRE_VERSION: u32 = 8;

/// The largest frame payload, 4 MiB. A bigger length prefix is a protocol
/// error.
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Items per chunk of a list (`conversations`, `messages`, ...).
pub const CHUNK_ITEMS: usize = 100;

/// The most items a chunk frame may carry; a larger one is malformed.
pub const MAX_CHUNK_ITEMS: usize = 1000;

/// The most items a list result may have, whatever the caller asked for.
pub const MAX_LIST_ITEMS: usize = 100_000;

/// The most elements that all nested lists of one frame may hold together (reactions,
/// attachments and mentions of the messages in it, items of a list answer, emoji of a
/// verification). A decoded element takes up to 24 times its size on the wire (an empty
/// `String` is one byte there and 24 in memory), so without this bound a 4 MiB frame of
/// empty strings becomes about 100 MiB in memory. With it the extra memory of a frame is a
/// few MiB; what remains is the frame's own bytes (see `docs/ipc.md`).
pub const MAX_NESTED_ITEMS: usize = 20_000;

/// Event frames the server may have in flight per event stream without
/// receiving credit.
pub const EVENT_WINDOW: u32 = 256;

/// Attachment chunk frames in flight per download (16 x 64 KiB = 1 MiB).
pub const ATTACHMENT_WINDOW: u32 = 16;

/// Why a frame could not be read, written or understood.
#[derive(Debug)]
#[non_exhaustive]
pub enum WireError {
    /// The stream failed.
    Io(io::Error),
    /// The length prefix (or an encoded frame) is above [`MAX_FRAME_BYTES`].
    TooLarge(usize),
    /// A zero length, bytes that are no valid frame, or a value outside its
    /// limits.
    Malformed(String),
    /// A byte slice ends inside a frame (only [`decode_frame`]).
    Incomplete,
    /// The handshake failed; the text is for the log.
    Handshake(String),
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "stream error: {e}"),
            Self::TooLarge(n) => write!(f, "frame of {n} bytes is above the limit"),
            Self::Malformed(why) => write!(f, "malformed frame: {why}"),
            Self::Incomplete => f.write_str("incomplete frame"),
            Self::Handshake(why) => write!(f, "handshake failed: {why}"),
        }
    }
}

impl std::error::Error for WireError {}

impl From<io::Error> for WireError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// First frame of the client.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    pub wire_version: u32,
    /// `Backend::id` the client expects.
    pub backend: String,
    /// The profile (account label) the process was started for.
    pub profile: String,
    /// The account the client expects, when it knows it (from an earlier
    /// run). Without it the process binds to the first account it reports.
    pub account: Option<AccountId>,
}

/// The server's answer to [`Hello`].
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Welcome {
    Accepted {
        wire_version: u32,
        backend: String,
        profile: String,
        /// Snapshot for the synchronous trait methods.
        capabilities: Capabilities,
        data_sheet: DataSheet,
        /// What the host's sandbox enforces (version 2).
        sandbox: SandboxReport,
    },
    Rejected {
        wire_version: u32,
        reason: String,
    },
}

/// A secret on its way to the backend (a password): never printed by `Debug`,
/// so a log of requests cannot leak it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(transparent)]
pub struct Redacted(pub String);

impl fmt::Debug for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Redacted")
    }
}

/// A call. One variant per method of `Backend` and `BackendFactory`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Request {
    // --- Backend ---
    Id,
    Capabilities,
    DataSheet,
    Accounts,
    BeginSignIn {
        method: SignInMethod,
        kind: AccountKind,
    },
    CompleteSignIn {
        prompt: SignInPrompt,
        response: Option<String>,
    },
    /// Password sign-in (`Backend::sign_in_with_password`).
    SignInWithPassword {
        user: String,
        password: Redacted,
        kind: AccountKind,
    },
    /// One input of a stepwise sign-in (`Backend::continue_sign_in`); the
    /// answer is `Response::SignInPrompt` (next step) or `Response::Account`.
    ContinueSignIn {
        prompt: SignInPrompt,
        input: Redacted,
    },
    SignOut {
        account: AccountId,
    },
    Conversations {
        account: AccountId,
        limit: u64,
    },
    Messages {
        account: AccountId,
        conversation: ConversationId,
        limit: u64,
    },
    SendMessage {
        account: AccountId,
        conversation: ConversationId,
        text: String,
    },
    MarkRead {
        account: AccountId,
        conversation: ConversationId,
    },
    Presence {
        account: AccountId,
    },
    SetPresence {
        account: AccountId,
        presence: Option<Presence>,
    },
    Events {
        account: AccountId,
    },
    Security {
        account: AccountId,
        conversation: Option<ConversationId>,
    },
    SetPrivacy {
        account: AccountId,
        settings: PrivacySettings,
    },
    SetSecurityPolicy {
        account: AccountId,
        policy: SecurityPolicy,
    },
    SendAttachment {
        account: AccountId,
        conversation: ConversationId,
        upload: AttachmentUpload,
    },
    FetchAttachment {
        account: AccountId,
        conversation: ConversationId,
        attachment: AttachmentId,
        max_bytes: u64,
    },
    FetchThumbnail {
        account: AccountId,
        conversation: ConversationId,
        attachment: AttachmentId,
        max_bytes: u64,
    },
    SendMessageWith {
        account: AccountId,
        conversation: ConversationId,
        message: OutgoingMessage,
    },
    EditMessage {
        account: AccountId,
        conversation: ConversationId,
        message: MessageId,
        text: String,
        mentions: Vec<Mention>,
    },
    DeleteMessage {
        account: AccountId,
        conversation: ConversationId,
        message: MessageId,
    },
    React {
        account: AccountId,
        conversation: ConversationId,
        message: MessageId,
        emoji: String,
        action: ReactionAction,
    },
    SearchPeople {
        account: AccountId,
        query: String,
        limit: u64,
    },
    StartVerification {
        account: AccountId,
        with: AccountId,
    },
    AcceptVerification {
        account: AccountId,
        verification: VerificationId,
    },
    VerificationEmojis {
        account: AccountId,
        verification: VerificationId,
    },
    ConfirmVerification {
        account: AccountId,
        verification: VerificationId,
        matches: bool,
    },
    CancelVerification {
        account: AccountId,
        verification: VerificationId,
    },
    ListMembers {
        account: AccountId,
        conversation: ConversationId,
    },
    KeyBackupState {
        account: AccountId,
    },
    EnableKeyBackup {
        account: AccountId,
    },
    RestoreKeyBackup {
        account: AccountId,
        recovery_key: RecoveryKey,
    },
    ListCalendars {
        account: AccountId,
    },
    ListEvents {
        account: AccountId,
        range: TimeRange,
    },
    CreateEvent {
        account: AccountId,
        event: CalendarEvent,
    },
    UpdateEvent {
        account: AccountId,
        event: CalendarEvent,
    },
    DeleteEvent {
        account: AccountId,
        calendar: CalendarId,
        event: CalendarEventId,
        etag: Option<String>,
    },
    // --- BackendFactory ---
    FactoryId,
    /// Succeeds only for the profile the process serves; the instance exists.
    FactoryCreate {
        profile: String,
        options: BTreeMap<String, String>,
    },
    /// Only for the profile the process serves.
    FactoryRemoveProfile {
        profile: String,
    },
    FactoryProfiles,
    // --- appended in wire version 8 (variant numbers are the wire format: new ones go last) ---
    /// `Backend::mark_unread`.
    MarkUnread {
        account: AccountId,
        conversation: ConversationId,
        unread: bool,
    },
    /// `Backend::set_muted`.
    SetMuted {
        account: AccountId,
        conversation: ConversationId,
        mute: MuteSetting,
    },
    /// `Backend::sso_options`.
    SsoOptions,
    /// `Backend::begin_sso_sign_in`.
    BeginSsoSignIn {
        provider: Option<String>,
        redirect: String,
    },
    ListSpaces {
        account: AccountId,
    },
    SpaceHierarchy {
        account: AccountId,
        space: ConversationId,
        limit: u64,
    },
    JoinSpaceRoom {
        account: AccountId,
        room: ConversationId,
        via: Vec<String>,
    },
    // --- Backend, version 8 ---
    PinMessage {
        account: AccountId,
        conversation: ConversationId,
        message: MessageId,
    },
    UnpinMessage {
        account: AccountId,
        conversation: ConversationId,
        message: MessageId,
    },
    /// Answered with a chunked list of `Data::Messages`.
    ListPinned {
        account: AccountId,
        conversation: ConversationId,
        limit: u64,
    },
    CreatePoll {
        account: AccountId,
        conversation: ConversationId,
        poll: NewPoll,
    },
    VotePoll {
        account: AccountId,
        conversation: ConversationId,
        message: MessageId,
        options: Vec<String>,
    },
    ClosePoll {
        account: AccountId,
        conversation: ConversationId,
        message: MessageId,
    },
    SendInThread {
        account: AccountId,
        conversation: ConversationId,
        root: MessageId,
        message: OutgoingMessage,
    },
    /// `Backend::edit_message_with`: an edit with formatting.
    EditMessageWith {
        account: AccountId,
        conversation: ConversationId,
        message: MessageId,
        edit: OutgoingMessage,
    },
    // --- Calls (appended in wire version 8, `docs/calls-architecture.md`) ---
    /// `Backend::start_call`, answered with `Response::CallInfo`.
    StartCall {
        account: AccountId,
        conversation: ConversationId,
        kind: CallKind,
    },
    /// `Backend::accept_call`.
    AcceptCall {
        account: AccountId,
        call: CallId,
        kind: CallKind,
    },
    /// `Backend::decline_call`.
    DeclineCall {
        account: AccountId,
        call: CallId,
    },
    /// `Backend::hangup`.
    Hangup {
        account: AccountId,
        call: CallId,
    },
    /// `Backend::send_call_signal`; the signal is at most `MAX_SIGNAL_BYTES` long.
    SendCallSignal {
        account: AccountId,
        call: CallId,
        peer: String,
        signal: CallSignal,
    },
    /// `Backend::call_ice_servers`, answered with `Response::IceServers`.
    CallIceServers {
        account: AccountId,
    },
    // --- conversation pages and title search (appended in wire version 8) ---
    /// `Backend::conversations_page`, answered with `Response::ConversationPage`; the
    /// server cuts `limit` to `whinchat_protocol::MAX_PAGE`.
    ConversationsPage {
        account: AccountId,
        cursor: Option<String>,
        limit: u64,
    },
    /// `Backend::search_conversations`, answered as a chunked list of `Data::Conversations`.
    SearchConversations {
        account: AccountId,
        query: String,
        limit: u64,
    },
}

impl Request {
    /// The account the call names, for the check against the account the
    /// process serves.
    #[must_use]
    pub fn account(&self) -> Option<&AccountId> {
        use Request::*;
        match self {
            SignOut { account }
            | Conversations { account, .. }
            | Messages { account, .. }
            | SendMessage { account, .. }
            | MarkRead { account, .. }
            | Presence { account }
            | SetPresence { account, .. }
            | Events { account }
            | Security { account, .. }
            | SetPrivacy { account, .. }
            | SetSecurityPolicy { account, .. }
            | SendAttachment { account, .. }
            | FetchAttachment { account, .. }
            | FetchThumbnail { account, .. }
            | SendMessageWith { account, .. }
            | EditMessage { account, .. }
            | EditMessageWith { account, .. }
            | DeleteMessage { account, .. }
            | React { account, .. }
            | SearchPeople { account, .. }
            | StartVerification { account, .. }
            | AcceptVerification { account, .. }
            | VerificationEmojis { account, .. }
            | ConfirmVerification { account, .. }
            | CancelVerification { account, .. }
            | ListMembers { account, .. }
            | KeyBackupState { account }
            | EnableKeyBackup { account }
            | RestoreKeyBackup { account, .. }
            | ListCalendars { account }
            | ListEvents { account, .. }
            | CreateEvent { account, .. }
            | UpdateEvent { account, .. }
            | DeleteEvent { account, .. }
            | MarkUnread { account, .. }
            | SetMuted { account, .. }
            | ListSpaces { account }
            | SpaceHierarchy { account, .. }
            | JoinSpaceRoom { account, .. }
            | PinMessage { account, .. }
            | UnpinMessage { account, .. }
            | ListPinned { account, .. }
            | CreatePoll { account, .. }
            | VotePoll { account, .. }
            | ClosePoll { account, .. }
            | SendInThread { account, .. }
            | StartCall { account, .. }
            | AcceptCall { account, .. }
            | DeclineCall { account, .. }
            | Hangup { account, .. }
            | SendCallSignal { account, .. }
            | CallIceServers { account }
            | ConversationsPage { account, .. }
            | SearchConversations { account, .. } => Some(account),
            Id
            | Capabilities
            | DataSheet
            | Accounts
            | BeginSignIn { .. }
            | CompleteSignIn { .. }
            | SignInWithPassword { .. }
            | ContinueSignIn { .. }
            | SsoOptions
            | BeginSsoSignIn { .. }
            | FactoryId
            | FactoryCreate { .. }
            | FactoryRemoveProfile { .. }
            | FactoryProfiles => None,
        }
    }
}

/// The final answer to a request (for a chunked list, [`Response::Done`]
/// after the data frames; for a stream, [`Response::StreamOpen`] first).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Response {
    Err(Error),
    Unit,
    Text(String),
    Strings(Vec<String>),
    Capabilities(Capabilities),
    DataSheet(DataSheet),
    Accounts(Vec<Account>),
    SignInPrompt(SignInPrompt),
    Account(Account),
    Presence(Presence),
    Security(SecurityInfo),
    VerificationEmojis(Vec<VerificationEmoji>),
    Members(Vec<Member>),
    KeyBackupState(KeyBackupState),
    RecoveryKey(RecoveryKey),
    Calendars(Vec<Calendar>),
    CalendarEvent(CalendarEvent),
    /// A chunked list is complete; `total` items came in the data frames.
    Done {
        total: u64,
    },
    /// The call succeeded and a stream of data frames follows, ended by
    /// `Frame::StreamEnd`.
    StreamOpen,
    // --- appended in wire version 8 ---
    SsoOptions(SsoOptions),
    Spaces(Vec<Space>),
    SpaceRooms(Vec<SpaceRoom>),
    // --- calls (appended in wire version 8) ---
    CallInfo(CallInfo),
    IceServers(Vec<IceServer>),
    // --- appended in wire version 8: a page of the conversation list ---
    ConversationPage(ConversationPage),
    // --- appended in wire version 8 ---
    /// `Members` cut to what one frame holds: some people are left out.
    MembersCut(Vec<Member>),
}

/// What the event stream carries besides backend events.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // moved once, never stored in bulk
pub enum WireEvent {
    Event(Event),
    /// The server could not keep every event (a consumer that stalled for
    /// too long): the client must fetch its state again. `dropped` counts
    /// the events that were discarded.
    Resync {
        dropped: u64,
    },
}

/// Payload of a data frame: a chunk of a list or an item of a stream.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // moved once, never stored in bulk
pub enum Data {
    Conversations(Vec<Conversation>),
    Messages(Vec<Message>),
    CalendarEvents(Vec<CalendarEvent>),
    People(Vec<Person>),
    Attachment(AttachmentChunk),
    Event(WireEvent),
}

/// What travels on the stream.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Frame {
    Hello(Hello),
    Welcome(Welcome),
    Request {
        id: u64,
        request: Request,
    },
    Response {
        id: u64,
        response: Response,
    },
    Data {
        id: u64,
        data: Data,
    },
    /// The stream `id` ended; `error` says why when it did not end normally.
    StreamEnd {
        id: u64,
        error: Option<Error>,
    },
    /// The client no longer wants the answer to `id` (or the stream `id`).
    Cancel {
        id: u64,
    },
    /// The client consumed `items` more data frames of stream `id`.
    Credit {
        id: u64,
        items: u32,
    },
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
    },
    /// Clean end of the connection (either side).
    Shutdown,
}

/// Elements in the lists nested inside a message.
fn message_nested(m: &Message) -> usize {
    m.attachments.len()
        + m.attachment_info.len()
        + m.reactions.len()
        + m.mentions.len()
        + m.poll.as_ref().map_or(0, |p| p.options.len())
}

/// The text of a message that stands in for one too large for a frame.
pub const STAND_IN_TEXT: &str = "[Message too large to show]";

/// What one item of a list chunk adds to the elements [`MAX_NESTED_ITEMS`] bounds, so the
/// server can close a chunk before the client would refuse it.
pub(crate) trait ListItem: Sized {
    fn nested(&self) -> usize {
        1
    }

    /// A small item that keeps the place of this one when it is too large for a frame on
    /// its own (a shorter list would look like its end); `None` leaves it out.
    fn stand_in(&self) -> Option<Self> {
        None
    }
}

impl ListItem for CalendarEvent {}
impl ListItem for Person {}

impl ListItem for Conversation {
    fn stand_in(&self) -> Option<Self> {
        Some(Conversation {
            id: self.id.clone(),
            title: self.title[..self.title.floor_char_boundary(1024)].to_string(),
            kind: self.kind,
            last_activity_ms: self.last_activity_ms,
            preview: None,
            muted: self.muted,
            unread: self.unread,
        })
    }
}

impl ListItem for Message {
    fn nested(&self) -> usize {
        message_nested(self) + 1
    }

    fn stand_in(&self) -> Option<Self> {
        Some(Message {
            id: self.id.clone(),
            conversation: self.conversation.clone(),
            sender: whinchat_protocol::Sender {
                id: self.sender.id.clone(),
                name: self.sender.name[..self.sender.name.floor_char_boundary(1024)].to_string(),
            },
            sent_at_ms: self.sent_at_ms,
            from_me: self.from_me,
            thread_root: self.thread_root.clone(),
            mentions_me: self.mentions_me,
            text: STAND_IN_TEXT.into(),
            ..Message::default()
        })
    }
}

fn event_nested(e: &Event) -> usize {
    match e {
        Event::Message(m) | Event::MessageEdited(m) => message_nested(m),
        Event::ReactionsChanged { reactions, .. } => reactions.len(),
        Event::PinsChanged { pinned, .. } => pinned.len(),
        Event::PollChanged { poll, .. } => poll.options.len(),
        Event::Call(_) => 1,
        Event::Verification(i) => match &i.state {
            whinchat_protocol::VerificationState::EmojisReady(v) => v.len(),
            _ => 0,
        },
        _ => 0,
    }
}

impl Frame {
    /// The number of elements in all lists of the frame that decoding had to allocate for
    /// (top-level lists of an answer, lists nested in messages and events, the options and
    /// mentions of a request). Cheap: it only reads lengths.
    fn nested_items(&self) -> usize {
        match self {
            Frame::Data { data, .. } => match data {
                Data::Messages(v) => v.iter().map(message_nested).sum::<usize>() + v.len(),
                Data::Conversations(v) => v.len(),
                Data::CalendarEvents(v) => v.len(),
                Data::People(v) => v.len(),
                Data::Attachment(_) => 0,
                Data::Event(WireEvent::Event(e)) => event_nested(e),
                Data::Event(WireEvent::Resync { .. }) => 0,
            },
            Frame::Response { response, .. } => match response {
                Response::Strings(v) => v.len(),
                Response::Accounts(v) => v.len(),
                Response::VerificationEmojis(v) => v.len(),
                Response::Members(v) | Response::MembersCut(v) => v.len(),
                Response::Calendars(v) => v.len(),
                Response::Spaces(v) => {
                    v.len()
                        + v.iter()
                            .map(|s| s.parents.len() + s.children.len())
                            .sum::<usize>()
                }
                Response::SpaceRooms(v) => v.len() + v.iter().map(|r| r.via.len()).sum::<usize>(),
                Response::SsoOptions(o) => o.providers.len(),
                Response::IceServers(v) => v.len() + v.iter().map(|s| s.urls.len()).sum::<usize>(),
                Response::ConversationPage(p) => p.conversations.len(),
                _ => 0,
            },
            Frame::Request { request, .. } => match request {
                Request::SendMessageWith { message, .. }
                | Request::SendInThread { message, .. }
                | Request::EditMessageWith { edit: message, .. } => {
                    message.mentions.len()
                        + message
                            .format
                            .as_ref()
                            .map_or(0, whinchat_protocol::richtext::Document::node_count)
                }
                Request::EditMessage { mentions, .. } => mentions.len(),
                Request::CreatePoll { poll, .. } => poll.options.len(),
                Request::VotePoll { options, .. } => options.len(),
                Request::JoinSpaceRoom { via, .. } => via.len(),
                Request::FactoryCreate { options, .. } => options.len(),
                _ => 0,
            },
            _ => 0,
        }
    }

    /// Range checks on a decoded frame; what the type system does not say.
    pub(crate) fn check(&self) -> Result<(), WireError> {
        if self.nested_items() > MAX_NESTED_ITEMS {
            return Err(WireError::Malformed("too many list elements".into()));
        }
        let too_many = |n: usize| {
            (n > MAX_CHUNK_ITEMS).then(|| WireError::Malformed(format!("{n} items in a chunk")))
        };
        let bad = match self {
            Frame::Data { data, .. } => match data {
                Data::Conversations(v) => too_many(v.len()),
                Data::Messages(v) => too_many(v.len()),
                Data::CalendarEvents(v) => too_many(v.len()),
                Data::People(v) => too_many(v.len()),
                Data::Attachment(c) => (c.data.len() > CHUNK_BYTES)
                    .then(|| WireError::Malformed("attachment chunk too long".into())),
                Data::Event(WireEvent::Event(Event::Call(call))) => {
                    (!call.is_sane()).then(|| WireError::Malformed("call event too long".into()))
                }
                Data::Event(_) => None,
            },
            Frame::Request {
                request: Request::SendAttachment { upload, .. },
                ..
            } => match &upload.bytes_source {
                whinchat_protocol::AttachmentSource::Inline(b) if b.len() > MAX_INLINE_BYTES => {
                    Some(WireError::Malformed("inline upload too long".into()))
                }
                _ => None,
            },
            Frame::Response {
                response: Response::CallInfo(info),
                ..
            } => (!info.is_sane()).then(|| WireError::Malformed("call info too long".into())),
            Frame::Response {
                response: Response::ConversationPage(p),
                ..
            } => (p.conversations.len() > whinchat_protocol::MAX_PAGE)
                .then(|| WireError::Malformed("conversation page too long".into())),
            Frame::Response {
                response: Response::IceServers(v),
                ..
            } => (!whinchat_protocol::calls::ice_servers_are_sane(v))
                .then(|| WireError::Malformed("too many or too long ICE servers".into())),
            Frame::Request {
                request:
                    Request::SendCallSignal {
                        call, peer, signal, ..
                    },
                ..
            } => (call.0.len() > whinchat_protocol::calls::MAX_CALL_TEXT
                || peer.len() > whinchat_protocol::calls::MAX_CALL_TEXT
                || signal.text_len() > whinchat_protocol::calls::MAX_SIGNAL_BYTES)
                .then(|| WireError::Malformed("call signal too long".into())),
            _ => None,
        };
        bad.map_or(Ok(()), Err)
    }
}

/// Encodes `frame` with its length prefix.
///
/// # Errors
/// [`WireError::TooLarge`] when the payload is above [`MAX_FRAME_BYTES`].
pub fn encode_frame(frame: &Frame) -> Result<Vec<u8>, WireError> {
    let mut out = postcard::to_extend(frame, vec![0u8; 4])
        .map_err(|e| WireError::Malformed(format!("cannot encode: {e}")))?;
    let len = out.len() - 4;
    if len > MAX_FRAME_BYTES {
        return Err(WireError::TooLarge(len));
    }
    out[..4].copy_from_slice(
        &u32::try_from(len)
            .map_err(|_| WireError::TooLarge(len))?
            .to_be_bytes(),
    );
    Ok(out)
}

/// [`encode_frame`] for a frame the peer must take: also refuses what [`decode_message`]
/// refuses there, since a refused frame closes the whole connection.
pub(crate) fn encode_checked(frame: &Frame) -> Result<Vec<u8>, WireError> {
    frame.check()?;
    encode_frame(frame)
}

/// Decodes one frame payload (no length prefix).
///
/// FUZZ: entry point. Must never panic and never allocate more than a small
/// multiple of `payload.len()`, for any input.
///
/// # Errors
/// [`WireError::Malformed`] or [`WireError::TooLarge`].
pub fn decode_message(payload: &[u8]) -> Result<Frame, WireError> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(WireError::TooLarge(payload.len()));
    }
    let (frame, rest) = postcard::take_from_bytes::<Frame>(payload)
        .map_err(|e| WireError::Malformed(e.to_string()))?;
    if !rest.is_empty() {
        return Err(WireError::Malformed("trailing bytes".into()));
    }
    frame.check()?;
    Ok(frame)
}

/// Decodes the first frame of `bytes` (length prefix and payload) and says
/// how many bytes it took.
///
/// FUZZ: entry point, the framing layer; same guarantees as
/// [`decode_message`].
///
/// # Errors
/// [`WireError::Incomplete`] when `bytes` ends inside the frame, else as
/// [`decode_message`].
pub fn decode_frame(bytes: &[u8]) -> Result<(Frame, usize), WireError> {
    let Some(head) = bytes.first_chunk::<4>() else {
        return Err(WireError::Incomplete);
    };
    let len = frame_len(*head)?;
    let end = 4 + len;
    let payload = bytes.get(4..end).ok_or(WireError::Incomplete)?;
    Ok((decode_message(payload)?, end))
}

fn frame_len(head: [u8; 4]) -> Result<usize, WireError> {
    let len = u32::from_be_bytes(head) as usize;
    if len == 0 {
        return Err(WireError::Malformed("empty frame".into()));
    }
    if len > MAX_FRAME_BYTES {
        return Err(WireError::TooLarge(len));
    }
    Ok(len)
}

/// Reads one frame; `None` at a clean end of the stream (between frames).
/// Not cancel-safe: do not use it inside `select!`.
///
/// # Errors
/// As [`decode_message`], and stream errors.
pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<Option<Frame>, WireError> {
    let mut head = [0u8; 4];
    if r.read(&mut head[..1]).await? == 0 {
        return Ok(None);
    }
    r.read_exact(&mut head[1..]).await?;
    let len = frame_len(head)?;
    // The buffer grows with what arrives, not with what the peer claims.
    let mut payload = Vec::new();
    let got = r.take(len as u64).read_to_end(&mut payload).await?;
    if got < len {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
    }
    decode_message(&payload).map(Some)
}

/// Writes already encoded bytes (from [`encode_frame`]).
///
/// # Errors
/// Stream errors.
pub async fn write_encoded<W: AsyncWrite + Unpin>(w: &mut W, bytes: &[u8]) -> io::Result<()> {
    w.write_all(bytes).await?;
    w.flush().await
}

/// The encoded size of `value` without building it, for chunking.
pub(crate) fn encoded_size<T: Serialize>(value: &T) -> usize {
    postcard::serialize_with_flavor::<T, _, usize>(value, postcard::ser_flavors::Size::default())
        .unwrap_or(MAX_FRAME_BYTES)
}
