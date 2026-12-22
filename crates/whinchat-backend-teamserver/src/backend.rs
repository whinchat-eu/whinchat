// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`TeamserverBackend`] and [`TeamserverFactory`]: the protocol traits for Mattermost.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    Account, AccountId, AccountKind, AttachmentChunk, AttachmentId, AttachmentUpload, Backend,
    BackendFactory, BoxFuture, BoxStream, Capabilities, Conversation, ConversationId, DataCategory,
    DataFlow, DataSheet, EndToEndInfo, Error, ErrorKind, Event, Mention, Message, MessageId,
    MuteSetting, OutgoingMessage, Person, Presence, PrivacySettings, ReactionAction, Result,
    SecurityInfo, SecurityPolicy, SignInMethod, SignInPrompt, Space, SpaceRoom, TransportInfo,
    Verification, option,
};
use whinchat_tls::netconf::NetConf;

use crate::client::{Env, Inner, Timing, lock};
use crate::events;
use crate::profile;
use crate::secret::{self, SecretStore};
use crate::server::Server;

/// The backend id. Neutral on purpose; people see it as "Mattermost".
pub const ID: &str = "teamserver";

/// A Mattermost account on one server. One instance holds one account; create one instance per
/// account (the server address is given to the factory, see the crate docs).
pub struct TeamserverBackend {
    pub(crate) inner: Arc<Inner>,
    /// The whole conversation list of the last first page, for the next pages.
    pages: whinchat_protocol::PageSnapshot,
}

impl std::fmt::Debug for TeamserverBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TeamserverBackend").finish_non_exhaustive()
    }
}

impl Drop for TeamserverBackend {
    fn drop(&mut self) {
        self.inner.stop_stream();
    }
}

fn system_env(profile: &str, net: NetConf) -> Env {
    Env {
        secrets: Arc::from(secret::open(profile)),
        state_dir: profile::default_dir(),
        extra_roots: Vec::new(),
        direct: false,
        net,
        timing: Timing::default(),
    }
}

impl TeamserverBackend {
    /// The instance of `profile`, on the server it was signed in on (kept in the profile file).
    pub fn new(profile: &str) -> Result<Self> {
        Self::build(
            profile,
            system_env(profile, NetConf::default()),
            None,
            SecurityPolicy::default(),
        )
    }

    /// The instance of `profile` for the server `server` (what the person typed:
    /// `chat.example.org`, `https://example.org/chat`). The address is validated against
    /// `policy`: `http://` needs `allow_unprotected`. A token stored under `profile` for another
    /// server is not used.
    pub fn with_server(profile: &str, server: &str, policy: SecurityPolicy) -> Result<Self> {
        Self::build(
            profile,
            system_env(profile, NetConf::default()),
            Some(server),
            policy,
        )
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

    /// The folder an `AttachmentSource::Path` of `send_attachment` must lie in (made if missing,
    /// owner-only): the interface copies the file here first.
    pub fn staging_dir(&self) -> Result<PathBuf> {
        self.inner.staging_dir()
    }

    /// Whether the token goes to the system keyring. `false` means no keyring works here: the
    /// sign-in then lives in memory until the process ends.
    pub fn uses_keyring(&self) -> bool {
        self.inner.env.secrets.is_keyring() && !lock(&self.inner.state).memory_only
    }
}

impl Backend for TeamserverBackend {
    fn id(&self) -> &'static str {
        ID
    }

