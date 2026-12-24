//! The hub's side of the message actions: quotes and mentions, edit, delete,
//! reactions, people for mentions, files in and out, previews and drafts.
//!
//! The backend decides what it can do and the capability flags say so; the core
//! asks the flags again here, so a call from a hidden control (or a script) does
//! nothing a backend did not offer. Files move only on a call. Nothing here logs
//! text, names or paths.

use std::sync::Arc;

use serde_json::{Value, json};
use whinchat_protocol::attachment::MAX_ATTACHMENT_BYTES;
use whinchat_protocol::{
    AccountId, Backend, Capabilities, ConversationId, ErrorKind, MessageId, ReactionAction,
};

use super::{Inner, lock};
use crate::core::attach::{self, AttachError, human_size};
use crate::core::decode::PREVIEW_SIDE;
use crate::core::mention;
use crate::core::state::{State, conv_key, error_key, file_key, now_ms};
use crate::core::vault::Draft;
use crate::core::{Command, MessageCommand, MessagingView};

/// The most bytes of a preview the core fetches.
const THUMB_BYTES: u64 = 8 * 1024 * 1024;
/// A transfer is reported again after this many bytes.
const PROGRESS_STEP: u64 = 128 * 1024;
/// How often the drafts are written (a change waits at most this long).
pub(super) const DRAFT_FLUSH: std::time::Duration = std::time::Duration::from_secs(2);

/// The text key and arguments that tell why a transfer failed.
pub(super) fn attach_error(e: &AttachError, upload: bool) -> (&'static str, Value) {
    match e {
        AttachError::TooBig { size, limit } => (
            "attach-error-too-big",
            json!({"size": human_size(*size), "limit": human_size(*limit)}),
        ),
        AttachError::NotAFile => ("attach-error-not-file", json!({})),
        AttachError::Unreadable => ("attach-error-unreadable", json!({})),
        AttachError::NoStaging => ("attach-error-no-staging", json!({})),
        AttachError::Save => ("attach-error-save", json!({})),
        AttachError::Backend(ErrorKind::InvalidInput) => (
            if upload {
                "attach-error-refused-up"
            } else {
                "attach-error-refused-down"
            },
            json!({}),
        ),
        AttachError::Backend(ErrorKind::PermissionDenied) => ("attach-error-off", json!({})),
        AttachError::Backend(k) => (error_key(*k), json!({})),
    }
}

struct Target {
    instance: Arc<dyn Backend>,
    account: AccountId,
    conversation: ConversationId,
    caps: Capabilities,
}

impl Inner {
    pub(super) fn message_command(self: &Arc<Self>, c: MessageCommand) {
        match c {
            MessageCommand::Send {
                account,
                conversation,
                text,
                reply_to,
                picked_json,
            } => self.send_rich(&account, &conversation, &text, &reply_to, &picked_json),
            MessageCommand::Edit {
                account,
                conversation,
                message,
                text,
                picked_json,
            } => self.edit(&account, &conversation, &message, &text, &picked_json),
            MessageCommand::Delete {
                account,
                conversation,
                message,
            } => self.delete(&account, &conversation, &message),
            MessageCommand::React {
                account,
                conversation,
                message,
                emoji,
                add,
            } => self.react(&account, &conversation, &message, &emoji, add),
            MessageCommand::SearchPeople { account, query } => self.search_people(&account, &query),
            MessageCommand::ClearPeople => self.update(State::people_clear),
            MessageCommand::SendFile {
                account,
                conversation,
                path,
            } => self.send_file(&account, &conversation, &path),
            MessageCommand::Download {
                account,
                conversation,
                message,
                attachment,
                target,
            } => self.download(&account, &conversation, &message, &attachment, &target),
            MessageCommand::Thumbnail {
                account,
                conversation,
                message,
                attachment,
            } => self.thumbnail(&account, &conversation, &message, &attachment),
            MessageCommand::CancelTransfer(id) => {
                if self.update(|s| s.cancel_transfer(id))
                    && let Some(task) = lock(&self.tasks).transfers.remove(&id)
                {
                    task.abort();
                }
            }
            MessageCommand::DismissTransfer(id) => self.update(|s| s.dismiss_transfer(id)),
            MessageCommand::SaveDraft {
                account,
                conversation,
                text,
                picked_json,
                reply_to,
            } => {
                let draft = Draft {
                    text,
                    picked: mention::parse_picked(&picked_json),
                    reply_to: Some(reply_to).filter(|r| !r.is_empty()),
                    at: now_ms(),
                };
                let key = conv_key(&account, &conversation);
                let had = self.drafts.has(&key);
                self.drafts.set(&key, draft);
                // The list marks conversations with a draft: only a draft that comes or goes
                // changes the view, not every key press.
                if had != self.drafts.has(&key) {
                    (self.on_change)();
                }
            }
            MessageCommand::FlushDrafts => self.drafts.flush(),
        }
    }

