//! The trait a service backend implements.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use futures_core::Stream;

use crate::attachment::{AttachmentChunk, AttachmentUpload};
use crate::calendar::{Calendar, CalendarEvent, CalendarEventId, CalendarId, TimeRange};
use crate::calls::{CallId, CallInfo, CallKind, CallSignal, IceServer};
use crate::error::{Error, ErrorKind, Result};
use crate::event::Event;
use crate::keybackup::{KeyBackupState, RecoveryKey};
use crate::model::{
    Account, AccountId, AccountKind, AttachmentId, Capabilities, Conversation, ConversationId,
    Member, Mention, Message, MessageId, MuteSetting, NewPoll, OutgoingMessage, Person, Presence,
    ReactionAction, SignInMethod, SignInOutcome, SignInPrompt,
};
use crate::privacy::{DataSheet, PrivacySettings};
use crate::security::{SecurityInfo, SecurityPolicy};
use crate::spaces::{Space, SpaceRoom, SsoOptions};
use crate::verification::{VerificationEmoji, VerificationId};

/// A boxed future, so that `dyn Backend` works.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A boxed stream.
pub type BoxStream<'a, T> = Pin<Box<dyn Stream<Item = T> + Send + 'a>>;

/// A stream of one value: the default of the chunked list methods.
struct OneChunk<'a, T>(Option<BoxFuture<'a, T>>);