    fn capabilities(&self) -> Capabilities {
        let privacy = self.inner.privacy();
        let edit = privacy.feature_enabled(feature::EDIT);
        Capabilities {
            conversation_paging: true,
            conversation_search: true,
            attachments: true,
            max_attachment_bytes: crate::files::MAX_BYTES,
            reactions: privacy.feature_enabled(feature::REACTIONS),
            presence: privacy.feature_enabled(feature::PRESENCE),
            typing_indicator: true,
            mentions: true,
            people_search: true,
            edit_messages: edit,
            delete_messages: edit,
            password_sign_in: true,
            rich_text: crate::rich::RICH_TEXT,
            threads: true,
            pins: true,
            mute_chats: true,
            mark_unread: true,
            spaces: true,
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
        DataSheet {
            backend: ID.to_string(),
            flows: vec![
                flow("sign-in", vec![DataCategory::Account], false),
                // The REST API and the WebSocket of the same server.
                flow(
                    "messages",
                    vec![DataCategory::Messages, DataCategory::Contacts],
                    false,
                ),
                flow(feature::ATTACHMENTS, vec![DataCategory::Files], true),
                flow(feature::READ_RECEIPTS, vec![DataCategory::Presence], true),
                flow(feature::PRESENCE, vec![DataCategory::Presence], true),
                flow(feature::REACTIONS, vec![DataCategory::Messages], true),
                flow(feature::EDIT, vec![DataCategory::Messages], true),
            ],
        }
    }

    fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>> {
        Box::pin(async move {
            Ok(match self.inner.session().await {
                Ok(s) => vec![Account {
                    id: AccountId(s.user_id),
                    display_name: s.display_name,
                    kind: AccountKind::Personal,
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
        Box::pin(async {
            Err(Error::new(
                ErrorKind::Unsupported,
                "Sign in with a user name and a password or a personal access token",
            ))
        })
    }

    fn complete_sign_in<'a>(
        &'a self,
        _prompt: &'a SignInPrompt,
        _response: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Account>> {
        Box::pin(async {
            Err(Error::new(
                ErrorKind::Unsupported,
                "There is no browser sign-in",
            ))
        })
    }

    fn sign_in_with_password<'a>(
        &'a self,
        user: &'a str,
        password: &'a str,
        kind: AccountKind,
    ) -> BoxFuture<'a, Result<Account>> {
        Box::pin(self.inner.sign_in(user, password, kind))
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
            let s = self.inner.session_for(account).await?;
            self.inner.conversations(&s, limit).await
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
            let s = self.inner.session_for(account).await?;
            // Mattermost lists the channels of the account in one answer (with a few requests
            // for teams and read state): the next pages come from the kept list.
            let all = match self.pages.kept(account, cursor) {
                Some(all) => all,
                None => {
                    let all = self.inner.conversations(&s, usize::MAX).await?;
                    self.pages.keep(account, &all);
                    all
                }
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
            let s = self.inner.session_for(account).await?;
            let all = self.inner.conversations(&s, usize::MAX).await?;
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
            let s = self.inner.session_for(account).await?;
            self.inner.send_text(&s, conversation, text).await
        })
    }

    fn send_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let s = self.inner.session_for(account).await?;
            self.inner.send_with(&s, conversation, message, None).await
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
            let s = self.inner.session_for(account).await?;
            self.inner
                .send_with(&s, conversation, message, Some(root))
                .await
        })
    }

    fn edit_message<'a>(
        &'a self,
        account: &'a AccountId,
        _conversation: &'a ConversationId,
        message: &'a MessageId,
        text: &'a str,
        mentions: &'a [Mention],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            let edit = OutgoingMessage {
                text: text.to_string(),
                mentions: mentions.to_vec(),
                ..OutgoingMessage::default()
            };
            self.inner.edit(message, &edit).await
        })
    }

    fn edit_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        _conversation: &'a ConversationId,
        message: &'a MessageId,
        edit: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.edit(message, edit).await
        })
    }

    fn delete_message<'a>(
        &'a self,
        account: &'a AccountId,
        _conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.delete(message).await
        })
    }

    fn react<'a>(
        &'a self,
        account: &'a AccountId,
        _conversation: &'a ConversationId,
        message: &'a MessageId,
        emoji: &'a str,
        action: ReactionAction,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let s = self.inner.session_for(account).await?;
            self.inner.react(&s, message, emoji, action).await
        })
    }

    fn mark_read<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            // The read state is shared with the server: with the switch off it stays here.
            if !self.inner.privacy().feature_enabled(feature::READ_RECEIPTS) {
                if let Some(c) = lock(&self.inner.state)
                    .cache
                    .channels
                    .get_mut(&conversation.0)
                {
                    c.unread = 0;
                }
                return Ok(());
            }
            self.inner.mark_read(conversation).await
        })
    }

    fn mark_unread<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        unread: bool,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.mark_unread(conversation, unread).await
        })
    }

    fn set_muted<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        mute: MuteSetting,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let s = self.inner.session_for(account).await?;
            self.inner.set_muted(&s, conversation, mute).await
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

    fn pin_message<'a>(
        &'a self,
        account: &'a AccountId,
        _conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.pin(message, true).await
        })
    }

    fn unpin_message<'a>(
        &'a self,
        account: &'a AccountId,
        _conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.pin(message, false).await
        })
    }

    fn list_pinned<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        Box::pin(async move {
            let s = self.inner.session_for(account).await?;
            self.inner.list_pinned(&s, conversation).await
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
            self.inner.session_for(account).await?;
            self.inner.fetch_attachment(attachment, max_bytes).await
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
            let s = self.inner.session_for(account).await?;
            self.inner.set_presence(&s, presence).await
        })
    }

    fn list_spaces<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Vec<Space>>> {
        Box::pin(async move {
            let s = self.inner.session_for(account).await?;
            self.inner.spaces(&s).await
        })
    }

    fn space_hierarchy<'a>(
        &'a self,
        account: &'a AccountId,
        space: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<SpaceRoom>>> {
        Box::pin(async move {
            self.inner.session_for(account).await?;
            self.inner.space_hierarchy(space, limit).await
        })
    }

    fn join_space_room<'a>(
        &'a self,
        account: &'a AccountId,
        room: &'a ConversationId,
        _via: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let s = self.inner.session_for(account).await?;
            self.inner.join_channel(&s, room).await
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
            Ok(SecurityInfo {
                transport: TransportInfo {
                    secure: server.is_https(),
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
                // Mattermost's messages are readable by the server.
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

/// Creates [`TeamserverBackend`] instances.
pub struct TeamserverFactory {
    pub(crate) state_dir: Option<PathBuf>,
    pub(crate) secrets: fn(&str) -> Arc<dyn SecretStore>,
}

impl Default for TeamserverFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl TeamserverFactory {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state_dir: profile::default_dir(),
            secrets: |p| Arc::from(secret::open(p)),
        }
    }

    /// A new instance for the person's server address (see [`TeamserverBackend::with_server`]).
    pub fn create_for_server(
        &self,
        profile: &str,
        server: &str,
        policy: SecurityPolicy,
    ) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(TeamserverBackend::build(
            profile,
            self.env(profile, NetConf::default()),
            Some(server),
            policy,
        )?))
    }

    /// The folder of `profile` (its file and its staging folder); it need not exist. `None` for
    /// a name that is not a profile's or without a config dir.
    #[must_use]
    pub fn profile_folder(&self, profile: &str) -> Option<PathBuf> {
        whinchat_protocol::paths::file_profile_dir_in(self.state_dir.as_deref()?, profile)
    }

    /// The staging folder of `profile`; it need not exist.
    #[must_use]
    pub fn staging_path(&self, profile: &str) -> Option<PathBuf> {
        whinchat_protocol::paths::teamserver_staging_in(self.state_dir.as_deref()?, profile)
    }

    fn env(&self, profile: &str, net: NetConf) -> Env {
        Env {
            secrets: (self.secrets)(profile),
            state_dir: self.state_dir.clone(),
            extra_roots: Vec::new(),
            direct: false,
            net,
            timing: Timing::default(),
        }
    }
}

impl BackendFactory for TeamserverFactory {
    fn id(&self) -> &'static str {
        ID
    }

    fn create(&self, profile: &str) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(TeamserverBackend::build(
            profile,
            self.env(profile, NetConf::default()),
            None,
            SecurityPolicy::default(),
        )?))
    }

    /// Reads `server` (the address), the policy and the network settings from the options.
    fn create_with(
        &self,
        profile: &str,
        options: &BTreeMap<String, String>,
    ) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(TeamserverBackend::build(
            profile,
            self.env(profile, NetConf::from_options(options)),
            options.get(option::SERVER).map(String::as_str),
            option::policy(options),
        )?))
    }

    /// Deletes the profile's folder (its file and its staging folder) and the keyring secret.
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
