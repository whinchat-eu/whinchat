// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`TelegramBackend`] and [`TelegramFactory`]: the protocol traits for Telegram.

use std::collections::BTreeMap;
use std::sync::Arc;

use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    Account, AccountId, AccountKind, AttachmentChunk, AttachmentId, AttachmentUpload, Backend,
    BackendFactory, BoxFuture, BoxStream, Capabilities, Conversation, ConversationId, DataCategory,
    DataFlow, DataSheet, Error, ErrorKind, Event, MAX_ATTACHMENT_BYTES, Mention, Message,
    MessageId, MuteSetting, NewPoll, OutgoingMessage, Presence, PrivacySettings, ReactionAction,
    Result, SecurityInfo, SecurityPolicy, SignInMethod, SignInOutcome, SignInPrompt, option,
};

use crate::core::{Core, Env, Timing};
use crate::profile;
use crate::secret::{self, SystemCredentials};

/// The backend id.
pub const ID: &str = "telegram";

/// Where Telegram's data centers are (the networks Telegram publishes; TDLib
/// connects to their addresses, no host name is looked up for them) and the
/// host names TDLib uses besides. A constant, never contacted by this crate's
/// tests.
pub const DATA_CENTERS: &[&str] = &[
    "149.154.160.0/20",
    "91.108.4.0/22",
    "91.108.8.0/22",
    "91.108.12.0/22",
    "91.108.16.0/22",
    "91.108.20.0/22",
    "91.108.56.0/22",
    "95.161.64.0/20",
    "185.76.151.0/24",
    "*.telegram.org",
    "*.telegram-cdn.org",
];

/// Hosts TDLib asks for a current address list when no data center answers
/// (blocked network): public DNS-over-HTTPS and static configuration files of
/// third parties. TDLib has no switch to turn this off.
pub const CONFIG_FALLBACK_HOSTS: &[&str] = &[
    "dns.google",
    "mozilla.cloudflare-dns.com",
    "firebaseremoteconfig.googleapis.com",
    "firestore.googleapis.com",
    "software-download.microsoft.com",
];

/// A Telegram account. One instance holds one account.
pub struct TelegramBackend {
    core: Arc<Core>,
}

impl std::fmt::Debug for TelegramBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelegramBackend").finish_non_exhaustive()
    }
}

impl Drop for TelegramBackend {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

fn system_env(profile: &str) -> Env {
    Env {
        td: crate::tdjson::factory(),
        credentials: Arc::new(SystemCredentials),
        key_store: secret::database_key_store(profile),
        root: profile::default_root(),
        timing: Timing::default(),
        proxy: None,
    }
}

impl TelegramBackend {
    /// The instance of `profile` (a name of letters, digits, `-` and `_`).
    pub fn new(profile: &str) -> Result<Self> {
        Self::with_env(profile, system_env(profile), SecurityPolicy::default())
    }

    /// The folder `AttachmentSource::Path` must lie in
    /// (`<data dir>/whinchat/telegram/<profile>/staging`, made owner-only): the
    /// interface copies a file here first. `Unsupported` without a data folder.
    pub fn staging_dir(&self) -> Result<std::path::PathBuf> {
        self.core.staging_dir()
    }

    /// The staging folder of `profile`; it need not exist yet.
    pub fn staging_path(profile: &str) -> Option<std::path::PathBuf> {
        // The same rule the front end uses to name the folder (`whinchat_protocol::paths`).
        whinchat_protocol::paths::staging_path(ID, profile)
    }

    pub(crate) fn with_env(profile: &str, env: Env, policy: SecurityPolicy) -> Result<Self> {
        let core = Core::new(profile, env)?;
        core.set_policy(policy);
        Ok(Self { core })
    }
}

impl Backend for TelegramBackend {
    fn id(&self) -> &'static str {
        ID
    }

    fn capabilities(&self) -> Capabilities {
        let privacy = self.core.privacy();
        let files = privacy.feature_enabled(feature::ATTACHMENTS);
        Capabilities {
            conversation_paging: true,
            conversation_search: true,
            read_receipts: true,
            replies: true,
            mentions: true,
            pins: true,
            polls: true,
            reactions: privacy.feature_enabled(feature::REACTIONS),
            edit_messages: privacy.feature_enabled(feature::EDIT),
            delete_messages: privacy.feature_enabled(feature::EDIT),
            stepwise_sign_in: true,
            rich_text: crate::rich::TELEGRAM_RICH_TEXT,
            // EXPERIMENTAL, never run against a real TDLib.
            mark_unread: true,
            mute_chats: true,
            // EXPERIMENTAL, never run against a real TDLib.
            attachments: files,
            max_attachment_bytes: if files { MAX_ATTACHMENT_BYTES } else { 0 },
            // A recording goes out as a voice note (`inputMessageVoiceNote`); EXPERIMENTAL like the rest.
            voice_messages: files,
            // Not offered: people search, typing, own presence, link previews, calendar, calls.
            ..Capabilities::default()
        }
    }

