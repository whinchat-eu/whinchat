// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`TalkBackend`] and [`TalkFactory`]: the protocol traits for Nextcloud Talk.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    Account, AccountId, AccountKind, AttachmentChunk, AttachmentId, AttachmentUpload, Backend,
    BackendFactory, BoxFuture, BoxStream, Calendar, CalendarEvent, CalendarEventId, CalendarId,
    CallId, CallInfo, CallKind, CallSecurity, CallSignal, Capabilities, Conversation,
    ConversationId, DataCategory, DataFlow, DataSheet, EndToEndInfo, Error, ErrorKind, Event,
    IceServer, Mention, Message, MessageId, MuteSetting, NewPoll, OutgoingMessage, Person,
    Presence, PrivacySettings, ReactionAction, Result, SecurityInfo, SecurityPolicy, SignInMethod,
    SignInPrompt, TimeRange, TransportInfo, Verification, option,
};

use crate::client::{Env, Inner, Timing, lock};
use crate::events;
use crate::profile;
use crate::secret::{self, SecretStore};
use crate::server::Server;

/// The backend id.
pub const ID: &str = "talk";

/// A Nextcloud Talk account on one server. One instance holds one account;
/// create one instance per account (see the crate docs for the server
/// address).
pub struct TalkBackend {
    pub(crate) inner: Arc<Inner>,
    /// The whole conversation list of the last first page, for the next pages.
    pages: whinchat_protocol::PageSnapshot,
}

impl std::fmt::Debug for TalkBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TalkBackend").finish_non_exhaustive()
    }
}

impl Drop for TalkBackend {
    fn drop(&mut self) {
        self.inner.stop_stream();
        self.inner.drop_calls();
    }
}

fn system_env(profile: &str) -> Env {
    Env {
        secrets: Arc::from(secret::open(profile)),
        state_dir: profile::default_dir(),
        extra_roots: Vec::new(),
        direct: false,
        timing: Timing::default(),
    }
}

impl TalkBackend {
    /// The instance of `profile`, on the server it was signed in on (kept
    /// in the profile file). Without a stored server, [`Backend::begin_sign_in`]
    /// fails until the instance is made with [`Self::with_server`].
    pub fn new(profile: &str) -> Result<Self> {
        Self::build(
            profile,
            system_env(profile),
            None,
            SecurityPolicy::default(),
        )
    }

    /// The instance of `profile` for the Nextcloud server `server` (what the
    /// person typed: `cloud.example.org`, `https://cloud.example.org/nc`).
    /// The address is validated against `policy`: `http://` needs
    /// `allow_unprotected`. A password stored under `profile` for another
    /// server is not used.
    pub fn with_server(profile: &str, server: &str, policy: SecurityPolicy) -> Result<Self> {
        Self::build(profile, system_env(profile), Some(server), policy)
    }

    pub(crate) fn build(
        profile: &str,
        env: Env,
        server: Option<&str>,
        policy: SecurityPolicy,
    ) -> Result<Self> {
        profile::check_name(profile)?;
        let server = match server {
            Some(s) => Some(Server::parse(s, policy)?),
            None => env
                .state_dir
                .as_deref()
                .and_then(|d| profile::read_server(d, profile)),
        };
        let inner = Inner::new(profile, env, server)?;
        lock(&inner.state).policy = policy;
        Ok(Self {
            inner: Arc::new(inner),
            pages: whinchat_protocol::PageSnapshot::default(),
        })
    }

    /// The folder an `AttachmentSource::Path` of `send_attachment` must lie
    /// in (made if missing, owner-only): the interface copies the file here
    /// first. `Unsupported` for a backend without a state folder. See
    /// [`crate::attachments`](mod@crate).
    pub fn staging_dir(&self) -> Result<PathBuf> {
        self.inner.staging_dir()
    }

    /// Whether the app password goes to the system keyring. `false` means
    /// no keyring works here: the sign-in then lives in memory until the
    /// process ends.
    pub fn uses_keyring(&self) -> bool {
        self.inner.env.secrets.is_keyring() && !lock(&self.inner.state).memory_only
    }
}

