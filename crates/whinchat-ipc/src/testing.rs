//! A scriptable fake backend for the tests of this crate and of the host
//! (synthetic data only). Not used by the application.
//!
//! Magic texts of `send_message` (the "crash on command" of the supervisor
//! tests): `crash` exits the process, `freeze` blocks the whole runtime so no
//! ping is answered, `hang` never returns (and counts its cancellation),
//! `fail` answers `NotFound`, `peer:<conversation>:<text>` pushes a message of the
//! peer as an event.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use tokio::sync::mpsc;
use whinchat_protocol::{
    Account, AccountId, AccountKind, AttachmentChunk, AttachmentId, AttachmentUpload, Backend,
    BackendFactory, BoxFuture, BoxStream, CHUNK_BYTES, Calendar, CalendarEvent, CalendarEventId,
    CalendarId, CallDirection, CallId, CallInfo, CallKind, CallSecurity, CallSignal, Capabilities,
    ConnectionState, Conversation, ConversationId, ConversationKind, ConversationPage, DataSheet,
    EndToEndInfo, Error, ErrorKind, Event, IceServer, IdentityProvider, KeyBackupState, Member,
    Mention, Message, MessageId, MuteSetting, NewPoll, OutgoingMessage, Person, Presence,
    PrivacySettings, Reaction, ReactionAction, RecoveryKey, Result, SecurityInfo, SecurityPolicy,
    Sender, SignInMethod, SignInOutcome, SignInPrompt, Space, SpaceChildKind, SpaceRoom,
    SsoOptions, TimeRange, TransportInfo, Verification, VerificationEmoji, VerificationId,
};

use crate::wire::MAX_NESTED_ITEMS;

/// The account of [`FakeBackend`].
pub const FAKE_ACCOUNT: &str = "acct-1@example.invalid";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Counts a dropped (cancelled) call.
struct CancelGuard(Arc<AtomicUsize>);

impl Drop for CancelGuard {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// A backend with one account and generated data.
pub struct FakeBackend {
    /// Conversations and messages generated per list call.
    pub list_size: usize,
    /// Size of a generated attachment.
    pub attachment_size: usize,
    /// Whether the optional operations work (else the trait defaults answer).
    pub optional: bool,
    /// Reactions on each generated message, children of the space and `via` servers of the
    /// space room, for the tests of the element limit of a frame.
    pub nested: usize,
    /// The generated message with this number gets more reactions than one frame holds.
    pub huge_message: Option<usize>,
    /// What `list_members` answers, and whether `list_members_cut` says it was cut.
    pub members: Vec<Member>,
    pub members_cut: bool,
    /// What `conversations_page` answers; `None` leaves it unsupported.
    pub page: Option<ConversationPage>,
    /// Calls seen, as `name` or `name:argument`.
    pub calls: Mutex<Vec<String>>,
    /// Calls of `hang` that were cancelled.
    pub cancelled: Arc<AtomicUsize>,
    /// The last settings the interface sent.
    pub privacy: Mutex<Option<PrivacySettings>>,
    pub policy: Mutex<Option<SecurityPolicy>>,
    #[doc(hidden)]
    pub subscribers: Mutex<Vec<mpsc::UnboundedSender<Event>>>,
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self {
            list_size: 250,
            attachment_size: 3 * CHUNK_BYTES + 5,
            optional: true,
            nested: 0,
            huge_message: None,
            members_cut: false,
            page: None,
            members: vec![Member {
                person: Person {
                    id: AccountId("p0@example.invalid".into()),
                    display_name: "Demo Person 0".into(),
                    detail: None,
                },
                verification: Verification::Unverified,
            }],
            calls: Mutex::new(Vec::new()),
            cancelled: Arc::new(AtomicUsize::new(0)),
            privacy: Mutex::new(None),
            policy: Mutex::new(None),
            subscribers: Mutex::new(Vec::new()),
        }
    }
}