    /// The backend of an account that may be talked to, and what it offers now.
    fn target(&self, account: &str, conversation: &str) -> Option<Target> {
        let ok = self.read(|s| s.account_usable(account));
        let (instance, acct, caps) = (
            self.instance(account)?,
            self.read(|s| s.account_of(account))?,
            self.read(|s| s.caps_of(account))?,
        );
        ok.then(|| Target {
            instance,
            account: acct,
            conversation: ConversationId(conversation.to_string()),
            caps,
        })
    }

    /// Reads the capabilities of the account again: Talk learns them from its
    /// server after the first request, and the privacy settings switch some
    /// off. Behind IPC the snapshot is only renewed by asking the backend.
    pub(super) async fn refresh_caps(&self, key: &str) {
        if let Some(i) = self.instance(key) {
            // Unreachable: keep what is known, the next refresh retries.
            if i.refresh_capabilities().await.is_ok() {
                let caps = i.capabilities();
                self.update(|s| s.set_caps(key, caps));
            }
        }
    }

    // ---- sending, editing, deleting, reacting ----

    pub(super) fn send_rich(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        text: &str,
        reply_to: &str,
        picked_json: &str,
    ) {
        let Some(t) = self.target(account, conversation) else {
            return;
        };
        // What the backend cannot carry is left out, the text still goes.
        let reply = Some(reply_to).filter(|r| !r.is_empty() && t.caps.replies);
        let mentions = if t.caps.mentions {
            mention::resolve(text, &mention::parse_picked(picked_json))
        } else {
            Vec::new()
        };
        // The ranges are of the text as typed; `begin_send_with` moves them for the trimmed one.
        let Some(job) =
            self.update(|s| s.begin_send_with(account, conversation, text, reply, &mentions))
        else {
            return;
        };
        let inner = self.clone();
        self.spawn(async move {
            let Some(instance) = inner.instance(&job.account_key) else {
                return;
            };
            // A conversation with OpenPGP on sends armor, or nothing (see `hub/pgp.rs`).
            let key = conv_key(&job.account_key, &job.conversation.0);
            let outgoing = match inner.pgp_outgoing(&key, job.outgoing()).await {
                Ok(o) => o,
                Err(reason) => return inner.pgp_send_failed(&job.local_id, reason),
            };
            // As for a plain message: it waits for a restarting process, never dropped.
            let result = match inner.wait_for_process(&job.account_key).await {
                Ok(()) => instance
                    .send_message_with(&job.account, &job.conversation, &outgoing)
                    .await
                    .map_err(|e| e.kind()),
                Err(kind) => Err(kind),
            };
            let sent = result.is_ok();
            inner.update(|s| s.finish_send(&job.local_id, result));
            // The person answered: the mark "reply later" is done.
            if sent {
                inner.quick_replied(&job.account_key, &job.conversation.0);
            }
        });
    }

    fn edit(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        message: &str,
        text: &str,
        picked_json: &str,
    ) {
        let text = text.trim();
        let Some(t) = self.target(account, conversation) else {
            return;
        };
        if text.is_empty()
            || !t.caps.edit_messages
            || !self.read(|s| s.is_own_editable(account, conversation, message))
        {
            return;
        }
        let mentions = if t.caps.mentions {
            mention::resolve(text, &mention::parse_picked(picked_json))
        } else {
            Vec::new()
        };
        let (inner, key, text, id) = (
            self.clone(),
            account.to_string(),
            text.to_string(),
            MessageId(message.to_string()),
        );
        self.spawn(async move {
            let _busy = super::Busy::new(&inner);
            // With OpenPGP on, the service gets armor of the same plain text a send would
            // encrypt, and the local copy keeps the typed text.
            let pgp_key = conv_key(&key, &t.conversation.0);
            let out = crate::core::richsend::outgoing(&text, &mentions, None, &t.caps.rich_text).0;
            let edit = match inner.pgp_outgoing(&pgp_key, out).await {
                Ok(o) => o,
                Err(reason) => return inner.update(|s| s.set_error_key(reason)),
            };
            match t
                .instance
                .edit_message_with(&t.account, &t.conversation, &id, &edit)
                .await
            {
                Ok(()) => {
                    inner.update(|s| s.edit_local(&key, &t.conversation, &id.0, &text, &mentions));
                }
                Err(e) => inner.update(|s| s.set_error(e.kind())),
            }
        });
    }

