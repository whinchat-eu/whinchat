// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`MatrixBackend`] and [`MatrixFactory`]: the protocol traits for Matrix.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    Account, AccountId, AccountKind, AttachmentChunk, AttachmentId, AttachmentUpload, Backend,
    BackendFactory, BoxFuture, BoxStream, CallId, CallInfo, CallKind, CallSecurity, CallSignal,
    Capabilities, Conversation, ConversationId, DataCategory, DataFlow, DataSheet, Error,
    ErrorKind, Event, IceServer, KeyBackupState, Member, Mention, Message, MessageId, MuteSetting,
    NewPoll, OutgoingMessage, Person, Presence, PrivacySettings, ReactionAction, RecoveryKey,
    Result, RichText, SecurityInfo, SecurityPolicy, SignInMethod, SignInPrompt, VerificationEmoji,
    VerificationId, option,
};
use whinchat_protocol::{Space, SpaceRoom, SsoOptions};

use crate::client::{Env, Inner, Timing, lock};
use crate::ops::MAX_ATTACHMENT;
use crate::profile;
use crate::secret::{self, SecretStore};
use crate::server::Server;
use crate::sync;

/// The backend id.
pub const ID: &str = "matrix";

/// A Matrix account on one homeserver. One instance holds one account;
/// create one instance per account (see the crate docs).
pub struct MatrixBackend {
    pub(crate) inner: Arc<Inner>,
    /// The whole conversation list of the last first page, for the next pages.
    pages: whinchat_protocol::PageSnapshot,
}

impl std::fmt::Debug for MatrixBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MatrixBackend").finish_non_exhaustive()
    }
}

impl Drop for MatrixBackend {
    fn drop(&mut self) {
        self.inner.stop_stream();
    }
}

fn system_env(profile: &str) -> Env {
    Env {
        secrets: Arc::from(secret::open(profile)),
        state_dir: profile::default_dir(),
        data_dir: profile::default_data_dir(),
        extra_roots: Vec::new(),
        direct: false,
        timing: Timing::default(),
    }
}

impl MatrixBackend {
    /// The instance of `profile`, on the homeserver it was signed in on (kept
    /// in the profile file). Without a stored server, signing in fails until
    /// the instance is made with [`Self::with_server`].
    pub fn new(profile: &str) -> Result<Self> {
        Self::build(
            profile,
            system_env(profile),
            None,
            SecurityPolicy::default(),
        )
    }

    /// The instance of `profile` for the homeserver `server` (what the
    /// person typed: `matrix.example.org`, `https://matrix.example.org`).
    /// The address is validated against `policy`: `http://` needs
    /// `allow_unprotected`. A sign-in stored for another server is not used.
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

    /// Whether the sign-in goes to the system keyring. `false` means no
    /// keyring works here: the sign-in and the SDK's store then live in
    /// memory until the process ends.
    pub fn uses_keyring(&self) -> bool {
        self.inner.env.secrets.is_keyring() && !lock(&self.inner.state).memory_only
    }

    /// The folder `AttachmentSource::Path` files must lie in, when the
    /// backend has a data directory.
    pub fn staging_dir(&self) -> Option<PathBuf> {
        self.inner.staging_dir()
    }
}

fn no_browser<T: Send + 'static>() -> BoxFuture<'static, Result<T>> {
    Box::pin(async {
        Err(Error::new(
            ErrorKind::Unsupported,
            "Matrix signs in with a user name and a password, or with single sign-on in the browser",
        ))
    })
}

/// The switches of the data sheet that have no key in [`feature`].
const PEOPLE_SEARCH: &str = "people-search";
const SSO_SIGN_IN: &str = "sso-sign-in";

impl MatrixBackend {
    /// Whether the person's privacy switch "Calls" is on.
    fn calls_enabled(&self) -> bool {
        self.inner.privacy().feature_enabled(feature::CALLS)
    }

    /// The account, and the person's switch `key` is on: checked before any request.
    async fn allowed(&self, account: &AccountId, key: &str) -> Result<()> {
        self.inner.session_for(account).await?;
        self.inner.allow(key)
    }
}