impl FakeBackend {
    /// Sends `event` to every open event stream.
    pub fn push_event(&self, event: &Event) {
        lock(&self.subscribers).retain(|s| s.send(event.clone()).is_ok());
    }

    /// Ends every open event stream.
    pub fn end_events(&self) {
        lock(&self.subscribers).clear();
    }

    fn note(&self, call: impl Into<String>) {
        lock(&self.calls).push(call.into());
    }

    #[allow(clippy::unused_self)]
    fn check(&self, account: &AccountId) -> Result<()> {
        if account.0 == FAKE_ACCOUNT {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::NotFound, "no such account"))
        }
    }

    fn optional<T>(&self, what: &'static str, value: T) -> Result<T> {
        if self.optional {
            Ok(value)
        } else {
            Err(Error::new(
                ErrorKind::Unsupported,
                format!("this backend does not offer: {what}"),
            ))
        }
    }

    #[must_use]
    pub fn account() -> Account {
        Account {
            id: AccountId(FAKE_ACCOUNT.into()),
            display_name: "Demo Person".into(),
            kind: AccountKind::Personal,
            active: true,
        }
    }

    /// The `i`-th generated message, for comparisons.
    #[must_use]
    pub fn message(i: usize) -> Message {
        Message {
            id: MessageId(format!("m{i}")),
            conversation: ConversationId("c0".into()),
            sender: Sender {
                id: Some(AccountId("peer@example.invalid".into())),
                name: "Demo Peer".into(),
            },
            text: format!("Synthetic message number {i}. Lorem ipsum dolor sit amet, consectetur."),
            sent_at_ms: Some(1_700_000_000_000 + i as i64),
            ..Message::default()
        }
    }

    /// The `i`-th generated conversation.
    #[must_use]
    pub fn conversation(i: usize) -> Conversation {
        Conversation {
            id: ConversationId(format!("c{i}")),
            title: format!("Demo conversation {i}"),
            kind: ConversationKind::Group,
            last_activity_ms: Some(1_700_000_000_000),
            preview: Some("Synthetic preview".into()),
            muted: false,
            unread: (i % 5) as u32,
        }
    }

    /// The capabilities the fake reports.
    #[must_use]
    pub fn caps() -> Capabilities {
        Capabilities {
            attachments: true,
            max_attachment_bytes: 10 * 1024 * 1024,
            reactions: true,
            ..Capabilities::default()
        }
    }
}