impl<T> Stream for OneChunk<'_, T> {
    type Item = T;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<T>> {
        let Some(fut) = self.0.as_mut() else {
            return std::task::Poll::Ready(None);
        };
        match fut.as_mut().poll(cx) {
            std::task::Poll::Ready(v) => {
                self.0 = None;
                std::task::Poll::Ready(Some(v))
            }
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

/// The answer of an optional operation a backend does not offer.
fn unsupported<'a, T: Send + 'a>(what: &'static str) -> BoxFuture<'a, Result<T>> {
    Box::pin(async move {
        Err(Error::new(
            ErrorKind::Unsupported,
            format!("this backend does not offer: {what}"),
        ))
    })
}

/// Everything an interface needs from a messaging service. An interface
/// talks to this trait only, so a further backend needs no change there.
///
/// One instance holds its own state (sign-in, caches, connections); several
/// instances of one backend can run side by side, each with one account.
/// Every call that concerns an account names it; a call for an account the
/// instance does not hold fails with `ErrorKind::NotFound`.
/// Errors never contain credentials or tokens.
///
/// The optional operations (attachments, message actions, calendar) all have
/// a default that fails with `ErrorKind::Unsupported`; a backend overrides
/// what it does and says so in [`Capabilities`]. An interface checks the
/// flag first and hides the control, it does not rely on the error. See
/// `docs/backend-contract.md`.
///
/// Built so that a backend can later run as its own process behind IPC: every
/// type in a signature is `Serialize + Deserialize`, nothing is shared between
/// accounts (each instance has its own storage under its profile name: its own
/// keyring entries and data directory), and everything a backend reports on
/// its own goes through the `events` stream, never through callbacks or shared
/// state.
pub trait Backend: Send + Sync {
    /// Short stable name of the backend, for settings and logs.
    fn id(&self) -> &'static str;

    /// What this backend can do. An interface hides the rest.
    fn capabilities(&self) -> Capabilities;

    /// Reads [`capabilities`](Self::capabilities) again from where they come
    /// from. A backend that runs behind IPC reports its snapshot until it
    /// is asked here, and a connection that is not up yet reports nothing
    /// (`Capabilities::default()`); this also waits for the first connection.
    /// An in-process backend answers live, so the default does nothing.
    ///
    /// # Errors
    /// `ErrorKind::Network` when the backend cannot be reached.
    fn refresh_capabilities(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    /// Which data goes to which host, by feature. Static.
    fn data_sheet(&self) -> DataSheet;

    /// The accounts signed in on this instance, the active one marked.
    fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>>;

    /// Starts a sign-in and tells what the person has to do.
    fn begin_sign_in(
        &self,
        method: SignInMethod,
        kind: AccountKind,
    ) -> BoxFuture<'_, Result<SignInPrompt>>;

    /// Finishes the sign-in `prompt` started. A device-code sign-in waits
    /// until the person is done; `response` is then `None`. A browser
    /// sign-in takes the address the browser ended on.
    fn complete_sign_in<'a>(
        &'a self,
        prompt: &'a SignInPrompt,
        response: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Account>>;

    /// One step of a sign-in that asks for several inputs one after the other
    /// (`Capabilities::stepwise_sign_in`; Telegram: phone number, code,
    /// password). `prompt` is the one the previous step returned (the first is
    /// the one of `begin_sign_in`); `prompt.user_code` names the input it asks
    /// for (a backend-defined word such as `phone`, `code` or `password`) and
    /// `input` is what the person typed. The input is a secret and must never
    /// reach a log. Returns the next prompt or the finished account; a wrong
    /// input fails with `ErrorKind::InvalidInput` and the same prompt stays
    /// valid. Default: `Unsupported`.
    fn continue_sign_in<'a>(
        &'a self,
        _prompt: &'a SignInPrompt,
        _input: &'a str,
    ) -> BoxFuture<'a, Result<SignInOutcome>> {
        unsupported("continue_sign_in")
    }

    /// Signs the account out and removes its stored sign-in.
    fn sign_out<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<()>>;

    /// The most recent conversations, newest first, with their unread counts.
    fn conversations<'a>(
        &'a self,
        account: &'a AccountId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>>;

    /// The latest messages of a conversation, oldest first.
    fn messages<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Message>>>;

    /// [`conversations`](Self::conversations) as a stream of chunks, so an
    /// interface can show the first chunk before the rest has arrived. The
    /// chunks in order are the list. The default is one chunk; a backend
    /// that is far away (a separate process) delivers several.
    fn conversations_stream<'a>(
        &'a self,
        account: &'a AccountId,
        limit: usize,
    ) -> BoxStream<'a, Result<Vec<Conversation>>> {
        Box::pin(OneChunk(Some(self.conversations(account, limit))))
    }

    /// One page of the conversation list, newest first (`Capabilities::conversation_paging`).
    /// `cursor` is `None` for the first page, else the `next` of the page before, handed back
    /// unchanged; `limit` is at most [`MAX_PAGE`](crate::paging::MAX_PAGE). A cursor the
    /// backend did not write fails with `ErrorKind::InvalidInput`. A backend pages as the
    /// service allows and keeps to its rate limits. Default: `Unsupported`.
    fn conversations_page<'a>(
        &'a self,
        _account: &'a AccountId,
        _cursor: Option<&'a str>,
        _limit: usize,
    ) -> BoxFuture<'a, Result<crate::paging::ConversationPage>> {
        unsupported("conversations_page")
    }

    /// The conversations of the account whose title matches `query`, best first, at most
    /// `limit`, found among all of them, also those not loaded yet
    /// (`Capabilities::conversation_search`). The query goes to the service when the service
    /// searches. Default: `Unsupported`.
    fn search_conversations<'a>(
        &'a self,
        _account: &'a AccountId,
        _query: &'a str,
        _limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        unsupported("search_conversations")
    }

    /// [`messages`](Self::messages) as a stream of chunks, oldest first as
    /// the list is: the first chunk holds the oldest messages of the window.
    fn messages_stream<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        limit: usize,
    ) -> BoxStream<'a, Result<Vec<Message>>> {
        Box::pin(OneChunk(Some(self.messages(account, conversation, limit))))
    }

    /// Sends a plain-text message.
    fn send_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        text: &'a str,
    ) -> BoxFuture<'a, Result<()>>;

    /// Tells the service that the conversation was read up to now (sends a
    /// read receipt only when the account's privacy settings allow it).
    fn mark_read<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    /// The account's availability.
    fn presence<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Presence>>;

    /// Sets the account's availability; `None` hands it back to the service
    /// (automatic).
    fn set_presence<'a>(
        &'a self,
        account: &'a AccountId,
        presence: Option<Presence>,
    ) -> BoxFuture<'a, Result<()>>;

    /// Starts the live connection of the account and returns its events. The
    /// stream ends when the backend is dropped or the account signed out.
    fn events<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Event>>>;

    /// The protection of the account's connection (`conversation` is `None`)
    /// or of one conversation, as negotiated now. Opens no connection of its
    /// own: before a connection exists, it answers with the transport that
    /// the next connection would be refused or allowed on, as far as known,
    /// or `ErrorKind::NotSignedIn`.
    fn security<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: Option<&'a ConversationId>,
    ) -> BoxFuture<'a, Result<SecurityInfo>>;

    /// Applies the person's privacy settings to the account. Takes effect
    /// for the next request; the default ignores them. Until they arrive a
    /// backend assumes the restrictive ones (no read receipts, no typing
    /// indicators, nothing sent to a third party), so an interface sends
    /// them before the first request that could carry such data.
    fn set_privacy<'a>(
        &'a self,
        _account: &'a AccountId,
        _settings: &'a PrivacySettings,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    /// Applies the person's security policy to the account: a connection
    /// that breaks it is refused with `ErrorKind::InsecureConnection`.
    fn set_security_policy<'a>(
        &'a self,
        account: &'a AccountId,
        policy: &'a SecurityPolicy,
    ) -> BoxFuture<'a, Result<()>>;

    // --- Optional: attachments (`Capabilities::attachments`) ---

    /// Sends a file into a conversation. Fails with `ErrorKind::InvalidInput`
    /// when `upload.size` is above `Capabilities::max_attachment_bytes`,
    /// before any byte is read.
    fn send_attachment<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _upload: &'a AttachmentUpload,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("send_attachment")
    }

    /// Downloads an attachment of `Message::attachment_info` as a stream of
    /// chunks of at most `CHUNK_BYTES`, in order. The stream fails with
    /// `ErrorKind::InvalidInput` as soon as the file is known to be, or turns
    /// out to be, above `max_bytes` or the backend's own limit; the caller
    /// then discards what it has. `max_bytes` is the caller's limit; the
    /// effective limit is the smaller of it and
    /// `Capabilities::max_attachment_bytes`.
    fn fetch_attachment<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _attachment: &'a AttachmentId,
        _max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        unsupported("fetch_attachment")
    }

    /// Like [`fetch_attachment`](Self::fetch_attachment), for the small
    /// preview image of an attachment with `thumbnail_available`.
    fn fetch_thumbnail<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _attachment: &'a AttachmentId,
        _max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        unsupported("fetch_thumbnail")
    }

    // --- Optional: message actions ---

    /// Sends a message with a quote and/or mentions. A plain message goes to
    /// [`send_message`](Self::send_message), so a backend without quotes
    /// and mentions needs no override; one with them
    /// (`Capabilities::replies`, `Capabilities::mentions`) overrides this.
    fn send_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        if message.is_plain() {
            self.send_message(account, conversation, &message.text)
        } else {
            unsupported("send_message_with (quote or mentions)")
        }
    }

    /// Sends a message into the thread of `root` (`Capabilities::threads`):
    /// the message arrives with `Message::thread_root` set to `root`. `message`
    /// may carry mentions; its `reply_to` is ignored (a thread reply answers
    /// the thread). A backend without threads fails with `Unsupported`; the
    /// interface then sends a plain quote reply instead.
    fn send_in_thread<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _root: &'a MessageId,
        _message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("send_in_thread")
    }

    /// Replaces the text of an own message (`Capabilities::edit_messages`).
    /// The result arrives as `Event::MessageEdited` as well.
    fn edit_message<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _message: &'a MessageId,
        _text: &'a str,
        _mentions: &'a [Mention],
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("edit_message")
    }

    /// Like [`edit_message`](Self::edit_message), with the formatting of the new
    /// text (`OutgoingMessage::format`; `reply_to` is not used). A backend that takes
    /// formatting overrides this; the default edits with the plain text.
    fn edit_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        edit: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        self.edit_message(account, conversation, message, &edit.text, &edit.mentions)
    }

    /// Deletes a message (`Capabilities::delete_messages`).
    fn delete_message<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("delete_message")
    }

    /// Adds or removes the account's own emoji reaction
    /// (`Capabilities::reactions`).
    fn react<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _message: &'a MessageId,
        _emoji: &'a str,
        _action: ReactionAction,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("react")
    }

    /// Marks a conversation as unread (or as read again) on the service, so that every device
    /// shows it (`Capabilities::mark_unread`). Not the read receipt of `mark_read`.
    fn mark_unread<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _unread: bool,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("mark_unread")
    }

    /// Mutes a conversation on the service, for a time or for good, or turns the
    /// notifications on again (`Capabilities::mute_chats`).
    fn set_muted<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _mute: MuteSetting,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("set_muted")
    }

    /// People matching `query`, best first, at most `limit`, for mention
    /// completion (`Capabilities::people_search`).
    fn search_people<'a>(
        &'a self,
        _account: &'a AccountId,
        _query: &'a str,
        _limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Person>>> {
        unsupported("search_people")
    }

    // --- Optional: pinned messages (`Capabilities::pins`) ---

    /// Pins a message of a conversation. The result arrives as
    /// `Event::PinsChanged` as well.
    fn pin_message<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("pin_message")
    }

    /// Takes a pin away again.
    fn unpin_message<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("unpin_message")
    }

    /// The pinned messages of a conversation, oldest pin first, as far as the
    /// backend can load them.
    fn list_pinned<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        unsupported("list_pinned")
    }

    // --- Optional: polls (`Capabilities::polls`) ---

    /// Sends a poll into a conversation. An invalid poll (see
    /// [`NewPoll::is_valid`]) fails with `ErrorKind::InvalidInput`. The poll
    /// arrives as a message with `Message::poll`.
    fn create_poll<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _poll: &'a NewPoll,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("create_poll")
    }

    /// Sets the account's vote on a poll to exactly `options` (ids of
    /// `PollOption`); an empty list withdraws the vote. More than one option
    /// for a single-choice poll fails with `ErrorKind::InvalidInput`, a
    /// closed poll with `ErrorKind::Conflict`.
    fn vote_poll<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _message: &'a MessageId,
        _options: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("vote_poll")
    }

    /// Closes a poll of the account; the votes stay.
    fn close_poll<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("close_poll")
    }

    // --- Optional: password sign-in (`Capabilities::password_sign_in`) ---

    /// Signs in with a user name and a password (the backend's own kind of
    /// name, for example `@alice:example.org` or `alice`). The password is
    /// used once and never stored; what the service hands back (a token) is
    /// kept like after any other sign-in. A wrong password fails with
    /// `ErrorKind::PermissionDenied`.
    fn sign_in_with_password<'a>(
        &'a self,
        _user: &'a str,
        _password: &'a str,
        _kind: AccountKind,
    ) -> BoxFuture<'a, Result<Account>> {
        unsupported("sign_in_with_password")
    }

    // --- Optional: verification of keys (`Capabilities::device_verification`) ---

    /// Asks `with` (another person, or the own account for another device of
    /// it) to verify each other by comparing emoji. Progress arrives as
    /// `Event::Verification`.
    fn start_verification<'a>(
        &'a self,
        _account: &'a AccountId,
        _with: &'a AccountId,
    ) -> BoxFuture<'a, Result<VerificationId>> {
        unsupported("start_verification")
    }

    /// Accepts a verification the other side started (`Requested`).
    fn accept_verification<'a>(
        &'a self,
        _account: &'a AccountId,
        _verification: &'a VerificationId,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("accept_verification")
    }

    /// The emoji to compare, once the state is `EmojisReady`; until then
    /// `ErrorKind::Conflict`.
    fn verification_emojis<'a>(
        &'a self,
        _account: &'a AccountId,
        _verification: &'a VerificationId,
    ) -> BoxFuture<'a, Result<Vec<VerificationEmoji>>> {
        unsupported("verification_emojis")
    }

    /// The person says whether the emoji on both screens are the same.
    /// `matches == false` ends the verification as failed.
    fn confirm_verification<'a>(
        &'a self,
        _account: &'a AccountId,
        _verification: &'a VerificationId,
        _matches: bool,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("confirm_verification")
    }

    /// Ends a verification without success.
    fn cancel_verification<'a>(
        &'a self,
        _account: &'a AccountId,
        _verification: &'a VerificationId,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("cancel_verification")
    }

    /// The people of a conversation, each with the verification state of
    /// their keys (`Capabilities::device_verification`). The own account is
    /// left out.
    fn list_members<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<Member>>> {
        unsupported("list_members")
    }

    /// [`Backend::list_members`], and `true` when the list was cut to what
    /// one answer holds (some people are left out). The default cuts nothing.
    fn list_members_cut<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<(Vec<Member>, bool)>> {
        Box::pin(async move { Ok((self.list_members(account, conversation).await?, false)) })
    }

    // --- Optional: backup of the encryption keys (`Capabilities::key_backup`) ---

    /// Where the opt-in server-side key backup stands.
    fn key_backup_state<'a>(
        &'a self,
        _account: &'a AccountId,
    ) -> BoxFuture<'a, Result<KeyBackupState>> {
        unsupported("key_backup_state")
    }

    /// Sets up the key backup and returns the recovery key. The key is shown
    /// to the person once; the backend does not keep it. Fails with
    /// `ErrorKind::Conflict` when a backup exists already.
    fn enable_key_backup<'a>(
        &'a self,
        _account: &'a AccountId,
    ) -> BoxFuture<'a, Result<RecoveryKey>> {
        unsupported("enable_key_backup")
    }

    /// Restores the keys from the backup with the recovery key the person
    /// typed. A wrong key fails with `ErrorKind::PermissionDenied`.
    fn restore_key_backup<'a>(
        &'a self,
        _account: &'a AccountId,
        _recovery_key: &'a RecoveryKey,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("restore_key_backup")
    }

    // --- Optional: single sign-on in the browser (`Capabilities::sso_sign_in`) ---

    /// What the server offers to sign in with (password, single sign-on and
    /// its providers). Asks the server; nobody has to be signed in.
    fn sso_options(&self) -> BoxFuture<'_, Result<SsoOptions>> {
        unsupported("sso_options")
    }

    /// Starts a single sign-on: returns the page to open in the browser (the
    /// prompt has `needs_response`). The service sends the browser back to
    /// `redirect`, a loopback address the interface listens on;
    /// `complete_sign_in` takes the address the browser arrived at. `provider`
    /// names one of the providers of `sso_options`; `None` lets the server
    /// choose.
    fn begin_sso_sign_in<'a>(
        &'a self,
        _provider: Option<&'a str>,
        _redirect: &'a str,
    ) -> BoxFuture<'a, Result<SignInPrompt>> {
        unsupported("begin_sso_sign_in")
    }

    // --- Optional: spaces (`Capabilities::spaces`) ---

    /// The spaces of the account (joined and invited), with the rooms and
    /// spaces each one lists.
    fn list_spaces<'a>(&'a self, _account: &'a AccountId) -> BoxFuture<'a, Result<Vec<Space>>> {
        unsupported("list_spaces")
    }

    /// The rooms and spaces below `space` as the server lists them, the
    /// ones the account has not joined included (at most `limit`).
    fn space_hierarchy<'a>(
        &'a self,
        _account: &'a AccountId,
        _space: &'a ConversationId,
        _limit: usize,
    ) -> BoxFuture<'a, Result<Vec<SpaceRoom>>> {
        unsupported("space_hierarchy")
    }

    /// Joins a room or space (or accepts the invitation to it). `via` are the
    /// servers the hierarchy named for it.
    fn join_space_room<'a>(
        &'a self,
        _account: &'a AccountId,
        _room: &'a ConversationId,
        _via: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("join_space_room")
    }

    // --- Optional: calls (`Capabilities::call_audio`) ---
    //
    // The backend carries the signalling only. The media runs in `whinchat-media`; the interface
    // moves SDP and candidates between the two (`docs/calls-architecture.md`). A device is
    // opened only after `accept_call` or for an outgoing call the person started.

    /// Rings the people of a conversation (starts a call, or joins the running call of a group
    /// conversation). Returns the call; its state changes arrive as `Event::Call`. A kind the
    /// backend does not offer (`call_video`) fails with `ErrorKind::Unsupported`.
    fn start_call<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: &'a ConversationId,
        _kind: CallKind,
    ) -> BoxFuture<'a, Result<CallInfo>> {
        unsupported("start_call")
    }

    /// Answers a ringing call (`CallEvent::Incoming`); `kind` is what this side sends (an audio
    /// answer to a video call is allowed).
    fn accept_call<'a>(
        &'a self,
        _account: &'a AccountId,
        _call: &'a CallId,
        _kind: CallKind,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("accept_call")
    }

    /// Declines a ringing call.
    fn decline_call<'a>(
        &'a self,
        _account: &'a AccountId,
        _call: &'a CallId,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("decline_call")
    }

    /// Ends a call that is not ringing here (also cancels an outgoing one that rings).
    fn hangup<'a>(
        &'a self,
        _account: &'a AccountId,
        _call: &'a CallId,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("hangup")
    }

    /// Sends a signalling message of the local media process (offer, answer, candidate) to the
    /// participant `peer` of the call.
    fn send_call_signal<'a>(
        &'a self,
        _account: &'a AccountId,
        _call: &'a CallId,
        _peer: &'a str,
        _signal: &'a CallSignal,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("send_call_signal")
    }

    /// The STUN and TURN servers the service hands out for calls (short-lived credentials).
    fn call_ice_servers<'a>(
        &'a self,
        _account: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<IceServer>>> {
        unsupported("call_ice_servers")
    }

    // --- Optional: calendar (`Capabilities::calendar_read`, `calendar_write`) ---

    /// The calendars of the account.
    fn list_calendars<'a>(
        &'a self,
        _account: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<Calendar>>> {
        unsupported("list_calendars")
    }

    /// The events of all calendars of the account that touch `range`,
    /// ordered by start. Recurring events come expanded into single events.
    fn list_events<'a>(
        &'a self,
        _account: &'a AccountId,
        _range: TimeRange,
    ) -> BoxFuture<'a, Result<Vec<CalendarEvent>>> {
        unsupported("list_events")
    }

    /// Creates `event` (its `id` is empty) in `event.calendar_id` and returns
    /// it as stored, with `id` and `etag`.
    fn create_event<'a>(
        &'a self,
        _account: &'a AccountId,
        _event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        unsupported("create_event")
    }

    /// Replaces the event with `event.id`; `event.etag` must be the one last
    /// seen, else `ErrorKind::Conflict`. Returns the event as stored.
    fn update_event<'a>(
        &'a self,
        _account: &'a AccountId,
        _event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        unsupported("update_event")
    }

    /// Deletes an event. `etag` as for [`update_event`](Self::update_event);
    /// `None` deletes whatever version is there.
    fn delete_event<'a>(
        &'a self,
        _account: &'a AccountId,
        _calendar: &'a CalendarId,
        _event: &'a CalendarEventId,
        _etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported("delete_event")
    }
}