impl Backend for MatrixBackend {
    fn id(&self) -> &'static str {
        ID
    }

    fn capabilities(&self) -> Capabilities {
        // What the person switched off in the data sheet is not offered.
        let privacy = self.inner.privacy();
        let on = |key: &str| privacy.feature_enabled(key);
        let files = on(feature::ATTACHMENTS);
        Capabilities {
            conversation_paging: true,
            conversation_search: true,
            reactions: on(feature::REACTIONS),
            attachments: files,
            voice_messages: files,
            read_receipts: true,
            // Typing is only received (the trait has no call that sends it): no switch to show.
            typing_indicator: false,
            presence: on(feature::PRESENCE),
            replies: true,
            mentions: true,
            pins: true,
            threads: true,
            polls: true,
            people_search: on(PEOPLE_SEARCH),
            edit_messages: on(feature::EDIT),
            delete_messages: on(feature::EDIT),
            max_attachment_bytes: if files { MAX_ATTACHMENT } else { 0 },
            password_sign_in: true,
            device_verification: true,
            key_backup: true,
            mute_chats: true,
            mark_unread: true,
            sso_sign_in: on(SSO_SIGN_IN),
            spaces: true,
            rich_text: RichText::all(),
            // One-to-one calls (`m.call.*`, VoIP version 1). The media is DTLS-SRTP between
            // the two programs: not end-to-end, even in an encrypted room (that protects only
            // the signalling). No group calls (MatrixRTC needs a LiveKit client). Video only
            // from the start of a call, and the shared screen goes out on that video track in
            // place of the camera. A new offer on a running call (an ICE restart) travels as
            // `m.call.negotiate` (`call_reoffer`).
            // The person's switch "Calls" turns every call function off for the account.
            call_audio: self.calls_enabled(),
            call_reoffer: self.calls_enabled(),
            call_video: self.calls_enabled() && crate::call::VIDEO,
            call_screen_share: self.calls_enabled() && crate::call::VIDEO,
            call_security: if self.calls_enabled() {
                CallSecurity::TransportOnly
            } else {
                CallSecurity::None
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
        let flow = |key: &str, categories: Vec<DataCategory>, optional: bool| DataFlow {
            feature: key.to_string(),
            hosts: hosts.clone(),
            categories,
            third_party: false,
            optional,
        };
        // Only the homeserver the person configured: no third party, and the
        // media of a room are on the same server. What the homeserver passes
        // on to other homeservers (federation) is its own business.
        DataSheet {
            backend: ID.to_string(),
            flows: vec![
                flow("sign-in", vec![DataCategory::Account], false),
                flow(
                    "messages",
                    vec![
                        DataCategory::Messages,
                        DataCategory::Contacts,
                        DataCategory::Metadata,
                    ],
                    false,
                ),
                flow(feature::ATTACHMENTS, vec![DataCategory::Files], true),
                flow(feature::REACTIONS, vec![DataCategory::Messages], true),
                flow(feature::EDIT, vec![DataCategory::Messages], true),
                flow(feature::READ_RECEIPTS, vec![DataCategory::Presence], true),
                flow(feature::PRESENCE, vec![DataCategory::Presence], true),
                flow(PEOPLE_SEARCH, vec![DataCategory::Contacts], true),
                // Single sign-on: the homeserver only; the identity provider
                // is reached by the browser, not by this program.
                flow(SSO_SIGN_IN, vec![DataCategory::Account], true),
                // Only when the person sets up or restores a key backup.
                flow("key-backup", vec![DataCategory::Account], false),
                // Call signalling goes through the homeserver; the media goes straight to the
                // other person or through the TURN servers the homeserver hands out.
                flow(
                    "calls",
                    vec![DataCategory::Metadata, DataCategory::Contacts],
                    true,
                ),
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
        _method: SignInMethod,
        _kind: AccountKind,
    ) -> BoxFuture<'_, Result<SignInPrompt>> {
        no_browser()
    }

    fn complete_sign_in<'a>(
        &'a self,
        prompt: &'a SignInPrompt,
        response: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Account>> {
        Box::pin(async move {
            let Some(address) = response else {
                return no_browser().await;
            };
            self.inner.allow(SSO_SIGN_IN)?;
            self.inner.complete_sso(prompt, address).await
        })
    }

    fn sso_options(&self) -> BoxFuture<'_, Result<SsoOptions>> {
        Box::pin(async move {
            self.inner.allow(SSO_SIGN_IN)?;
            self.inner.sso_options().await
        })
    }

    fn begin_sso_sign_in<'a>(
        &'a self,
        provider: Option<&'a str>,
        redirect: &'a str,
    ) -> BoxFuture<'a, Result<SignInPrompt>> {
        Box::pin(async move {
            self.inner.allow(SSO_SIGN_IN)?;
            self.inner.begin_sso(provider, redirect)
        })
    }

    fn sign_in_with_password<'a>(
        &'a self,
        user: &'a str,
        password: &'a str,
        kind: AccountKind,
    ) -> BoxFuture<'a, Result<Account>> {
        Box::pin(self.inner.sign_in_password(user, password, kind))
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
            let (c, s) = self.inner.ready(account).await?;
            self.inner.conversations(&c, &s, limit).await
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
            let (c, s) = self.inner.ready(account).await?;
            let all = if let Some(all) = self.pages.kept(account, cursor) {
                all
            } else {
                let all = self.inner.all_conversations(&c, &s).await?;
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
            let (c, s) = self.inner.ready(account).await?;
            let all = self.inner.all_conversations(&c, &s).await?;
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
            let (c, s) = self.inner.ready_rooms(account).await?;
            self.inner.messages(&c, &s, conversation, limit).await
        })
    }

    fn send_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        text: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let message = OutgoingMessage {
                text: text.to_string(),
                ..OutgoingMessage::default()
            };
            self.send_message_with(account, conversation, &message)
                .await
        })
    }

    fn send_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.send_message(&c, conversation, message).await
        })
    }

    fn mark_read<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.mark_read(&c, conversation).await
        })
    }

    fn presence<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
        Box::pin(async move {
            // (Switched off: the homeserver is not asked.)
            self.inner.session_for(account).await?;
            if !self.inner.privacy().feature_enabled(feature::PRESENCE) {
                return Ok(Presence::Unknown);
            }
            let (c, s) = self.inner.ready(account).await?;
            self.inner.presence(&c, &s).await
        })
    }

    fn set_presence<'a>(
        &'a self,
        account: &'a AccountId,
        presence: Option<Presence>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.allowed(account, feature::PRESENCE).await?;
            let (c, _) = self.inner.ready(account).await?;
            self.inner.set_presence(&c, presence).await
        })
    }

    fn events<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Event>>> {
        Box::pin(async move {
            let (client, session) = self.inner.ready(account).await?;
            let stream = self.inner.start_stream();
            let crate::client::NewStream {
                generation,
                tx,
                rx,
                stop,
            } = stream;
            sync::spawn_loop(
                self.inner.clone(),
                client,
                session.user,
                generation,
                tx,
                stop,
            );
            let stream =
                futures::stream::unfold(
                    rx,
                    |mut rx| async move { rx.recv().await.map(|e| (e, rx)) },
                );
            Ok(Box::pin(stream) as BoxStream<'static, Event>)
        })
    }

    fn security<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: Option<&'a ConversationId>,
    ) -> BoxFuture<'a, Result<SecurityInfo>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.security(&c, conversation).await
        })
    }

    fn set_privacy<'a>(
        &'a self,
        account: &'a AccountId,
        settings: &'a PrivacySettings,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            // Kept without a request: the server may be out of reach at the start, and the
            // capabilities follow these switches.
            self.inner.session_for(account).await?;
            lock(&self.inner.state).privacy = settings.clone();
            // The next sync request says whether we show as online (local; a client built
            // later reads the settings itself).
            match self.inner.client.get() {
                Some(client) => client
                    .set_presence(crate::client::sync_presence(settings), None, false)
                    .await
                    .map_err(|e| crate::client::map_err(&e)),
                None => Ok(()),
            }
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

    fn send_attachment<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        upload: &'a AttachmentUpload,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.allowed(account, feature::ATTACHMENTS).await?;
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.send_attachment(&c, conversation, upload).await
        })
    }

    fn fetch_attachment<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        attachment: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        Box::pin(async move {
            self.allowed(account, feature::ATTACHMENTS).await?;
            let (c, s) = self.inner.ready_rooms(account).await?;
            let chunks = self
                .inner
                .fetch_attachment(&c, &s, conversation, attachment, max_bytes, false)
                .await?;
            Ok(Box::pin(futures::stream::iter(chunks.into_iter().map(Ok)))
                as BoxStream<'static, Result<AttachmentChunk>>)
        })
    }

    fn fetch_thumbnail<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        attachment: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        Box::pin(async move {
            self.allowed(account, feature::ATTACHMENTS).await?;
            let (c, s) = self.inner.ready_rooms(account).await?;
            let chunks = self
                .inner
                .fetch_attachment(&c, &s, conversation, attachment, max_bytes, true)
                .await?;
            Ok(Box::pin(futures::stream::iter(chunks.into_iter().map(Ok)))
                as BoxStream<'static, Result<AttachmentChunk>>)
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
            let edit = OutgoingMessage {
                text: text.to_string(),
                mentions: mentions.to_vec(),
                ..OutgoingMessage::default()
            };
            self.allowed(account, feature::EDIT).await?;
            let (c, s) = self.inner.ready_rooms(account).await?;
            self.inner
                .edit_message(&c, &s, conversation, message, &edit)
                .await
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
            self.allowed(account, feature::EDIT).await?;
            let (c, s) = self.inner.ready_rooms(account).await?;
            self.inner
                .edit_message(&c, &s, conversation, message, edit)
                .await
        })
    }

    fn delete_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.allowed(account, feature::EDIT).await?;
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.delete_message(&c, conversation, message).await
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
            self.allowed(account, feature::REACTIONS).await?;
            let (c, s) = self.inner.ready_rooms(account).await?;
            self.inner
                .react(&c, &s, conversation, message, emoji, action)
                .await
        })
    }

    fn mark_unread<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        unread: bool,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.mark_unread(&c, conversation, unread).await
        })
    }

    fn set_muted<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        mute: MuteSetting,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.set_muted(&c, conversation, mute).await
        })
    }

    fn send_in_thread<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        root: &'a MessageId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner
                .send_in_thread(&c, conversation, root, message)
                .await
        })
    }

    fn pin_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner
                .pin_message(&c, conversation, message, true)
                .await
        })
    }

    fn unpin_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner
                .pin_message(&c, conversation, message, false)
                .await
        })
    }

    fn list_pinned<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        Box::pin(async move {
            let (c, s) = self.inner.ready_rooms(account).await?;
            self.inner.list_pinned(&c, &s, conversation).await
        })
    }

    fn create_poll<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        poll: &'a NewPoll,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.create_poll(&c, conversation, poll).await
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
            let (c, s) = self.inner.ready_rooms(account).await?;
            self.inner
                .vote_poll(&c, &s, conversation, message, options)
                .await
        })
    }

    fn close_poll<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, s) = self.inner.ready_rooms(account).await?;
            self.inner.close_poll(&c, &s, conversation, message).await
        })
    }

    fn search_people<'a>(
        &'a self,
        account: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Person>>> {
        Box::pin(async move {
            self.allowed(account, PEOPLE_SEARCH).await?;
            let (c, _) = self.inner.ready(account).await?;
            self.inner.search_people(&c, query, limit).await
        })
    }

    fn list_members<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<Member>>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.list_members(&c, conversation).await
        })
    }

    fn list_members_cut<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<(Vec<Member>, bool)>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.list_members_cut(&c, conversation).await
        })
    }

    fn list_spaces<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Vec<Space>>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.spaces(&c).await
        })
    }

    fn space_hierarchy<'a>(
        &'a self,
        account: &'a AccountId,
        space: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<SpaceRoom>>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.hierarchy(&c, space, limit).await
        })
    }

    fn join_space_room<'a>(
        &'a self,
        account: &'a AccountId,
        room: &'a ConversationId,
        via: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.join_room(&c, room, via).await
        })
    }

    fn key_backup_state<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<KeyBackupState>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready(account).await?;
            self.inner.key_backup_state(&c).await
        })
    }

    fn enable_key_backup<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<RecoveryKey>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready(account).await?;
            self.inner.enable_key_backup(&c).await
        })
    }

    fn restore_key_backup<'a>(
        &'a self,
        account: &'a AccountId,
        recovery_key: &'a RecoveryKey,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready_rooms(account).await?;
            self.inner.restore_key_backup(&c, recovery_key).await
        })
    }

    fn start_verification<'a>(
        &'a self,
        account: &'a AccountId,
        with: &'a AccountId,
    ) -> BoxFuture<'a, Result<VerificationId>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready(account).await?;
            self.inner.start_verification(&c, with).await
        })
    }

    fn accept_verification<'a>(
        &'a self,
        account: &'a AccountId,
        verification: &'a VerificationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.ready(account).await?;
            self.inner.accept_verification(verification).await
        })
    }

    fn verification_emojis<'a>(
        &'a self,
        account: &'a AccountId,
        verification: &'a VerificationId,
    ) -> BoxFuture<'a, Result<Vec<VerificationEmoji>>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.verification_emojis(verification)
        })
    }

    fn confirm_verification<'a>(
        &'a self,
        account: &'a AccountId,
        verification: &'a VerificationId,
        matches: bool,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.ready(account).await?;
            self.inner.confirm_verification(verification, matches).await
        })
    }

    fn cancel_verification<'a>(
        &'a self,
        account: &'a AccountId,
        verification: &'a VerificationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.ready(account).await?;
            self.inner.cancel_verification(verification).await
        })
    }

    fn start_call<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        kind: CallKind,
    ) -> BoxFuture<'a, Result<CallInfo>> {
        Box::pin(async move {
            if !self.calls_enabled() {
                return Err(Error::new(ErrorKind::Unsupported, "Calls are switched off"));
            }
            let (c, session) = self.inner.ready_rooms(account).await?;
            self.inner
                .start_call(&c, &session.user, conversation, kind)
                .await
        })
    }

    fn accept_call<'a>(
        &'a self,
        account: &'a AccountId,
        call: &'a CallId,
        _kind: CallKind,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.ready(account).await?;
            self.inner.accept_call(call)
        })
    }

    fn decline_call<'a>(
        &'a self,
        account: &'a AccountId,
        call: &'a CallId,
    ) -> BoxFuture<'a, Result<()>> {
        self.hangup(account, call)
    }

    fn hangup<'a>(&'a self, account: &'a AccountId, call: &'a CallId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready(account).await?;
            self.inner.end_call(&c, call).await
        })
    }

    fn send_call_signal<'a>(
        &'a self,
        account: &'a AccountId,
        call: &'a CallId,
        _peer: &'a str,
        signal: &'a CallSignal,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready(account).await?;
            self.inner.call_signal(&c, call, signal).await
        })
    }

    fn call_ice_servers<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<IceServer>>> {
        Box::pin(async move {
            let (c, _) = self.inner.ready(account).await?;
            self.inner.call_ice_servers(&c).await
        })
    }
}