    fn delete(self: &Arc<Self>, account: &str, conversation: &str, message: &str) {
        let Some(t) = self.target(account, conversation) else {
            return;
        };
        if !t.caps.delete_messages
            || !self.read(|s| s.is_own_confirmed(account, conversation, message))
        {
            return;
        }
        let (inner, key, id) = (
            self.clone(),
            account.to_string(),
            MessageId(message.to_string()),
        );
        self.spawn(async move {
            let _busy = super::Busy::new(&inner);
            match t
                .instance
                .delete_message(&t.account, &t.conversation, &id)
                .await
            {
                Ok(()) => inner.update(|s| s.remove_message(&key, &t.conversation, &id.0)),
                Err(e) => inner.update(|s| s.set_error(e.kind())),
            }
        });
    }

    fn react(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        message: &str,
        emoji: &str,
        add: bool,
    ) {
        let Some(t) = self.target(account, conversation) else {
            return;
        };
        let emoji = emoji.trim();
        if !t.caps.reactions || emoji.is_empty() || emoji.chars().count() > 16 {
            return;
        }
        let (inner, key, id, emoji) = (
            self.clone(),
            account.to_string(),
            MessageId(message.to_string()),
            emoji.to_string(),
        );
        self.spawn(async move {
            let action = if add {
                ReactionAction::Add
            } else {
                ReactionAction::Remove
            };
            match t
                .instance
                .react(&t.account, &t.conversation, &id, &emoji, action)
                .await
            {
                Ok(()) => {
                    inner.update(|s| s.react_local(&key, &t.conversation, &id.0, &emoji, add));
                }
                Err(e) if e.kind() == ErrorKind::InvalidInput => {
                    inner.update(|s| s.set_error_key("error-reaction-rejected"));
                }
                Err(e) => inner.update(|s| s.set_error(e.kind())),
            }
        });
    }

    fn search_people(self: &Arc<Self>, account: &str, query: &str) {
        let query = query.trim();
        let Some(t) = self.target(account, "") else {
            return;
        };
        // The contacts the person linked also answer here, for accounts that know the person.
        let local = self.contacts_people(account, query);
        if query.is_empty() || (!t.caps.people_search && local.is_empty()) {
            return self.update(State::people_clear);
        }
        let seq = self.update(|s| s.people_begin(query));
        if !t.caps.people_search {
            return self.update(|s| s.people_found(seq, local));
        }
        let (inner, query) = (self.clone(), query.to_string());
        self.spawn(async move {
            // A failed search is quiet: the list stays as it was.
            if let Ok(mut found) = t.instance.search_people(&t.account, &query, 8).await {
                for p in local {
                    if !found.iter().any(|f| f.id == p.id) {
                        found.push(p);
                    }
                }
                inner.update(|s| s.people_found(seq, found));
            }
        });
    }

    // ---- files ----

    fn staging_of(&self, key: &str) -> Option<std::path::PathBuf> {
        let (backend, profile) = self.read(|s| s.backend_of(key))?;
        let dir = (self.staging.as_ref()?)(&backend, &profile)?;
        crate::core::fsutil::create_private_dir(&dir).ok()?;
        Some(dir)
    }