/// Keys of the options of [`BackendFactory::create_with`].
pub mod option {
    use std::collections::BTreeMap;

    use crate::security::SecurityPolicy;

    /// The address of a self-hosted server, as the person typed it.
    pub const SERVER: &str = "server";
    /// `"true"`: connections without TLS are allowed.
    pub const ALLOW_UNPROTECTED: &str = "allow_unprotected";
    /// `"true"`: only post-quantum connections are allowed.
    pub const REQUIRE_QUANTUM_SAFE: &str = "require_quantum_safe";

    /// Puts `policy` into `options`.
    pub fn set_policy(options: &mut BTreeMap<String, String>, policy: &SecurityPolicy) {
        for (key, on) in [
            (ALLOW_UNPROTECTED, policy.allow_unprotected),
            (REQUIRE_QUANTUM_SAFE, policy.require_quantum_safe),
        ] {
            if on {
                options.insert(key.to_string(), "true".to_string());
            }
        }
    }

    /// The policy in `options`; what is not there is off.
    #[must_use]
    pub fn policy(options: &BTreeMap<String, String>) -> SecurityPolicy {
        let on = |key: &str| options.get(key).is_some_and(|v| v == "true");
        SecurityPolicy {
            allow_unprotected: on(ALLOW_UNPROTECTED),
            require_quantum_safe: on(REQUIRE_QUANTUM_SAFE),
        }
    }
}