impl Backend for FakeBackend {
    fn id(&self) -> &'static str {
        "fake"
    }

    fn capabilities(&self) -> Capabilities {
        Self::caps()
    }

    fn data_sheet(&self) -> DataSheet {
        DataSheet {
            backend: "fake".into(),
            flows: Vec::new(),
        }
    }

    fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>> {
        self.note("accounts");
        Box::pin(async { Ok(vec![Self::account()]) })
    }

    fn begin_sign_in(
        &self,
        method: SignInMethod,
        _: AccountKind,
    ) -> BoxFuture<'_, Result<SignInPrompt>> {
        self.note("begin_sign_in");
        Box::pin(async move {
            Ok(SignInPrompt {
                id: 7,
                method,
                url: "https://login.example.invalid/".into(),
                user_code: Some("ABCD-1234".into()),
                expires_in_secs: Some(900),
                needs_response: method == SignInMethod::Browser,
                hint: String::new(),
            })
        })
    }

    fn complete_sign_in<'a>(
        &'a self,
        _: &'a SignInPrompt,
        response: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Account>> {
        self.note(format!("complete_sign_in:{}", response.unwrap_or("-")));
        Box::pin(async { Ok(Self::account()) })
    }

    fn sign_in_with_password<'a>(
        &'a self,
        user: &'a str,
        _password: &'a str,
        _kind: AccountKind,
    ) -> BoxFuture<'a, Result<Account>> {
        // (The password is never noted: the tests check it is not logged.)
        self.note(format!("sign_in_with_password:{user}"));
        Box::pin(async move { self.optional("sign_in_with_password", Self::account()) })
    }

    fn continue_sign_in<'a>(
        &'a self,
        prompt: &'a SignInPrompt,
        input: &'a str,
    ) -> BoxFuture<'a, Result<SignInOutcome>> {
        self.note(format!("continue_sign_in:{input}"));
        let prompt = prompt.clone();
        Box::pin(async move {
            Ok(if input == "last" {
                SignInOutcome::Done(Self::account())
            } else {
                SignInOutcome::Next(SignInPrompt {
                    user_code: Some("code".into()),
                    ..prompt
                })
            })
        })
    }

    fn sign_out<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<()>> {
        self.note("sign_out");
        Box::pin(async move { self.check(account) })
    }

    fn conversations<'a>(
        &'a self,
        account: &'a AccountId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        self.note(format!("conversations:{limit}"));
        Box::pin(async move {
            self.check(account)?;
            Ok((0..self.list_size.min(limit))
                .map(Self::conversation)
                .collect())
        })
    }

    fn conversations_page<'a>(
        &'a self,
        account: &'a AccountId,
        _cursor: Option<&'a str>,
        _limit: usize,
    ) -> BoxFuture<'a, Result<ConversationPage>> {
        self.note("conversations_page");
        Box::pin(async move {
            self.check(account)?;
            self.page.clone().ok_or_else(|| {
                Error::new(
                    ErrorKind::Unsupported,
                    "conversations_page is not supported",
                )
            })
        })
    }

    fn messages<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        self.note(format!("messages:{limit}"));
        Box::pin(async move {
            self.check(account)?;
            // The latest `limit` messages, oldest first (the list is `list_size` long).
            let n = self.list_size.min(limit);
            Ok((self.list_size - n..self.list_size)
                .map(|i| Message {
                    reactions: if self.huge_message == Some(i) {
                        vec![Reaction::default(); MAX_NESTED_ITEMS + 1]
                    } else {
                        vec![Reaction::default(); self.nested]
                    },
                    ..Self::message(i)
                })
                .collect())
        })
    }

    fn send_message<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        text: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("send_message:{text}"));
        Box::pin(async move {
            self.check(account)?;
            // `peer:<conversation>:<text>`: a message of the peer arrives as an event.
            if let Some((conv, body)) = text.strip_prefix("peer:").and_then(|t| t.split_once(':')) {
                let mut m = Self::message(0);
                m.id = MessageId(format!("ev-{body}"));
                m.conversation = ConversationId(conv.to_string());
                m.text = body.to_string();
                m.sent_at_ms = None;
                self.push_event(&Event::Message(m));
                return Ok(());
            }
            match text {
                "crash" => std::process::exit(101),
                "freeze" => std::thread::sleep(std::time::Duration::from_secs(3600)),
                "hang" => {
                    let _guard = CancelGuard(self.cancelled.clone());
                    std::future::pending::<()>().await;
                }
                "fail" => return Err(Error::new(ErrorKind::NotFound, "no conversation")),
                _ => {}
            }
            Ok(())
        })
    }

    fn mark_read<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
    ) -> BoxFuture<'a, Result<()>> {
        self.note("mark_read");
        Box::pin(async move { self.check(account) })
    }

    fn presence<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
        self.note("presence");
        Box::pin(async move { self.check(account).map(|()| Presence::Available) })
    }

    fn set_presence<'a>(
        &'a self,
        account: &'a AccountId,
        presence: Option<Presence>,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("set_presence:{presence:?}"));
        Box::pin(async move { self.check(account) })
    }

    fn events<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Event>>> {
        self.note("events");
        Box::pin(async move {
            self.check(account)?;
            let (tx, rx) = mpsc::unbounded_channel();
            let _ = tx.send(Event::Connection(ConnectionState::Connected));
            lock(&self.subscribers).push(tx);
            Ok(futures::stream::unfold(
                rx,
                |mut rx| async move { rx.recv().await.map(|e| (e, rx)) },
            )
            .boxed())
        })
    }

    fn security<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: Option<&'a ConversationId>,
    ) -> BoxFuture<'a, Result<SecurityInfo>> {
        self.note(format!(
            "security:{}",
            conversation.map_or("-", |c| c.0.as_str())
        ));
        Box::pin(async move {
            self.check(account)?;
            Ok(SecurityInfo {
                transport: TransportInfo {
                    secure: true,
                    tls_version: Some("TLS 1.3".into()),
                    key_exchange: None,
                    post_quantum: false,
                    host: "chat.example.invalid".into(),
                },
                end_to_end: EndToEndInfo {
                    enabled: false,
                    method: None,
                    post_quantum: false,
                    verification: Verification::NotApplicable,
                },
            })
        })
    }

    fn set_privacy<'a>(
        &'a self,
        account: &'a AccountId,
        settings: &'a PrivacySettings,
    ) -> BoxFuture<'a, Result<()>> {
        self.note("set_privacy");
        Box::pin(async move {
            self.check(account)?;
            *lock(&self.privacy) = Some(settings.clone());
            Ok(())
        })
    }

    fn set_security_policy<'a>(
        &'a self,
        account: &'a AccountId,
        policy: &'a SecurityPolicy,
    ) -> BoxFuture<'a, Result<()>> {
        self.note("set_security_policy");
        Box::pin(async move {
            self.check(account)?;
            *lock(&self.policy) = Some(*policy);
            Ok(())
        })
    }

    fn send_attachment<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        upload: &'a AttachmentUpload,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("send_attachment:{}", upload.name));
        Box::pin(async move {
            self.check(account)?;
            self.optional("send_attachment", ())
        })
    }

    fn fetch_attachment<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        _: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        self.note("fetch_attachment");
        Box::pin(async move {
            self.check(account)?;
            self.optional("fetch_attachment", ())?;
            if self.attachment_size as u64 > max_bytes {
                return Err(Error::new(ErrorKind::InvalidInput, "file above the limit"));
            }
            let size = self.attachment_size;
            let chunks = (0..size).step_by(CHUNK_BYTES).map(move |offset| {
                let len = CHUNK_BYTES.min(size - offset);
                Ok(AttachmentChunk {
                    offset: offset as u64,
                    data: (0..len).map(|i| ((offset + i) % 251) as u8).collect(),
                })
            });
            Ok(futures::stream::iter(chunks).boxed())
        })
    }

    fn fetch_thumbnail<'a>(
        &'a self,
        account: &'a AccountId,
        c: &'a ConversationId,
        a: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        self.note("fetch_thumbnail");
        Box::pin(async move {
            self.check(account)?;
            self.optional("fetch_thumbnail", ())?;
            let mut stream = self.fetch_attachment(account, c, a, max_bytes).await?;
            // A thumbnail is the first chunk only.
            let first = stream.next().await;
            Ok(futures::stream::iter(first).boxed())
        })
    }

    fn send_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("send_message_with:{}", message.text));
        Box::pin(async move {
            self.check(account)?;
            self.optional("send_message_with", ())
        })
    }

    fn edit_message<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        _: &'a MessageId,
        text: &'a str,
        _: &'a [Mention],
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("edit_message:{text}"));
        Box::pin(async move {
            self.check(account)?;
            self.optional("edit_message", ())
        })
    }

    fn edit_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        _: &'a MessageId,
        edit: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!(
            "edit_message_with:{}:{}",
            edit.text,
            edit.format.is_some()
        ));
        Box::pin(async move {
            self.check(account)?;
            self.optional("edit_message_with", ())
        })
    }

    fn delete_message<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        _: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        self.note("delete_message");
        Box::pin(async move {
            self.check(account)?;
            self.optional("delete_message", ())
        })
    }

    fn react<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        _: &'a MessageId,
        emoji: &'a str,
        action: ReactionAction,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("react:{emoji}:{action:?}"));
        Box::pin(async move {
            self.check(account)?;
            self.optional("react", ())
        })
    }

    fn mark_unread<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        unread: bool,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("mark_unread:{unread}"));
        Box::pin(async move {
            self.check(account)?;
            self.optional("mark_unread", ())
        })
    }

    fn set_muted<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        mute: MuteSetting,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("set_muted:{mute:?}"));
        Box::pin(async move {
            self.check(account)?;
            self.optional("set_muted", ())
        })
    }

    fn send_in_thread<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        root: &'a MessageId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("send_in_thread:{}:{}", root.0, message.text));
        Box::pin(async move {
            self.check(account)?;
            self.optional("send_in_thread", ())
        })
    }

    fn pin_message<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        _: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        self.note("pin_message");
        Box::pin(async move {
            self.check(account)?;
            self.optional("pin_message", ())
        })
    }

    fn unpin_message<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        _: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        self.note("unpin_message");
        Box::pin(async move {
            self.check(account)?;
            self.optional("unpin_message", ())
        })
    }

    fn list_pinned<'a>(
        &'a self,
        account: &'a AccountId,
        c: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        self.note("list_pinned");
        Box::pin(async move {
            self.check(account)?;
            self.optional(
                "list_pinned",
                vec![Message {
                    id: MessageId("pinned".into()),
                    conversation: c.clone(),
                    text: "pinned".into(),
                    ..Message::default()
                }],
            )
        })
    }

    fn create_poll<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        poll: &'a NewPoll,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("create_poll:{}", poll.question));
        Box::pin(async move {
            self.check(account)?;
            self.optional("create_poll", ())
        })
    }

    fn vote_poll<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        _: &'a MessageId,
        options: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("vote_poll:{}", options.join(",")));
        Box::pin(async move {
            self.check(account)?;
            self.optional("vote_poll", ())
        })
    }

    fn close_poll<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        _: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        self.note("close_poll");
        Box::pin(async move {
            self.check(account)?;
            self.optional("close_poll", ())
        })
    }

    fn search_people<'a>(
        &'a self,
        account: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Person>>> {
        self.note(format!("search_people:{query}"));
        Box::pin(async move {
            self.check(account)?;
            self.optional(
                "search_people",
                (0..limit.min(3))
                    .map(|i| Person {
                        id: AccountId(format!("p{i}@example.invalid")),
                        display_name: format!("Demo Person {i}"),
                        detail: None,
                    })
                    .collect(),
            )
        })
    }

    fn start_verification<'a>(
        &'a self,
        account: &'a AccountId,
        with: &'a AccountId,
    ) -> BoxFuture<'a, Result<VerificationId>> {
        self.note(format!("start_verification:{}", with.0));
        Box::pin(async move {
            self.check(account)?;
            self.optional("start_verification", VerificationId("v1".into()))
        })
    }

    fn accept_verification<'a>(
        &'a self,
        account: &'a AccountId,
        verification: &'a VerificationId,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("accept_verification:{}", verification.0));
        Box::pin(async move {
            self.check(account)?;
            self.optional("accept_verification", ())
        })
    }

    fn verification_emojis<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a VerificationId,
    ) -> BoxFuture<'a, Result<Vec<VerificationEmoji>>> {
        self.note("verification_emojis");
        Box::pin(async move {
            self.check(account)?;
            self.optional(
                "verification_emojis",
                vec![VerificationEmoji {
                    symbol: "D".into(),
                    description: "Dog".into(),
                }],
            )
        })
    }

    fn confirm_verification<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a VerificationId,
        matches: bool,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("confirm_verification:{matches}"));
        Box::pin(async move {
            self.check(account)?;
            self.optional("confirm_verification", ())
        })
    }

    fn cancel_verification<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a VerificationId,
    ) -> BoxFuture<'a, Result<()>> {
        self.note("cancel_verification");
        Box::pin(async move {
            self.check(account)?;
            self.optional("cancel_verification", ())
        })
    }

    fn list_members<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<Member>>> {
        self.note("list_members");
        Box::pin(async move {
            self.check(account)?;
            self.optional("list_members", self.members.clone())
        })
    }

    fn list_members_cut<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<(Vec<Member>, bool)>> {
        Box::pin(async move {
            let members = self.list_members(account, conversation).await?;
            Ok((members, self.members_cut))
        })
    }

    fn sso_options(&self) -> BoxFuture<'_, Result<SsoOptions>> {
        self.note("sso_options");
        Box::pin(async move {
            self.optional(
                "sso_options",
                SsoOptions {
                    password: true,
                    sso: true,
                    providers: vec![IdentityProvider {
                        id: "demo".into(),
                        name: "Demo".into(),
                    }],
                },
            )
        })
    }

    fn begin_sso_sign_in<'a>(
        &'a self,
        provider: Option<&'a str>,
        redirect: &'a str,
    ) -> BoxFuture<'a, Result<SignInPrompt>> {
        self.note(format!("begin_sso_sign_in:{}", provider.unwrap_or("")));
        Box::pin(async move {
            self.optional(
                "begin_sso_sign_in",
                SignInPrompt {
                    id: 1,
                    method: SignInMethod::Browser,
                    url: format!("https://sso.example.invalid/?r={redirect}"),
                    user_code: None,
                    expires_in_secs: None,
                    hint: String::new(),
                    needs_response: true,
                },
            )
        })
    }

    fn list_spaces<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Vec<Space>>> {
        self.note("list_spaces");
        Box::pin(async move {
            self.check(account)?;
            self.optional(
                "list_spaces",
                vec![Space {
                    id: ConversationId("!space:example.invalid".into()),
                    name: "Demo Space".into(),
                    parents: Vec::new(),
                    children: vec![ConversationId("c0".into()); self.nested.max(1)],
                    invited: false,
                }],
            )
        })
    }

    fn space_hierarchy<'a>(
        &'a self,
        account: &'a AccountId,
        space: &'a ConversationId,
        _: usize,
    ) -> BoxFuture<'a, Result<Vec<SpaceRoom>>> {
        self.note("space_hierarchy");
        Box::pin(async move {
            self.check(account)?;
            self.optional(
                "space_hierarchy",
                vec![SpaceRoom {
                    id: ConversationId(format!("{}-child", space.0)),
                    name: "Demo Room".into(),
                    topic: None,
                    kind: SpaceChildKind::Room,
                    joined_members: 2,
                    joined: false,
                    suggested: false,
                    via: vec!["example.invalid".into(); self.nested.max(1)],
                }],
            )
        })
    }

    fn join_space_room<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a ConversationId,
        _: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        self.note("join_space_room");
        Box::pin(async move {
            self.check(account)?;
            self.optional("join_space_room", ())
        })
    }

    fn start_call<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        kind: CallKind,
    ) -> BoxFuture<'a, Result<CallInfo>> {
        self.note("start_call");
        Box::pin(async move {
            self.check(account)?;
            self.optional(
                "start_call",
                CallInfo {
                    id: CallId("call-1".into()),
                    conversation: conversation.clone(),
                    direction: CallDirection::Outgoing,
                    kind,
                    peer: "Demo Person".into(),
                    group: false,
                    security: CallSecurity::TransportOnly,
                },
            )
        })
    }

    fn accept_call<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a CallId,
        _: CallKind,
    ) -> BoxFuture<'a, Result<()>> {
        self.note("accept_call");
        Box::pin(async move {
            self.check(account)?;
            self.optional("accept_call", ())
        })
    }

    fn decline_call<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a CallId,
    ) -> BoxFuture<'a, Result<()>> {
        self.note("decline_call");
        Box::pin(async move {
            self.check(account)?;
            self.optional("decline_call", ())
        })
    }

    fn hangup<'a>(&'a self, account: &'a AccountId, _: &'a CallId) -> BoxFuture<'a, Result<()>> {
        self.note("hangup");
        Box::pin(async move {
            self.check(account)?;
            self.optional("hangup", ())
        })
    }

    fn send_call_signal<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a CallId,
        _: &'a str,
        _: &'a CallSignal,
    ) -> BoxFuture<'a, Result<()>> {
        self.note("send_call_signal");
        Box::pin(async move {
            self.check(account)?;
            self.optional("send_call_signal", ())
        })
    }

    fn call_ice_servers<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<IceServer>>> {
        self.note("call_ice_servers");
        Box::pin(async move {
            self.check(account)?;
            self.optional(
                "call_ice_servers",
                vec![IceServer {
                    urls: vec!["stun:stun.example.invalid:3478".into()],
                    username: None,
                    credential: None,
                }],
            )
        })
    }

    fn key_backup_state<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<KeyBackupState>> {
        self.note("key_backup_state");
        Box::pin(async move {
            self.check(account)?;
            self.optional("key_backup_state", KeyBackupState::Disabled)
        })
    }

    fn enable_key_backup<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<RecoveryKey>> {
        self.note("enable_key_backup");
        Box::pin(async move {
            self.check(account)?;
            self.optional(
                "enable_key_backup",
                RecoveryKey::new("DEMO KEY 0000".into()),
            )
        })
    }

    fn restore_key_backup<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a RecoveryKey,
    ) -> BoxFuture<'a, Result<()>> {
        self.note("restore_key_backup");
        Box::pin(async move {
            self.check(account)?;
            self.optional("restore_key_backup", ())
        })
    }

    fn list_calendars<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<Calendar>>> {
        self.note("list_calendars");
        Box::pin(async move {
            self.check(account)?;
            self.optional(
                "list_calendars",
                vec![Calendar {
                    id: CalendarId("cal".into()),
                    name: "Demo".into(),
                    writable: true,
                    primary: true,
                }],
            )
        })
    }

    fn list_events<'a>(
        &'a self,
        account: &'a AccountId,
        range: TimeRange,
    ) -> BoxFuture<'a, Result<Vec<CalendarEvent>>> {
        self.note("list_events");
        Box::pin(async move {
            self.check(account)?;
            self.optional(
                "list_events",
                vec![CalendarEvent {
                    id: CalendarEventId("e1".into()),
                    title: Some("Demo event".into()),
                    start_ms: range.start_ms,
                    end_ms: range.end_ms,
                    ..CalendarEvent::default()
                }],
            )
        })
    }

    fn create_event<'a>(
        &'a self,
        account: &'a AccountId,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        self.note("create_event");
        Box::pin(async move {
            self.check(account)?;
            let mut stored = event.clone();
            stored.id = CalendarEventId("e-new".into());
            stored.etag = Some("1".into());
            self.optional("create_event", stored)
        })
    }

    fn update_event<'a>(
        &'a self,
        account: &'a AccountId,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        self.note("update_event");
        Box::pin(async move {
            self.check(account)?;
            let mut stored = event.clone();
            stored.etag = Some("2".into());
            self.optional("update_event", stored)
        })
    }

    fn delete_event<'a>(
        &'a self,
        account: &'a AccountId,
        _: &'a CalendarId,
        _: &'a CalendarEventId,
        etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<()>> {
        self.note(format!("delete_event:{}", etag.unwrap_or("-")));
        Box::pin(async move {
            self.check(account)?;
            self.optional("delete_event", ())
        })
    }
}

/// A factory for [`FakeBackend`]; the profile `known` exists.
pub struct FakeFactory;

impl BackendFactory for FakeFactory {
    fn id(&self) -> &'static str {
        "fake"
    }

    fn create(&self, _profile: &str) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(FakeBackend::default()))
    }

    fn profiles(&self) -> Vec<String> {
        vec!["known".into(), "other".into()]
    }
}