    fn send_file(self: &Arc<Self>, account: &str, conversation: &str, path: &str) {
        let Some(t) = self.target(account, conversation) else {
            return;
        };
        let Some(path) = attach::path_of(path) else {
            return;
        };
        let name = whinchat_protocol::sanitize_filename(
            &path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        );
        // Files are not encrypted by this feature: it does not send them in a conversation
        // that is meant to be encrypted.
        if !self.sends_plain(&conv_key(account, conversation)) {
            let reason = self.refusal(&conv_key(account, conversation), "error-pgp-files");
            return self.update(|s| s.set_error_key(reason));
        }
        let id = self.update(|s| s.begin_upload(account, conversation, &name, 0));
        let limit = t.caps.max_attachment_bytes.min(MAX_ATTACHMENT_BYTES);
        if !t.caps.attachments || limit == 0 {
            let e = attach_error(&AttachError::Backend(ErrorKind::PermissionDenied), true);
            return self.update(|s| s.finish_transfer(id, Err(e)));
        }
        let staging = self.staging_of(account);
        let inner = self.clone();
        let handle = self.spawn({
            let inner = inner.clone();
            async move {
                let prepared = tokio::task::spawn_blocking(move || {
                    attach::prepare_upload(&path, limit, staging.as_deref())
                })
                .await;
                let result = match prepared {
                    Ok(Ok(p)) => {
                        inner.update(|s| s.transfer_total(id, p.upload.size));
                        let sent = t
                            .instance
                            .send_attachment(&t.account, &t.conversation, &p.upload)
                            .await;
                        // The staged copy goes now, whatever came out.
                        drop(p);
                        sent.map_err(|e| AttachError::Backend(e.kind()))
                    }
                    Ok(Err(e)) => Err(e),
                    Err(_) => Err(AttachError::Unreadable),
                };
                let outcome = result
                    .map(|()| String::new())
                    .map_err(|e| attach_error(&e, true));
                inner.update(|s| s.finish_transfer(id, outcome));
                lock(&inner.tasks).transfers.remove(&id);
            }
        });
        lock(&inner.tasks).transfers.insert(id, handle);
    }

    fn download(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        message: &str,
        attachment: &str,
        target: &str,
    ) {
        let Some(t) = self.target(account, conversation) else {
            return;
        };
        let Some(file) = self.read(|s| s.attachment_of(account, conversation, message, attachment))
        else {
            return;
        };
        let name = whinchat_protocol::sanitize_filename(&file.name);
        let Some(id) = self.update(|s| {
            s.begin_download(
                account,
                conversation,
                message,
                attachment,
                &name,
                file.size.unwrap_or(0),
            )
        }) else {
            return;
        };
        let limit = t.caps.max_attachment_bytes.min(MAX_ATTACHMENT_BYTES);
        let fail = |inner: &Arc<Self>, e: &AttachError| {
            let e = attach_error(e, false);
            inner.update(|s| s.finish_transfer(id, Err(e)));
        };
        if !t.caps.attachments || limit == 0 {
            return fail(self, &AttachError::Backend(ErrorKind::PermissionDenied));
        }
        if let Some(size) = file.size.filter(|s| *s > limit) {
            return fail(self, &AttachError::TooBig { size, limit });
        }
        let Some(wanted) = attach::path_of(target) else {
            return fail(self, &AttachError::Save);
        };
        // A folder: the file goes in under its own name, nothing there is replaced.
        // A file name: the person chose it in a save dialog and agreed to replace it.
        let target = match if wanted.is_dir() {
            attach::target_in_dir(&wanted, &name)
        } else {
            attach::target_of(&wanted)
        } {
            Ok(p) => p,
            Err(e) => return fail(self, &e),
        };
        let inner = self.clone();
        let handle = self.spawn({
            let inner = inner.clone();
            async move {
                let outcome = async {
                    let stream = t
                        .instance
                        .fetch_attachment(&t.account, &t.conversation, &file.id, limit)
                        .await
                        .map_err(|e| AttachError::Backend(e.kind()))?;
                    let mut reported = 0u64;
                    let progress_inner = inner.clone();
                    attach::save_stream(stream, &target, file.size, limit, move |done| {
                        if done - reported >= PROGRESS_STEP || Some(done) == file.size {
                            reported = done;
                            progress_inner.update(|s| s.transfer_progress(id, done));
                        }
                    })
                    .await
                }
                .await;
                let outcome = outcome
                    .map(|n| {
                        inner.update(|s| s.transfer_total(id, n));
                        target.to_string_lossy().into_owned()
                    })
                    .map_err(|e| attach_error(&e, false));
                inner.update(|s| s.finish_transfer(id, outcome));
                lock(&inner.tasks).transfers.remove(&id);
            }
        });
        lock(&inner.tasks).transfers.insert(id, handle);
    }

    // ---- previews ----