/// Creates instances of one backend. The interface holds one instance per
/// account; `profile` names the instance's storage (stored sign-in, caches)
/// and is chosen by the interface.
pub trait BackendFactory: Send + Sync {
    /// The `id()` of the backends this factory creates.
    fn id(&self) -> &'static str;

    /// A new instance that stores its state under `profile`. Instances of
    /// different profiles share nothing.
    fn create(&self, profile: &str) -> Result<Arc<dyn Backend>>;

    /// Like [`create`](Self::create), with options the person gave before the
    /// sign-in, under the keys of [`option`] (the address of a self-hosted
    /// server, the security policy that holds from the first connection on).
    /// The default ignores them.
    fn create_with(
        &self,
        profile: &str,
        options: &BTreeMap<String, String>,
    ) -> Result<Arc<dyn Backend>> {
        let _ = options;
        self.create(profile)
    }

    /// Removes everything stored for `profile`: its stored sign-in (keyring
    /// entry, tokens), config folder and caches. For a sign-in that failed or
    /// was cancelled, and for an account the person removed. A profile that has
    /// nothing stored is not an error. The default does nothing. Never removes
    /// the first account's profile (`""`): that is the person's own, older
    /// sign-in.
    fn remove_profile(&self, profile: &str) -> Result<()> {
        let _ = profile;
        Ok(())
    }