impl Backend for TalkBackend {
    fn id(&self) -> &'static str {
        ID
    }

    fn capabilities(&self) -> Capabilities {
        // The message actions follow what the server's Talk said it can do
        // (nothing before it was asked) and the person's switches.
        let talk = self
            .inner
            .known_caps()
            .filter(crate::actions::TalkCaps::talk);
        let privacy = self.inner.privacy();
        let offers = |what: &str| talk.as_ref().is_some_and(|c| c.has(what));
        let on = |key: &str| privacy.feature_enabled(key);
        let files = on(feature::ATTACHMENTS);
        let calendar = on(feature::CALENDAR);
        let calls = self.inner.call_abilities();
        Capabilities {
            call_audio: calls.audio,
            call_video: calls.video,
            call_screen_share: calls.screen_share,
            call_group: calls.group,
            // Talk's own signaling keeps the connection id of a call, so a second offer on it is
            // a renegotiation the other side answers. Through a signaling server (the group
            // path) nothing was tried: not offered.
            call_reoffer: calls.audio && !calls.group,
            // Talk's calls are DTLS-SRTP to the other side or to the server's media relay;
            // the server sees (or can see) the media. Never end to end.
            call_security: if calls.audio {
                CallSecurity::TransportOnly
            } else {
                CallSecurity::None
            },
            conversation_paging: true,
            conversation_search: true,
            attachments: files,
            max_attachment_bytes: if files {
                crate::attachments::MAX_BYTES
            } else {
                0
            },
            // The switch itself: with it off, reading stays here (see `mark_read`).
            read_receipts: true,
            presence: on(feature::PRESENCE),
            replies: offers("chat-replies"),
            mentions: talk.is_some(),
            people_search: talk.is_some(),
            polls: offers("talk-polls"),
            reactions: offers("reactions") && on(feature::REACTIONS),
            edit_messages: offers("edit-messages") && on(feature::EDIT),
            delete_messages: offers("delete-messages") && on(feature::EDIT),
            mute_chats: offers("notification-levels"),
            calendar,
            calendar_read: calendar,
            calendar_write: calendar,
            // Talk reads Markdown in a message (once the server said it is a Talk).
            rich_text: if talk.is_some() {
                crate::rich::TALK_RICH_TEXT
            } else {
                whinchat_protocol::RichText::default()
            },
            ..Capabilities::default()
        }
    }

    fn data_sheet(&self) -> DataSheet {
        let hosts: Vec<String> = lock(&self.inner.state)
            .server
            .iter()
            .map(Server::host)
            .collect();
        let call_hosts: Vec<String> = hosts
            .iter()
            .cloned()
            .chain(lock(&self.inner.calls).hosts.iter().cloned())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let flow = |key: &str, categories: Vec<DataCategory>, optional: bool| DataFlow {
            feature: key.to_string(),
            hosts: hosts.clone(),
            categories,
            third_party: false,
            optional,
        };
        DataSheet {
            backend: ID.to_string(),
            flows: vec![
                flow("sign-in", vec![DataCategory::Account], false),
                flow(
                    "messages",
                    vec![DataCategory::Messages, DataCategory::Contacts],
                    false,
                ),
                // The files go to the same server (WebDAV, the sharing API,
                // the preview endpoint); the host is the messages' own, so
                // the code of the calls asks the switch.
                flow(feature::ATTACHMENTS, vec![DataCategory::Files], true),
                flow(feature::READ_RECEIPTS, vec![DataCategory::Presence], true),
                flow(feature::PRESENCE, vec![DataCategory::Presence], true),
                flow(feature::REACTIONS, vec![DataCategory::Messages], true),
                flow(feature::EDIT, vec![DataCategory::Messages], true),
                // CalDAV, on the same host with the same app password.
                flow(feature::CALENDAR, vec![DataCategory::Calendar], true),
                flow(feature::CALENDAR_SYNC, vec![DataCategory::Calendar], true),
                // Call signaling goes to the server; the STUN and TURN servers and the signaling
                // server (if any) are the ones the server announces, so the sheet lists those it
                // has announced so far. The media itself is sent by the media process.
                DataFlow {
                    hosts: call_hosts,
                    ..flow(
                        feature::CALLS,
                        vec![DataCategory::Metadata, DataCategory::Presence],
                        true,
                    )
                },
            ],
        }
    }

    fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>> {
        Box::pin(async move {
            Ok(match self.inner.session().await {
                Ok(s) => vec![Account {
                    id: AccountId(s.user),
                    display_name: s.display_name,
                    kind: s.kind,
                    active: true,
                }],
                Err(e) if e.kind() == ErrorKind::NotSignedIn => Vec::new(),
                Err(e) => return Err(e),
            })
        })
    }

    fn begin_sign_in(
        &self,
        method: SignInMethod,
        kind: AccountKind,
    ) -> BoxFuture<'_, Result<SignInPrompt>> {
        Box::pin(self.inner.begin_sign_in(method, kind))
    }

    fn complete_sign_in<'a>(
        &'a self,
        prompt: &'a SignInPrompt,
        _response: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Account>> {
        Box::pin(self.inner.complete_sign_in(prompt))
    }

    fn sign_out<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.pages.clear();
            self.inner.sign_out().await
        })
    }

    fn conversations<'a>(
        &'a self,
        account: &'a AccountId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            // (What the server's Talk offers is learnt here, so the
            // interface finds the message actions in `capabilities` once it
            // has the room list; a failure shows in the list's own request.)
            let _ = self.inner.talk_caps().await;
            self.inner.conversations(limit).await
        })
    }

    fn conversations_page<'a>(
        &'a self,
        account: &'a AccountId,
        cursor: Option<&'a str>,
        limit: usize,
    ) -> BoxFuture<'a, Result<whinchat_protocol::ConversationPage>> {
        Box::pin(async move {
            whinchat_protocol::paging::check_cursor(cursor)?;
            self.inner.session_for(account).await?;
            let all = if let Some(all) = self.pages.kept(account, cursor) {
                all
            } else {
                let _ = self.inner.talk_caps().await;
                let all = self.inner.all_conversations().await?;
                self.pages.keep(account, &all);
                all
            };
            whinchat_protocol::page_of(all, cursor, limit)
        })
    }

    fn search_conversations<'a>(
        &'a self,
        account: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            let all = self.inner.all_conversations().await?;
            Ok(whinchat_protocol::search_titles(all, query, limit))
        })
    }

    fn messages<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        Box::pin(async move {
            let s = self.inner.session_for(account).await?;
            self.inner.messages(&s, conversation, limit).await
        })
    }

    fn send_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        text: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.send_message(conversation, text).await
        })
    }

    fn send_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.send_with(conversation, message).await
        })
    }

    fn edit_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        text: &'a str,
        mentions: &'a [Mention],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.edit(conversation, message, text, mentions).await
        })
    }

    fn edit_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        edit: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.edit_with(conversation, message, edit).await
        })
    }

    fn delete_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.delete(conversation, message).await
        })
    }

    fn react<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        emoji: &'a str,
        action: ReactionAction,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.react(conversation, message, emoji, action).await
        })
    }

    fn set_muted<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        mute: MuteSetting,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.set_muted(conversation, mute).await
        })
    }

    fn create_poll<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        poll: &'a NewPoll,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.create_poll(conversation, poll).await
        })
    }

    fn vote_poll<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        options: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.vote_poll(conversation, message, options).await
        })
    }

    fn close_poll<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.close_poll(conversation, message).await
        })
    }

    fn search_people<'a>(
        &'a self,
        account: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Person>>> {
        Box::pin(async move {
            let s = self.inner.session_for(account).await?;
            self.inner.search_people(&s, query, limit).await
        })
    }

    fn send_attachment<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        upload: &'a AttachmentUpload,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let s = self.inner.session_for(account).await?;
            self.inner.send_attachment(&s, conversation, upload).await
        })
    }

    fn fetch_attachment<'a>(
        &'a self,
        account: &'a AccountId,
        _conversation: &'a ConversationId,
        attachment: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        Box::pin(async move {
            let s = self.inner.session_for(account).await?;
            self.inner.fetch_attachment(&s, attachment, max_bytes).await
        })
    }

    fn fetch_thumbnail<'a>(
        &'a self,
        account: &'a AccountId,
        _conversation: &'a ConversationId,
        attachment: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.fetch_thumbnail(attachment, max_bytes).await
        })
    }

    fn mark_read<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.mark_read(conversation).await
        })
    }

    fn presence<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.presence().await
        })
    }

    fn set_presence<'a>(
        &'a self,
        account: &'a AccountId,
        presence: Option<Presence>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.set_presence(presence).await
        })
    }

    fn list_calendars<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<Calendar>>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.calendars().await
        })
    }

    fn list_events<'a>(
        &'a self,
        account: &'a AccountId,
        range: TimeRange,
    ) -> BoxFuture<'a, Result<Vec<CalendarEvent>>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.events(range).await
        })
    }

    fn create_event<'a>(
        &'a self,
        account: &'a AccountId,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.create(event).await
        })
    }

    fn update_event<'a>(
        &'a self,
        account: &'a AccountId,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.update(event).await
        })
    }

    fn delete_event<'a>(
        &'a self,
        account: &'a AccountId,
        calendar: &'a CalendarId,
        event: &'a CalendarEventId,
        etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.delete_event(calendar, event, etag).await
        })
    }

    fn events<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Event>>> {
        Box::pin(async move {
            let session = self.inner.session_for(account).await?;
            let stream = self.inner.start_stream();
            let rx = events::spawn(self.inner.clone(), session, stream);
            let stream =
                futures::stream::unfold(
                    rx,
                    |mut rx| async move { rx.recv().await.map(|e| (e, rx)) },
                );
            Ok(Box::pin(stream) as BoxStream<'static, Event>)
        })
    }

    fn start_call<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        kind: CallKind,
    ) -> BoxFuture<'a, Result<CallInfo>> {
        Box::pin(async move {
            let s = self.inner.session_for(account).await?;
            self.inner.start_call(&s, conversation, kind).await
        })
    }

    fn accept_call<'a>(
        &'a self,
        account: &'a AccountId,
        call: &'a CallId,
        kind: CallKind,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let s = self.inner.session_for(account).await?;
            self.inner.accept_call(&s, call, kind).await
        })
    }

    fn decline_call<'a>(
        &'a self,
        account: &'a AccountId,
        call: &'a CallId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.decline_call(call);
            Ok(())
        })
    }

    fn hangup<'a>(&'a self, account: &'a AccountId, call: &'a CallId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.hangup(call).await;
            Ok(())
        })
    }

    fn send_call_signal<'a>(
        &'a self,
        account: &'a AccountId,
        call: &'a CallId,
        peer: &'a str,
        signal: &'a CallSignal,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.send_call_signal(call, peer, signal)
        })
    }

    fn call_ice_servers<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<IceServer>>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            if !self.inner.call_abilities().audio {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "This server's Talk does not offer calls",
                ));
            }
            self.inner.call_ice().await
        })
    }

    fn security<'a>(
        &'a self,
        account: &'a AccountId,
        _conversation: Option<&'a ConversationId>,
    ) -> BoxFuture<'a, Result<SecurityInfo>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            let server = self.inner.server()?;
            // The latest real connection's handshake (or one made now).
            let hs = self.inner.handshake(&server).await;
            let secure = server.is_https();
            Ok(SecurityInfo {
                transport: TransportInfo {
                    secure,
                    tls_version: hs.as_ref().map(|h| h.version.clone()),
                    key_exchange: hs
                        .as_ref()
                        .map(|h| h.group.clone())
                        .filter(|g| !g.is_empty()),
                    post_quantum: hs
                        .as_ref()
                        .is_some_and(whinchat_tls::Handshake::post_quantum),
                    host: server.host(),
                },
                // Talk's standard rooms are readable by the server.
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
        Box::pin(async move {
            self.inner.session_for(account).await?;
            lock(&self.inner.state).privacy = settings.clone();
            Ok(())
        })
    }

    fn set_security_policy<'a>(
        &'a self,
        account: &'a AccountId,
        policy: &'a SecurityPolicy,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            lock(&self.inner.state).policy = *policy;
            Ok(())
        })
    }
}