    fn thumbnail(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        message: &str,
        attachment: &str,
    ) {
        use base64::Engine as _;
        use futures::StreamExt;
        let Some(decoder) = self.decoder.clone() else {
            return;
        };
        let Some(t) = self.target(account, conversation) else {
            return;
        };
        let Some(file) = self.read(|s| s.attachment_of(account, conversation, message, attachment))
        else {
            return;
        };
        if !t.caps.attachments || !file.thumbnail_available {
            return;
        }
        let key = file_key(account, conversation, message, attachment);
        if !self.update(|s| s.thumb_begin(&key)) {
            return;
        }
        let inner = self.clone();
        self.spawn(async move {
            // A few previews at a time.
            let _permit = inner.previews.acquire().await;
            let png = async {
                let mut stream = t
                    .instance
                    .fetch_thumbnail(&t.account, &t.conversation, &file.id, THUMB_BYTES)
                    .await
                    .ok()?;
                let mut bytes = Vec::new();
                while let Some(chunk) = stream.next().await {
                    bytes.extend_from_slice(&chunk.ok()?.data);
                    if bytes.len() as u64 > THUMB_BYTES {
                        return None;
                    }
                }
                decoder.decode(&bytes, PREVIEW_SIDE).await
            }
            .await;
            let url = png.map(|p| {
                format!(
                    "data:image/png;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(p)
                )
            });
            inner.update(|s| s.thumb_done(&key, url));
        });
    }

    // ---- drafts ----

    /// Writes the drafts now and then, off the runtime's threads.
    pub(super) fn flush_drafts_periodically(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.rt.spawn(async move {
            loop {
                tokio::time::sleep(DRAFT_FLUSH).await;
                let Some(inner) = weak.upgrade() else { return };
                let drafts = inner.drafts.clone();
                let _ = tokio::task::spawn_blocking(move || drafts.flush()).await;
            }
        });
    }

    pub(super) fn messaging_view(&self) -> MessagingView {
        // Which conversations have a draft, never which text; nothing while locked.
        let marks: serde_json::Map<String, Value> = if self.is_locked() {
            serde_json::Map::new()
        } else {
            self.drafts
                .keys()
                .into_iter()
                .map(|k| (k, Value::Bool(true)))
                .collect()
        };
        let draft_keys_json = Value::Object(marks).to_string();
        self.read(|s| MessagingView {
            // No call buttons where no call could be carried (no media engine).
            caps_json: s.caps_json(self.calls.has_engine()),
            transfers_json: s.transfers_json(),
            thumbs_revision: i32::try_from(s.thumbs_revision()).unwrap_or(i32::MAX),
            people_json: s.people_json(),
            people_query: s.people_query(),
            drafts_status: self.drafts.status().name().to_string(),
            draft_keys_json,
        })
    }
}

impl super::Core {
    pub fn messaging_view(&self) -> MessagingView {
        self.inner.messaging_view()
    }

    /// The `data:` address of a preview, `""` while it is not there.
    pub fn thumbnail_url(&self, key: &str) -> String {
        self.inner.read(|s| s.thumb_url(key))
    }

    /// The draft of a conversation as JSON `{"text","picked","replyTo"}`; `""` for none.
    pub fn draft_of(&self, account: &str, conversation: &str) -> String {
        self.inner
            .drafts
            .get(&conv_key(account, conversation))
            .map_or_else(String::new, |d| {
                json!({"text": d.text, "picked": d.picked, "replyTo": d.reply_to.unwrap_or_default()})
                    .to_string()
            })
    }

    /// What the composer shows before sending (`richsend::preview_json`): the text as the
    /// backend of the account will get it, and the formatting that becomes plain text.
    pub fn format_preview(&self, account: &str, text: &str) -> String {
        let caps = self
            .inner
            .read(|s| s.caps_of(account))
            .map_or_else(Default::default, |c| c.rich_text);
        crate::core::richsend::preview_json(text, &caps)
    }

    /// An own message to edit as JSON `{"text","picked"}`; `""` when it is not one.
    pub fn text_for_edit(&self, account: &str, conversation: &str, message: &str) -> String {
        self.inner.read(|s| {
            if !s.is_own_editable(account, conversation, message) {
                return String::new();
            }
            s.text_for_edit(account, conversation, message)
                .map_or_else(String::new, |(text, picked)| {
                    json!({"text": text, "picked": picked}).to_string()
                })
        })
    }

    pub fn message(&self, c: MessageCommand) {
        self.inner.dispatch(Command::Message(c));
    }
}