    /// Profiles that already have stored state, so the interface can pick
    /// them up after a restart.
    fn profiles(&self) -> Vec<String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachment::AttachmentUpload;
    use crate::calendar::{CalendarEvent, CalendarEventId, CalendarId, TimeRange};
    use crate::error::{Error, ErrorKind};
    use crate::model::{
        AccountId, AttachmentId, MessageId, MuteSetting, OutgoingMessage, ReactionAction,
    };

    /// A backend that knows one account and nothing else.
    struct Fake;

    fn not_found<T>() -> Result<T> {
        Err(Error::new(ErrorKind::NotFound, "no conversation"))
    }

    impl Backend for Fake {
        fn id(&self) -> &'static str {
            "fake"
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }
        fn data_sheet(&self) -> DataSheet {
            DataSheet {
                backend: "fake".into(),
                flows: Vec::new(),
            }
        }
        fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>> {
            Box::pin(async {
                Ok(vec![Account {
                    id: AccountId("a1".into()),
                    display_name: "Test".into(),
                    kind: AccountKind::Personal,
                    active: true,
                }])
            })
        }
        fn begin_sign_in(
            &self,
            _: SignInMethod,
            _: AccountKind,
        ) -> BoxFuture<'_, Result<SignInPrompt>> {
            Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "no sign-in")) })
        }
        fn complete_sign_in<'a>(
            &'a self,
            _: &'a SignInPrompt,
            _: Option<&'a str>,
        ) -> BoxFuture<'a, Result<Account>> {
            Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "no sign-in")) })
        }
        fn sign_out<'a>(&'a self, _: &'a AccountId) -> BoxFuture<'a, Result<()>> {
            Box::pin(async { Ok(()) })
        }
        fn conversations<'a>(
            &'a self,
            _: &'a AccountId,
            _: usize,
        ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn messages<'a>(
            &'a self,
            _: &'a AccountId,
            _: &'a ConversationId,
            _: usize,
        ) -> BoxFuture<'a, Result<Vec<Message>>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn send_message<'a>(
            &'a self,
            _: &'a AccountId,
            _: &'a ConversationId,
            _: &'a str,
        ) -> BoxFuture<'a, Result<()>> {
            Box::pin(async { not_found() })
        }
        fn presence<'a>(&'a self, _: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
            Box::pin(async { Ok(Presence::Unknown) })
        }
        fn set_presence<'a>(
            &'a self,
            _: &'a AccountId,
            _: Option<Presence>,
        ) -> BoxFuture<'a, Result<()>> {
            Box::pin(async { Ok(()) })
        }
        fn events<'a>(
            &'a self,
            _: &'a AccountId,
        ) -> BoxFuture<'a, Result<BoxStream<'static, Event>>> {
            Box::pin(async { Err(Error::new(ErrorKind::NotSignedIn, "not signed in")) })
        }
        fn security<'a>(
            &'a self,
            _: &'a AccountId,
            _: Option<&'a ConversationId>,
        ) -> BoxFuture<'a, Result<SecurityInfo>> {
            Box::pin(async { Err(Error::new(ErrorKind::NotSignedIn, "not signed in")) })
        }
        fn set_security_policy<'a>(
            &'a self,
            _: &'a AccountId,
            _: &'a SecurityPolicy,
        ) -> BoxFuture<'a, Result<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test]
    async fn an_interface_can_hold_backends_as_trait_objects() {
        let backends: Vec<Box<dyn Backend>> = vec![Box::new(Fake)];
        let b = &backends[0];
        assert_eq!(b.id(), "fake");
        assert_eq!(b.capabilities(), Capabilities::default());
        let me = b.accounts().await.unwrap().remove(0);
        assert!(me.active);
        let c = ConversationId("c".into());
        assert_eq!(
            b.send_message(&me.id, &c, "x").await.unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert!(b.events(&me.id).await.err().unwrap().needs_sign_in());
        assert!(b.mark_read(&me.id, &c).await.is_ok());
    }

    #[test]
    fn the_policy_options_round_trip() {
        for (allow_unprotected, require_quantum_safe) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let policy = SecurityPolicy {
                allow_unprotected,
                require_quantum_safe,
            };
            let mut options = BTreeMap::new();
            option::set_policy(&mut options, &policy);
            assert_eq!(option::policy(&options), policy);
        }
        assert_eq!(option::policy(&BTreeMap::new()), SecurityPolicy::default());
    }

    #[tokio::test]
    async fn optional_operations_are_unsupported_by_default() {
        let b = Fake;
        let a = AccountId("a1".into());
        let c = ConversationId("c".into());
        let m = MessageId("m".into());
        let unsupported = |e: crate::error::Error| e.kind() == ErrorKind::Unsupported;
        let upload = AttachmentUpload {
            voice: None,
            name: "f".into(),
            mime: String::new(),
            size: 0,
            bytes_source: crate::attachment::AttachmentSource::Inline(Vec::new()),
        };
        assert!(unsupported(
            b.send_attachment(&a, &c, &upload).await.unwrap_err()
        ));
        let att = AttachmentId("x".into());
        assert!(unsupported(
            b.fetch_attachment(&a, &c, &att, 1).await.err().unwrap()
        ));
        assert!(unsupported(
            b.fetch_thumbnail(&a, &c, &att, 1).await.err().unwrap()
        ));
        assert!(unsupported(
            b.edit_message(&a, &c, &m, "t", &[]).await.unwrap_err()
        ));
        assert!(unsupported(b.delete_message(&a, &c, &m).await.unwrap_err()));
        assert!(unsupported(
            b.react(&a, &c, &m, "x", ReactionAction::Add)
                .await
                .unwrap_err()
        ));
        assert!(unsupported(b.search_people(&a, "q", 5).await.unwrap_err()));
        assert!(unsupported(b.mark_unread(&a, &c, true).await.unwrap_err()));
        assert!(unsupported(
            b.set_muted(&a, &c, MuteSetting::Forever).await.unwrap_err()
        ));
        assert!(unsupported(b.pin_message(&a, &c, &m).await.unwrap_err()));
        assert!(unsupported(b.unpin_message(&a, &c, &m).await.unwrap_err()));
        assert!(unsupported(b.list_pinned(&a, &c).await.unwrap_err()));
        let poll = NewPoll::default();
        assert!(unsupported(b.create_poll(&a, &c, &poll).await.unwrap_err()));
        assert!(unsupported(b.vote_poll(&a, &c, &m, &[]).await.unwrap_err()));
        assert!(unsupported(b.close_poll(&a, &c, &m).await.unwrap_err()));
        assert!(unsupported(
            b.send_in_thread(&a, &c, &m, &OutgoingMessage::default())
                .await
                .unwrap_err()
        ));
        assert!(unsupported(b.list_members(&a, &c).await.unwrap_err()));
        assert!(unsupported(b.list_members_cut(&a, &c).await.unwrap_err()));
        assert!(unsupported(b.sso_options().await.unwrap_err()));
        assert!(unsupported(
            b.begin_sso_sign_in(None, "http://127.0.0.1:1/")
                .await
                .unwrap_err()
        ));
        assert!(unsupported(b.list_spaces(&a).await.unwrap_err()));
        assert!(unsupported(b.space_hierarchy(&a, &c, 5).await.unwrap_err()));
        assert!(unsupported(
            b.join_space_room(&a, &c, &[]).await.unwrap_err()
        ));
        assert!(unsupported(b.key_backup_state(&a).await.unwrap_err()));
        assert!(unsupported(b.enable_key_backup(&a).await.unwrap_err()));
        let key = RecoveryKey::new("k".into());
        assert!(unsupported(
            b.restore_key_backup(&a, &key).await.unwrap_err()
        ));
        assert!(unsupported(
            b.sign_in_with_password("u", "p", AccountKind::Personal)
                .await
                .unwrap_err()
        ));
        let v = VerificationId("v".into());
        assert!(unsupported(b.start_verification(&a, &a).await.unwrap_err()));
        assert!(unsupported(
            b.accept_verification(&a, &v).await.unwrap_err()
        ));
        assert!(unsupported(
            b.verification_emojis(&a, &v).await.unwrap_err()
        ));
        assert!(unsupported(
            b.confirm_verification(&a, &v, true).await.unwrap_err()
        ));
        assert!(unsupported(
            b.cancel_verification(&a, &v).await.unwrap_err()
        ));
        let prompt = SignInPrompt {
            id: 1,
            method: SignInMethod::Browser,
            url: String::new(),
            user_code: None,
            expires_in_secs: None,
            needs_response: true,
            hint: String::new(),
        };
        assert!(unsupported(
            b.continue_sign_in(&prompt, "x").await.unwrap_err()
        ));
        assert!(unsupported(b.list_calendars(&a).await.unwrap_err()));
        assert!(unsupported(
            b.list_events(&a, TimeRange::default()).await.unwrap_err()
        ));
        let call = CallId("call".into());
        assert!(unsupported(
            b.start_call(&a, &c, CallKind::Audio).await.unwrap_err()
        ));
        assert!(unsupported(
            b.accept_call(&a, &call, CallKind::Audio).await.unwrap_err()
        ));
        assert!(unsupported(b.decline_call(&a, &call).await.unwrap_err()));
        assert!(unsupported(b.hangup(&a, &call).await.unwrap_err()));
        assert!(unsupported(
            b.send_call_signal(&a, &call, "p", &CallSignal::EndOfCandidates)
                .await
                .unwrap_err()
        ));
        assert!(unsupported(b.call_ice_servers(&a).await.unwrap_err()));
        let ev = CalendarEvent::default();
        assert!(unsupported(b.create_event(&a, &ev).await.unwrap_err()));
        assert!(unsupported(b.update_event(&a, &ev).await.unwrap_err()));
        let (cal, id) = (CalendarId::default(), CalendarEventId::default());
        assert!(unsupported(
            b.delete_event(&a, &cal, &id, None).await.unwrap_err()
        ));
    }

    #[tokio::test]
    async fn a_plain_outgoing_message_goes_through_send_message() {
        let b = Fake; // its send_message answers NotFound, so the path is visible
        let (a, c) = (AccountId("a1".into()), ConversationId("c".into()));
        let mut msg = OutgoingMessage {
            text: "hi".into(),
            ..OutgoingMessage::default()
        };
        let kind = |r: Result<()>| r.unwrap_err().kind();
        assert_eq!(
            kind(b.send_message_with(&a, &c, &msg).await),
            ErrorKind::NotFound
        );
        msg.reply_to = Some(MessageId("q".into()));
        assert_eq!(
            kind(b.send_message_with(&a, &c, &msg).await),
            ErrorKind::Unsupported
        );
    }
}