/// Creates [`TalkBackend`] instances.
pub struct TalkFactory {
    pub(crate) state_dir: Option<PathBuf>,
    pub(crate) secrets: fn(&str) -> Arc<dyn SecretStore>,
}

impl Default for TalkFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl TalkFactory {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state_dir: profile::default_dir(),
            secrets: |p| Arc::from(secret::open(p)),
        }
    }

    /// A new instance for the person's server address (see
    /// [`TalkBackend::with_server`]); [`BackendFactory::create`] cannot take
    /// one.
    pub fn create_for_server(
        &self,
        profile: &str,
        server: &str,
        policy: SecurityPolicy,
    ) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(TalkBackend::build(
            profile,
            self.env(profile),
            Some(server),
            policy,
        )?))
    }

    /// The file that holds the server of `profile` (it need not exist);
    /// `None` for a name that is not a profile's or without a config dir.
    #[must_use]
    pub fn profile_file(&self, profile: &str) -> Option<PathBuf> {
        profile::valid_name(profile)
            .then_some(self.state_dir.as_deref())
            .flatten()
            .map(|d| profile::path(d, profile))
    }

    /// The folder of `profile` (its file and its staging folder); it need not exist.
    /// `None` for a name that is not a profile's or without a config dir.
    #[must_use]
    pub fn profile_folder(&self, profile: &str) -> Option<PathBuf> {
        whinchat_protocol::paths::file_profile_dir_in(self.state_dir.as_deref()?, profile)
    }

    /// The staging folder of `profile` (`<state dir>/<profile>/staging`, see
    /// `staging_dir` of the backend); it need not exist. `None` for a name that is
    /// not a profile's. A front end copies a file there before it sends it by path.
    #[must_use]
    pub fn staging_path(&self, profile: &str) -> Option<PathBuf> {
        whinchat_protocol::paths::talk_staging_in(self.state_dir.as_deref()?, profile)
    }

    fn env(&self, profile: &str) -> Env {
        Env {
            secrets: (self.secrets)(profile),
            state_dir: self.state_dir.clone(),
            extra_roots: Vec::new(),
            direct: false,
            timing: Timing::default(),
        }
    }
}

impl BackendFactory for TalkFactory {
    fn id(&self) -> &'static str {
        ID
    }

    fn create(&self, profile: &str) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(TalkBackend::build(
            profile,
            self.env(profile),
            None,
            SecurityPolicy::default(),
        )?))
    }

    /// Reads `server` (the address) and the policy from the options; without
    /// a server it is [`create`](Self::create) with the policy.
    fn create_with(
        &self,
        profile: &str,
        options: &BTreeMap<String, String>,
    ) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(TalkBackend::build(
            profile,
            self.env(profile),
            options.get(option::SERVER).map(String::as_str),
            option::policy(options),
        )?))
    }

    /// Deletes the profile's folder (its file and its staging folder) and the
    /// keyring secret of `profile`.
    fn remove_profile(&self, profile: &str) -> Result<()> {
        profile::check_name(profile)?;
        if let Some(dir) = &self.state_dir {
            profile::remove_folder(dir, profile);
        }
        (self.secrets)(profile).delete().map_err(|_| {
            Error::new(
                ErrorKind::Service,
                "The stored sign-in could not be removed from the keyring",
            )
        })
    }

    fn profiles(&self) -> Vec<String> {
        self.state_dir
            .as_deref()
            .map_or_else(Vec::new, profile::list)
    }
}