    fn data_sheet(&self) -> DataSheet {
        let hosts: Vec<String> = DATA_CENTERS.iter().map(ToString::to_string).collect();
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
                flow(
                    "sign-in",
                    vec![DataCategory::Account, DataCategory::Metadata],
                    false,
                ),
                flow(
                    "messages",
                    vec![DataCategory::Messages, DataCategory::Contacts],
                    false,
                ),
                flow(feature::READ_RECEIPTS, vec![DataCategory::Presence], true),
                flow(feature::PRESENCE, vec![DataCategory::Presence], true),
                flow(feature::REACTIONS, vec![DataCategory::Messages], true),
                flow(feature::EDIT, vec![DataCategory::Messages], true),
                flow(feature::ATTACHMENTS, vec![DataCategory::Files], true),
                DataFlow {
                    feature: "config-fallback".into(),
                    hosts: CONFIG_FALLBACK_HOSTS
                        .iter()
                        .map(ToString::to_string)
                        .collect(),
                    categories: vec![DataCategory::Metadata],
                    third_party: true,
                    optional: false,
                },
            ],
        }
    }

    fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>> {
        let core = self.core.clone();
        Box::pin(async move { core.accounts().await })
    }

    fn begin_sign_in(
        &self,
        _method: SignInMethod,
        _kind: AccountKind,
    ) -> BoxFuture<'_, Result<SignInPrompt>> {
        let core = self.core.clone();
        Box::pin(async move { core.begin_sign_in().await })
    }

    fn complete_sign_in<'a>(
        &'a self,
        _prompt: &'a SignInPrompt,
        _response: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Account>> {
        Box::pin(async {
            Err(Error::new(
                ErrorKind::Unsupported,
                "Telegram signs in step by step (continue_sign_in)",
            ))
        })
    }

    fn continue_sign_in<'a>(
        &'a self,
        prompt: &'a SignInPrompt,
        input: &'a str,
    ) -> BoxFuture<'a, Result<SignInOutcome>> {
        let core = self.core.clone();
        Box::pin(async move { core.continue_sign_in(prompt, input).await })
    }

    fn sign_out<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move { core.sign_out(account).await })
    }

    fn conversations<'a>(
        &'a self,
        account: &'a AccountId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        let core = self.core.clone();
        Box::pin(async move { core.conversations(account, limit).await })
    }

    fn conversations_page<'a>(
        &'a self,
        account: &'a AccountId,
        cursor: Option<&'a str>,
        limit: usize,
    ) -> BoxFuture<'a, Result<whinchat_protocol::ConversationPage>> {
        let core = self.core.clone();
        Box::pin(async move {
            whinchat_protocol::paging::check_cursor(cursor)?;
            core.conversations_page(account, cursor, limit).await
        })
    }

    fn search_conversations<'a>(
        &'a self,
        account: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        let core = self.core.clone();
        Box::pin(async move { core.search_conversations(account, query, limit).await })
    }

    fn messages<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        let core = self.core.clone();
        Box::pin(async move { core.messages(account, conversation, limit).await })
    }

    fn send_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        text: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move {
            let message = OutgoingMessage {
                text: text.to_string(),
                ..OutgoingMessage::default()
            };
            core.send(account, conversation, &message).await
        })
    }

    fn send_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move { core.send(account, conversation, message).await })
    }

    fn edit_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        text: &'a str,
        mentions: &'a [Mention],
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        let edit = OutgoingMessage {
            text: text.to_string(),
            mentions: mentions.to_vec(),
            ..OutgoingMessage::default()
        };
        Box::pin(async move { core.edit(account, conversation, message, &edit).await })
    }

    fn edit_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        edit: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move { core.edit(account, conversation, message, edit).await })
    }

    fn delete_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move { core.delete(account, conversation, message).await })
    }

    fn react<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        emoji: &'a str,
        action: ReactionAction,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move {
            core.react(account, conversation, message, emoji, action)
                .await
        })
    }

    fn pin_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move { core.pin(account, conversation, message, true).await })
    }

    fn unpin_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move { core.pin(account, conversation, message, false).await })
    }

    fn list_pinned<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        let core = self.core.clone();
        Box::pin(async move { core.pinned(account, conversation).await })
    }

    fn create_poll<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        poll: &'a NewPoll,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move { core.create_poll(account, conversation, poll).await })
    }

    fn vote_poll<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        options: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move {
            core.vote_poll(account, conversation, message, options)
                .await
        })
    }

    fn close_poll<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move { core.close_poll(account, conversation, message).await })
    }

    fn mark_read<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move { core.mark_read(account, conversation).await })
    }

    fn mark_unread<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        unread: bool,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move { core.mark_unread(account, conversation, unread).await })
    }

    fn set_muted<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        mute: MuteSetting,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move { core.set_muted(account, conversation, mute).await })
    }

    fn presence<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
        let core = self.core.clone();
        Box::pin(async move {
            core.ready(account).await?;
            Ok(Core::presence())
        })
    }

    fn set_presence<'a>(
        &'a self,
        _account: &'a AccountId,
        _presence: Option<Presence>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async {
            Err(Error::new(
                ErrorKind::Unsupported,
                "Telegram's own status cannot be set",
            ))
        })
    }

    fn events<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Event>>> {
        let core = self.core.clone();
        Box::pin(async move {
            let rx = core.events(account).await?;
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
        let core = self.core.clone();
        Box::pin(async move { core.security(account, conversation) })
    }

    fn set_privacy<'a>(
        &'a self,
        _account: &'a AccountId,
        settings: &'a PrivacySettings,
    ) -> BoxFuture<'a, Result<()>> {
        self.core.set_privacy(settings);
        Box::pin(async { Ok(()) })
    }

    fn set_security_policy<'a>(
        &'a self,
        _account: &'a AccountId,
        policy: &'a SecurityPolicy,
    ) -> BoxFuture<'a, Result<()>> {
        self.core.set_policy(*policy);
        Box::pin(async { Ok(()) })
    }

    fn send_attachment<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        upload: &'a AttachmentUpload,
    ) -> BoxFuture<'a, Result<()>> {
        let core = self.core.clone();
        Box::pin(async move { core.send_attachment(account, conversation, upload).await })
    }

    fn fetch_attachment<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        attachment: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        let core = self.core.clone();
        Box::pin(async move {
            core.fetch_attachment(account, conversation, attachment, max_bytes, false)
                .await
        })
    }

    fn fetch_thumbnail<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        attachment: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        let core = self.core.clone();
        Box::pin(async move {
            core.fetch_attachment(account, conversation, attachment, max_bytes, true)
                .await
        })
    }
}