/// Creates [`MatrixBackend`] instances.
pub struct MatrixFactory {
    pub(crate) state_dir: Option<PathBuf>,
    pub(crate) data_dir: Option<PathBuf>,
    pub(crate) secrets: fn(&str) -> Arc<dyn SecretStore>,
}

impl Default for MatrixFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl MatrixFactory {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state_dir: profile::default_dir(),
            data_dir: profile::default_data_dir(),
            secrets: |p| Arc::from(secret::open(p)),
        }
    }

    /// A new instance for the person's server address (see
    /// [`MatrixBackend::with_server`]); [`BackendFactory::create`] cannot
    /// take one.
    pub fn create_for_server(
        &self,
        profile: &str,
        server: &str,
        policy: SecurityPolicy,
    ) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(MatrixBackend::build(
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

    /// The config folder of `profile` (its file); it need not exist. `None` for a
    /// name that is not a profile's or without a config dir.
    #[must_use]
    pub fn profile_folder(&self, profile: &str) -> Option<PathBuf> {
        whinchat_protocol::paths::file_profile_dir_in(self.state_dir.as_deref()?, profile)
    }

    /// The staging folder of `profile` (`<data dir>/<profile>/staging`, see
    /// `staging_dir` of the backend); it need not exist. `None` for a name that is
    /// not a profile's or without a data dir. A front end copies a file there
    /// before it sends it by path.
    #[must_use]
    pub fn staging_path(&self, profile: &str) -> Option<PathBuf> {
        whinchat_protocol::paths::matrix_staging_in(self.data_dir.as_deref()?, profile)
    }

    fn env(&self, profile: &str) -> Env {
        Env {
            secrets: (self.secrets)(profile),
            state_dir: self.state_dir.clone(),
            data_dir: self.data_dir.clone(),
            extra_roots: Vec::new(),
            direct: false,
            timing: Timing::default(),
        }
    }
}

impl BackendFactory for MatrixFactory {
    fn id(&self) -> &'static str {
        ID
    }

    fn create(&self, profile: &str) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(MatrixBackend::build(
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
        Ok(Arc::new(MatrixBackend::build(
            profile,
            self.env(profile),
            options.get(option::SERVER).map(String::as_str),
            option::policy(options),
        )?))
    }

    /// Deletes the profile's folder, the SDK's store and the keyring secret of
    /// `profile`.
    fn remove_profile(&self, profile: &str) -> Result<()> {
        profile::check_name(profile)?;
        if let Some(dir) = &self.state_dir {
            profile::remove_folder(dir, profile);
        }
        if let Some(dir) = &self.data_dir {
            profile::remove_store(dir, profile);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::MemoryStore;

    fn factory(state: Option<PathBuf>) -> MatrixFactory {
        MatrixFactory {
            state_dir: state,
            data_dir: None,
            secrets: |_| Arc::new(MemoryStore::default()),
        }
    }

    fn scratch() -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("whinchat-matrix-factory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn the_capabilities_name_what_works() {
        let b = factory(None)
            .create_for_server(
                "p",
                "https://matrix.example.invalid",
                SecurityPolicy::default(),
            )
            .unwrap();
        let c = b.capabilities();
        assert!(c.edit_messages && c.delete_messages && c.reactions && c.attachments);
        assert!(c.voice_messages);
        assert!(c.password_sign_in && c.device_verification && c.mentions && c.replies);
        assert!(
            c.pins && c.threads,
            "pinned events and m.thread are supported"
        );
        assert!(c.polls, "MSC3381 polls are supported");
        assert!(!c.calendar && !c.calls);
        // One-to-one calls with audio and video (the screen on the video track), transport
        // protection only; no group calls.
        assert!(c.call_audio && c.call_video && c.call_screen_share && !c.call_group);
        assert!(c.call_reoffer, "a new offer travels as m.call.negotiate");
        assert_eq!(c.call_security, CallSecurity::TransportOnly);
        // Marked unread is room account data, a mute is a push rule of the account.
        assert!(c.mark_unread && c.mute_chats);
        assert_eq!(c.max_attachment_bytes, MAX_ATTACHMENT);
        assert_eq!(b.id(), "matrix");
    }

    #[tokio::test]
    async fn the_calls_switch_turns_the_call_functions_off() {
        let f = factory(None);
        let b = MatrixBackend::build(
            "p",
            f.env("p"),
            Some("https://matrix.example.invalid"),
            SecurityPolicy::default(),
        )
        .unwrap();
        assert!(b.capabilities().call_audio);
        lock(&b.inner.state)
            .privacy
            .disabled_features
            .insert(feature::CALLS.to_string());
        let c = b.capabilities();
        assert!(!c.call_audio && !c.call_video && !c.call_screen_share && !c.call_group);
        assert!(!c.call_reoffer);
        assert_eq!(c.call_security, CallSecurity::None);
        let started = b
            .start_call(
                &AccountId("@a:example.invalid".into()),
                &ConversationId("!r:example.invalid".into()),
                CallKind::Audio,
            )
            .await;
        assert_eq!(started.unwrap_err().kind(), ErrorKind::Unsupported);
    }

    /// Each optional switch of the data sheet, off: hidden, and refused before any request
    /// (the homeserver does not exist, so a request would fail as a network error).
    #[tokio::test]
    async fn a_switched_off_feature_is_hidden_and_refused_before_any_request() {
        let f = factory(None);
        let b = MatrixBackend::build(
            "p",
            f.env("p"),
            Some("https://matrix.example.invalid"),
            SecurityPolicy::default(),
        )
        .unwrap();
        let (a, c, m) = (
            AccountId("@a:example.invalid".into()),
            ConversationId("!r:example.invalid".into()),
            MessageId("$e".into()),
        );
        {
            let mut st = lock(&b.inner.state);
            st.loaded = true;
            st.session = Some(crate::client::Session {
                user: a.0.clone(),
                display_name: "A".into(),
                kind: AccountKind::Personal,
            });
        }
        let off = |key: &str| {
            lock(&b.inner.state).privacy = PrivacySettings {
                disabled_features: [key.to_string()].into(),
                ..PrivacySettings::default()
            };
        };
        let denied = |r: Result<()>| assert_eq!(r.unwrap_err().kind(), ErrorKind::PermissionDenied);
        let upload = AttachmentUpload {
            name: "a.txt".into(),
            mime: "text/plain".into(),
            size: 1,
            bytes_source: whinchat_protocol::AttachmentSource::Inline(b"a".to_vec()),
            voice: None,
        };
        let edit = OutgoingMessage {
            text: "x".into(),
            ..OutgoingMessage::default()
        };

        off(feature::ATTACHMENTS);
        let caps = b.capabilities();
        assert!(!caps.attachments && !caps.voice_messages && caps.reactions);
        denied(b.send_attachment(&a, &c, &upload).await);
        let att = AttachmentId("$e".into());
        denied(b.fetch_attachment(&a, &c, &att, 10).await.map(drop));
        denied(b.fetch_thumbnail(&a, &c, &att, 10).await.map(drop));

        off(feature::REACTIONS);
        assert!(!b.capabilities().reactions && b.capabilities().attachments);
        denied(b.react(&a, &c, &m, "x", ReactionAction::Add).await);

        off(feature::EDIT);
        let caps = b.capabilities();
        assert!(!caps.edit_messages && !caps.delete_messages);
        denied(b.edit_message(&a, &c, &m, "x", &[]).await);
        denied(b.edit_message_with(&a, &c, &m, &edit).await);
        denied(b.delete_message(&a, &c, &m).await);

        off(PEOPLE_SEARCH);
        assert!(!b.capabilities().people_search);
        denied(b.search_people(&a, "x", 5).await.map(drop));

        off(SSO_SIGN_IN);
        assert!(!b.capabilities().sso_sign_in);
        denied(b.sso_options().await.map(drop));
        denied(
            b.begin_sso_sign_in(None, "http://127.0.0.1:1/")
                .await
                .map(drop),
        );

        off(feature::PRESENCE);
        assert!(!b.capabilities().presence);
        denied(b.set_presence(&a, Some(Presence::Available)).await);
        assert_eq!(b.presence(&a).await.unwrap(), Presence::Unknown);
    }

    /// The interface hands over the person's switches when the account starts, maybe before the
    /// homeserver is reachable. They are kept all the same: the capabilities follow them, and
    /// the restrictive start values (presence off) must not stay until the program restarts.
    #[tokio::test]
    async fn the_privacy_settings_are_kept_while_the_server_is_out_of_reach() {
        let f = factory(None);
        let b = MatrixBackend::build(
            "p",
            f.env("p"),
            Some("https://matrix.example.invalid"),
            SecurityPolicy::default(),
        )
        .unwrap();
        let a = AccountId("@a:example.invalid".into());
        {
            let mut st = lock(&b.inner.state);
            st.loaded = true;
            st.session = Some(crate::client::Session {
                user: a.0.clone(),
                display_name: "A".into(),
                kind: AccountKind::Personal,
            });
        }
        assert!(
            !b.capabilities().presence,
            "restrictive until the settings come"
        );
        b.set_privacy(&a, &PrivacySettings::default())
            .await
            .unwrap();
        assert!(b.capabilities().presence);
        assert_eq!(b.inner.privacy(), PrivacySettings::default());
    }

    #[test]
    fn the_data_sheet_lists_the_homeserver_only() {
        let b = factory(None)
            .create_for_server(
                "p",
                "https://matrix.example.invalid:8448",
                SecurityPolicy::default(),
            )
            .unwrap();
        let sheet = b.data_sheet();
        assert!(sheet.lists("matrix.example.invalid"));
        assert!(
            sheet
                .flows
                .iter()
                .all(|f| !f.third_party && f.hosts == ["matrix.example.invalid"])
        );
        // Every feature the privacy page can switch off has a flow.
        for key in [
            feature::ATTACHMENTS,
            feature::REACTIONS,
            feature::PRESENCE,
            feature::READ_RECEIPTS,
        ] {
            assert!(
                sheet.flows.iter().any(|f| f.feature == key && f.optional),
                "{key}"
            );
        }
    }

    #[test]
    fn the_data_sheet_of_an_account_without_a_server_lists_no_host() {
        let b = factory(None).create("p").unwrap();
        assert!(b.data_sheet().flows.iter().all(|f| f.hosts.is_empty()));
    }

    #[test]
    fn an_address_that_is_not_a_server_is_refused() {
        let f = factory(None);
        for bad in ["", "ftp://x.invalid", "https://u:p@x.invalid"] {
            assert!(
                f.create_for_server("p", bad, SecurityPolicy::default())
                    .is_err(),
                "{bad}"
            );
        }
        assert!(
            f.create_for_server("../x", "https://x.invalid", SecurityPolicy::default())
                .is_err()
        );
        let http = f.create_for_server("p", "http://x.invalid", SecurityPolicy::default());
        assert_eq!(
            http.err().map(|e| e.kind()),
            Some(ErrorKind::InsecureConnection)
        );
    }

    #[test]
    fn a_profile_file_is_found_and_removed() {
        let dir = scratch();
        let f = factory(Some(dir.clone()));
        assert!(f.profiles().is_empty());
        assert!(f.profile_file("../x").is_none() && f.profile_file("").is_none());
        assert!(f.profile_file("p").unwrap().ends_with("p/profile.json"));
        assert_eq!(f.profile_folder("p").unwrap(), dir.join("p"));
        assert!(f.profile_folder("../x").is_none());
        // The file appears with a successful sign-in, not before.
        f.create_for_server("p", "https://x.invalid", SecurityPolicy::default())
            .unwrap();
        assert!(f.profiles().is_empty());
        let server = Server::parse("https://x.invalid", SecurityPolicy::default()).unwrap();
        profile::write(&dir, "p", &server).unwrap();
        assert_eq!(f.profiles(), ["p"]);
        assert!(f.create("p").is_ok(), "the stored server is read back");
        f.remove_profile("p").unwrap();
        f.remove_profile("p").unwrap();
        assert!(f.profiles().is_empty());
        assert!(!dir.join("p").exists(), "the folder goes with the profile");
        assert!(f.remove_profile("../x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_new_backend_has_no_account() {
        let b = factory(None).create("p").unwrap();
        assert!(b.accounts().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn pages_need_the_account_and_a_sane_cursor() {
        let b = factory(None).create("p").unwrap();
        let c = b.capabilities();
        assert!(c.conversation_paging && c.conversation_search);
        let me = AccountId("@alice:matrix.example.invalid".into());
        let long = "1".repeat(600);
        let e = b.conversations_page(&me, Some(&long), 5).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        // Not signed in: nothing is listed and nothing is kept.
        assert!(b.conversations_page(&me, None, 5).await.is_err());
        assert!(b.search_conversations(&me, "demo", 5).await.is_err());
    }
}