/// Creates [`TelegramBackend`]s.
pub struct TelegramFactory {
    env: Box<dyn Fn(&str) -> Env + Send + Sync>,
    proxy: Option<crate::proxy::ProxyPolicy>,
}

impl Default for TelegramFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl TelegramFactory {
    pub fn new() -> Self {
        Self {
            env: Box::new(system_env),
            proxy: None,
        }
    }

    /// Routes every account of this factory through TDLib's own proxy setting
    /// (`apply_proxy`); without it TDLib's setting is left as it is.
    #[must_use]
    pub fn with_proxy(mut self, proxy: crate::proxy::ProxyPolicy) -> Self {
        self.proxy = Some(proxy);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_env(env: impl Fn(&str) -> Env + Send + Sync + 'static) -> Self {
        Self {
            env: Box::new(env),
            proxy: None,
        }
    }
}

impl BackendFactory for TelegramFactory {
    fn id(&self) -> &'static str {
        ID
    }

    fn create(&self, profile: &str) -> Result<Arc<dyn Backend>> {
        self.create_with(profile, &BTreeMap::new())
    }

    fn create_with(
        &self,
        profile: &str,
        options: &BTreeMap<String, String>,
    ) -> Result<Arc<dyn Backend>> {
        let mut env = (self.env)(profile);
        if self.proxy.is_some() {
            env.proxy.clone_from(&self.proxy);
        }
        Ok(Arc::new(TelegramBackend::with_env(
            profile,
            env,
            option::policy(options),
        )?))
    }

    /// Deletes the profile's folder (database, marker, staging) and the keyring key of `profile`.
    fn remove_profile(&self, profile: &str) -> Result<()> {
        if !profile::valid_name(profile) {
            return Err(Error::new(ErrorKind::InvalidInput, "Not a profile name"));
        }
        let env = (self.env)(profile);
        if let Some(root) = &env.root {
            profile::remove_profile(root, profile);
        }
        env.key_store.delete().map_err(|_| {
            Error::new(
                ErrorKind::Service,
                "The stored key could not be removed from the keyring",
            )
        })
    }

    fn profiles(&self) -> Vec<String> {
        profile::default_root().map_or_else(Vec::new, |r| profile::list(&r))
    }
}
