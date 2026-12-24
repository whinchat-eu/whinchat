//! The hub's side of the scheduled messages: adding an item (with its files sealed into the
//! blob store), the timer that sends what is due, the questions about missed times, the
//! notices, and the view the interface shows. The model and the time logic are in
//! `core::sched`, the sealed store in `core::schedvault`.
//!
//! The program has to run at the due time: there is no daemon. A message whose time came
//! while the program was closed, or while the account was down for longer than the grace
//! window, is never sent by itself; the person is asked (`missed_json`), and nothing goes
//! out without a choice. A send is written to disk as `sending` before the first byte leaves,
//! so after a crash the item is `uncertain` and asks instead of sending a second time: a
//! duplicate message is worse than none. Nothing here logs text, names or paths.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use whinchat_protocol::attachment::MAX_ATTACHMENT_BYTES;
use whinchat_protocol::{AccountId, Backend, Capabilities, ConversationId, ErrorKind, MessageId};

use super::{Inner, lock};
use crate::core::attach::{self, AttachError};
use crate::core::mention;
use crate::core::notify::{Clock, Notification};
use crate::core::sched::{self as model, FileRef, Item, Phase};
use crate::core::schedvault::{Scheduled, StoreError};
use crate::core::state::conv_key;
use crate::core::{MissedChoice, SchedCommand, SchedView};

/// How often the timer looks at the items.
pub(super) const SCHED_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

pub(super) struct Sched {
    pub(super) store: Arc<Scheduled>,
    clock: Arc<dyn Clock>,
    /// Items that are being sent now.
    busy: Mutex<HashSet<String>>,
    /// Items for which the notice "needs your decision" was shown.
    alerted: Mutex<HashSet<String>>,
    /// The ids that needed a decision at the last look (the view changes with time).
    last_open: Mutex<Vec<String>>,
    /// What the last `Add` said: `{"token","ok","id"|"error"}`.
    result_json: Mutex<String>,
}

impl Sched {
    pub(super) fn new(store: Arc<Scheduled>, clock: Arc<dyn Clock>) -> Self {
        Self {
            store,
            clock,
            busy: Mutex::new(HashSet::new()),
            alerted: Mutex::new(HashSet::new()),
            last_open: Mutex::new(Vec::new()),
            result_json: Mutex::new(String::new()),
        }
    }

    fn now(&self) -> i64 {
        self.clock.now_ms()
    }
}

/// Marks an item as being sent; unmarks it when dropped, however the send ends.
struct Busy {
    inner: Arc<Inner>,
    id: String,
}

impl Busy {
    /// `None` when the item is being sent already.
    fn begin(inner: &Arc<Inner>, id: &str) -> Option<Self> {
        lock(&inner.sched.busy)
            .insert(id.to_string())
            .then(|| Self {
                inner: inner.clone(),
                id: id.to_string(),
            })
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        lock(&self.inner.sched.busy).remove(&self.id);
        (self.inner.on_change)();
    }
}

/// What a failed send means for the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Class {
    /// May pass: try again until the grace window ends.
    Retry(&'static str),
    /// The conversation is gone.
    Cannot(&'static str),
    /// For good: the person decides.
    Failed(&'static str),
}

/// Sorts the error of a backend: a short key for the list (`sched-reason-<key>`) and whether
/// waiting can help.
pub(super) fn classify(kind: ErrorKind) -> Class {
    match kind {
        ErrorKind::Network => Class::Retry("network"),
        ErrorKind::RateLimited => Class::Retry("rate-limited"),
        ErrorKind::Service => Class::Retry("service"),
        ErrorKind::NotSignedIn | ErrorKind::SessionExpired => Class::Retry("sign-in"),
        ErrorKind::InsecureConnection => Class::Retry("insecure"),
        ErrorKind::NotFound => Class::Cannot("conversation"),
        ErrorKind::PermissionDenied => Class::Failed("denied"),
        ErrorKind::Unsupported => Class::Failed("unsupported"),
        _ => Class::Failed("refused"),
    }
}

/// Why a send did not happen.
enum RunError {
    Backend(ErrorKind),
    /// The send itself failed. After a timeout or a server error nobody knows whether the
    /// message arrived, so it is never repeated by itself.
    Sent(ErrorKind),
    /// The sealed copy of a file does not open, or the staging folder is not there.
    File,
    /// The conversation is set to `OpenPGP` and the text could not be encrypted, or the files
    /// cannot go in it: nothing is sent in the clear.
    Pgp,
    /// The files are too big for the account now.
    Limit,
}

struct Target {
    instance: Arc<dyn Backend>,
    account: AccountId,
    conversation: ConversationId,
    caps: Capabilities,
}

enum Found {
    Ok(Target),
    /// The account is not in the store at all.
    Gone,
    /// Known, but not running (starting, or blocked by a policy): wait.
    NotYet,
}

fn store_error_key(e: StoreError) -> &'static str {
    match e {
        StoreError::TooMany => "sched-error-full",
        StoreError::TooBig => "sched-error-too-big",
        StoreError::TotalTooBig => "sched-error-total",
        StoreError::TooManyFiles => "sched-error-too-many-files",
        StoreError::NoStore => "sched-error-no-store",
        StoreError::Io => "sched-error-io",
        StoreError::NotAFile => "sched-error-not-file",
    }
}

/// The arguments of an `Add`, as the command carries them.
pub(crate) struct AddArgs {
    pub token: String,
    pub account: String,
    pub conversation: String,
    pub text: String,
    pub picked_json: String,
    pub reply_to: String,
    pub files: Vec<String>,
    pub due_ms: i64,
}

impl Inner {
    fn sched_target(&self, account: &str, conversation: &str) -> Found {
        if !self.read(|s| s.account_known(account)) {
            return Found::Gone;
        }
        let ok = self.read(|s| s.account_usable(account));
        let (Some(instance), Some(acct), Some(caps)) = (
            self.instance(account),
            self.read(|s| s.account_of(account)),
            self.read(|s| s.caps_of(account)),
        ) else {
            return Found::NotYet;
        };
        if !ok {
            return Found::NotYet;
        }
        Found::Ok(Target {
            instance,
            account: acct,
            conversation: ConversationId(conversation.to_string()),
            caps,
        })
    }

    fn sched_staging(&self, key: &str) -> Option<PathBuf> {
        let (backend, profile) = self.read(|s| s.backend_of(key))?;
        let dir = (self.staging.as_ref()?)(&backend, &profile)?;
        crate::core::fsutil::create_private_dir(&dir).ok()?;
        Some(dir)
    }

    fn sched_say(&self, token: &str, result: Result<&str, &str>) {
        *lock(&self.sched.result_json) = match result {
            Ok(id) => json!({"token": token, "ok": true, "id": id}),
            Err(e) => json!({"token": token, "ok": false, "error": e}),
        }
        .to_string();
        (self.on_change)();
    }

    /// Writes the store, off the runtime's threads. `false` when the disk or the keyring refused.
    async fn sched_flush(&self) -> bool {
        let store = self.sched.store.clone();
        tokio::task::spawn_blocking(move || store.flush())
            .await
            .unwrap_or(false)
    }

    // ---- commands ----

    pub(super) fn sched_command(self: &Arc<Self>, c: SchedCommand) {
        match c {
            SchedCommand::Add {
                token,
                account,
                conversation,
                text,
                picked_json,
                reply_to,
                files,
                due_ms,
            } => self.sched_add(AddArgs {
                token,
                account,
                conversation,
                text,
                picked_json,
                reply_to,
                files,
                due_ms,
            }),
            SchedCommand::SetTime { id, due_ms } => self.sched_reschedule(&id, due_ms, false),
            SchedCommand::SetText { id, text } => self.sched_set_text(&id, &text),
            SchedCommand::SendNow { id } => self.sched_send_now(&id, false),
            SchedCommand::Cancel { id } => self.sched_discard(&id),
            SchedCommand::Resolve { id, choice } => match choice {
                MissedChoice::SendNow => self.sched_send_now(&id, true),
                MissedChoice::Reschedule(ms) => self.sched_reschedule(&id, ms, true),
                MissedChoice::Discard => self.sched_discard(&id),
            },
            SchedCommand::ClearResult => {
                lock(&self.sched.result_json).clear();
                (self.on_change)();
            }
        }
    }

    fn sched_add(self: &Arc<Self>, a: AddArgs) {
        let now = self.sched.now();
        let fail = |key: &str| self.sched_say(&a.token, Err(key));
        if !model::due_ok(a.due_ms, now) {
            return fail(if a.due_ms <= now {
                "sched-error-past"
            } else {
                "sched-error-far"
            });
        }
        if a.text.trim().is_empty() && a.files.is_empty() {
            return fail("sched-error-empty");
        }
        if a.text.len() > model::MAX_TEXT_BYTES {
            return fail("sched-error-too-long");
        }
        if a.files.len() > model::MAX_FILES {
            return fail("sched-error-too-many-files");
        }
        let Found::Ok(t) = self.sched_target(&a.account, &a.conversation) else {
            return fail("sched-error-account");
        };
        // What the stored list would drop on the next start is refused now, not lost then.
        if a.account.len() > model::MAX_ACCOUNT_BYTES
            || a.conversation.len() > model::MAX_CONVERSATION_BYTES
        {
            return fail("sched-error-account");
        }
        let limit = t.caps.max_attachment_bytes.min(MAX_ATTACHMENT_BYTES);
        if !a.files.is_empty() && (!t.caps.attachments || limit == 0) {
            return fail("sched-error-no-attachments");
        }
        // Files are not encrypted by OpenPGP, so a conversation that is meant to be does not take
        // them: the text would go out and the files could not follow.
        let conv = crate::core::state::conv_key(&a.account, &a.conversation);
        if !a.files.is_empty() && !self.sends_plain(&conv) {
            return fail("sched-error-pgp-files");
        }
        let Some(paths) = a
            .files
            .iter()
            .map(|f| attach::path_of(f))
            .collect::<Option<Vec<PathBuf>>>()
        else {
            return fail("sched-error-not-file");
        };
        let (title, label) = self.read(|s| {
            (
                s.conversation_title(&a.account, &a.conversation)
                    .unwrap_or_default(),
                s.account_card(&a.account).map_or_else(String::new, |c| c.0),
            )
        });
        let (inner, epoch) = (self.clone(), self.epoch());
        self.rt.spawn_blocking(move || {
            let store = inner.sched.store.clone();
            let outcome = (|| {
                let mut files: Vec<FileRef> = Vec::new();
                let mut total = 0u64;
                for p in &paths {
                    let room = model::MAX_ITEM_BYTES.saturating_sub(total).min(limit);
                    match store.store_file(p, room) {
                        Ok(f) => {
                            total += f.size;
                            files.push(f);
                        }
                        Err(e) => {
                            store.drop_files(&files);
                            return Err(store_error_key(e));
                        }
                    }
                }
                let Some(id) = model::new_id() else {
                    store.drop_files(&files);
                    return Err("sched-error-io");
                };
                let item = Item {
                    id: id.clone(),
                    account: a.account.clone(),
                    conversation: a.conversation.clone(),
                    title: title.chars().take(model::MAX_NAME_CHARS).collect(),
                    account_label: label.chars().take(model::MAX_NAME_CHARS).collect(),
                    text: a.text.trim_end().to_string(),
                    picked: mention::parse_picked(&a.picked_json),
                    reply_to: Some(a.reply_to.clone()).filter(|r| !r.is_empty()),
                    files: files.clone(),
                    due_ms: a.due_ms,
                    created_ms: inner.sched.now(),
                    ..Item::default()
                };
                // A wipe of the local data that began meanwhile wins: nothing comes back.
                if inner.epoch() != epoch {
                    store.drop_files(&files);
                    return Err("sched-error-io");
                }
                if let Err(e) = store.insert(item) {
                    store.drop_files(&files);
                    return Err(store_error_key(e));
                }
                if !store.flush() {
                    store.remove(&id);
                    return Err("sched-error-no-store");
                }
                Ok(id)
            })();
            match outcome {
                Ok(id) => inner.sched_say(&a.token, Ok(&id)),
                Err(key) => inner.sched_say(&a.token, Err(key)),
            }
        });
    }

    /// The person set a new time (the list, or the question about a missed time).
    fn sched_reschedule(self: &Arc<Self>, id: &str, due_ms: i64, decision: bool) {
        let now = self.sched.now();
        if !model::due_ok(due_ms, now) || lock(&self.sched.busy).contains(id) {
            return;
        }
        let found = matches!(
            self.sched.store.get(id).map(|i| i.phase),
            Some(Phase::Waiting | Phase::Failed | Phase::Cannot)
        ) || (decision
            && self
                .sched
                .store
                .get(id)
                .is_some_and(|i| i.phase == Phase::Uncertain));
        if !found {
            return;
        }
        let account = self
            .sched
            .store
            .get(id)
            .map_or_else(String::new, |i| i.account);
        let back = !matches!(self.sched_target(&account, ""), Found::Gone);
        self.sched.store.update(id, |i| {
            i.due_ms = due_ms;
            i.retry_at_ms = 0;
            i.attempts = 0;
            // Failed items wait again; one whose account is still gone stays unsendable.
            if i.phase != Phase::Cannot || back {
                i.phase = Phase::Waiting;
                i.reason.clear();
            }
        });
        self.sched_save_later();
    }

    fn sched_set_text(self: &Arc<Self>, id: &str, text: &str) {
        if text.len() > model::MAX_TEXT_BYTES || lock(&self.sched.busy).contains(id) {
            return;
        }
        let ok = self.sched.store.get(id).is_some_and(|i| {
            matches!(i.phase, Phase::Waiting | Phase::Failed | Phase::Cannot)
                && i.progress == 0
                && (!text.trim().is_empty() || !i.files.is_empty())
        });
        if ok {
            self.sched
                .store
                .update(id, |i| i.text = text.trim_end().to_string());
            self.sched_save_later();
        }
    }

    /// Sends now: the due time becomes the present, so the grace window starts again.
    fn sched_send_now(self: &Arc<Self>, id: &str, decision: bool) {
        if lock(&self.sched.busy).contains(id) {
            return;
        }
        let now = self.sched.now();
        let allowed = self.sched.store.get(id).is_some_and(|i| match i.phase {
            Phase::Waiting | Phase::Failed | Phase::Cannot => true,
            Phase::Uncertain => decision,
            Phase::Sending => false,
        });
        if !allowed {
            return;
        }
        self.sched.store.update(id, |i| {
            i.due_ms = now;
            i.retry_at_ms = 0;
            i.attempts = 0;
            i.phase = Phase::Waiting;
            i.reason.clear();
        });
        self.sched_save_later();
        let inner = self.clone();
        self.spawn(async move { inner.sched_tick().await });
    }

    /// Removes an item and its files.
    fn sched_discard(self: &Arc<Self>, id: &str) {
        if lock(&self.sched.busy).contains(id) {
            return;
        }
        let inner = self.clone();
        let id = id.to_string();
        self.rt.spawn_blocking(move || {
            inner.sched.store.remove(&id);
            lock(&inner.sched.alerted).remove(&id);
            (inner.on_change)();
        });
    }

    /// Writes the store in the background and tells the interface.
    fn sched_save_later(self: &Arc<Self>) {
        (self.on_change)();
        let inner = self.clone();
        self.rt.spawn_blocking(move || {
            inner.sched.store.flush();
            (inner.on_change)();
        });
    }

    // ---- account events ----

    /// An account was removed: its items can no longer be sent. They stay in the list so the
    /// person sees them (and can delete them); the rules forget its conversations.
    pub(super) fn sched_account_gone(self: &Arc<Self>, account: &str) {
        if self.sched.store.mark_account_gone(account) > 0 {
            self.sched_save_later();
        }
        self.rules_forget_account(account);
    }

    /// "Delete all local data": the items, their files and the key go; so do the rules.
    pub(super) fn sched_wipe(self: &Arc<Self>) {
        self.sched.store.destroy();
        lock(&self.sched.busy).clear();
        lock(&self.sched.alerted).clear();
        lock(&self.sched.last_open).clear();
        lock(&self.sched.result_json).clear();
        self.rules_reset();
    }

    // ---- the timer ----

    /// Looks at the items: sends what is due, tells what needs a decision.
    pub(super) async fn sched_tick(self: &Arc<Self>) {
        let now = self.sched.now();
        let items = self.sched.store.items();
        // Everything was sent but the removal did not happen: nothing is left to ask about.
        for i in items
            .iter()
            .filter(|i| i.phase == Phase::Uncertain && i.progress >= i.parts())
        {
            let (inner, id) = (self.clone(), i.id.clone());
            let _ = tokio::task::spawn_blocking(move || inner.sched.store.remove(&id)).await;
        }
        let open: Vec<String> = items
            .iter()
            .filter(|i| i.needs_decision(now) && i.progress < i.parts())
            .map(|i| i.id.clone())
            .collect();
        let fresh = {
            let mut alerted = lock(&self.sched.alerted);
            alerted.retain(|id| open.contains(id));
            open.iter()
                .filter(|id| alerted.insert((*id).clone()))
                .count()
        };
        if fresh > 0 {
            self.sched_notify_missed(fresh);
        }
        let changed = {
            let mut last = lock(&self.sched.last_open);
            let changed = *last != open;
            *last = open;
            changed
        };
        if changed {
            (self.on_change)();
        }
        // One task per conversation, in a fixed order (due time, then when it was written, then
        // the id): items due together never overtake each other, and a slow conversation only
        // holds up itself.
        let mut due: Vec<&Item> = items
            .iter()
            .filter(|i| {
                i.phase == Phase::Waiting
                    && i.due_ms <= now
                    && !i.missed(now)
                    && i.retry_at_ms <= now
            })
            .collect();
        due.sort_by(|a, b| {
            (&a.account, &a.conversation, a.due_ms, a.created_ms, &a.id).cmp(&(
                &b.account,
                &b.conversation,
                b.due_ms,
                b.created_ms,
                &b.id,
            ))
        });
        // shortcut: an item that waits for a retry does not hold back a later one of its
        // conversation; hold them back too if the order of retried items matters.
        for group in due.chunk_by(|a, b| a.account == b.account && a.conversation == b.conversation)
        {
            // A conversation still sending an earlier item waits for the next look.
            let sending = {
                let busy = lock(&self.sched.busy);
                items.iter().any(|i| {
                    i.account == group[0].account
                        && i.conversation == group[0].conversation
                        && busy.contains(&i.id)
                })
            };
            if sending {
                continue;
            }
            let held: Vec<Busy> = group
                .iter()
                .filter_map(|i| Busy::begin(self, &i.id))
                .collect();
            let (inner, ids) = (
                self.clone(),
                held.iter().map(|b| b.id.clone()).collect::<Vec<_>>(),
            );
            self.spawn(async move {
                for id in &ids {
                    inner.sched_send(id).await;
                }
                drop(held);
            });
        }
    }

    /// Sends one item that is due.
    async fn sched_send(self: &Arc<Self>, id: &str) {
        let Some(item) = self.sched.store.get(id) else {
            return;
        };
        let now = self.sched.now();
        if item.phase != Phase::Waiting || item.due_ms > now || item.missed(now) {
            return;
        }
        let t = match self.sched_target(&item.account, &item.conversation) {
            Found::Ok(t) => t,
            // A removed account marked its items already (`sched_account_gone`). Unknown here
            // means the account is still being brought up after the start: the item stays due
            // and goes out when the account is there, or becomes "missed" after the grace time.
            Found::Gone | Found::NotYet => return,
        };
        // Wait for the connection (within the grace window the item stays due).
        if !self.read(|s| s.is_connected(&item.account)) {
            return;
        }
        // Before the first byte goes out the state `sending` is on disk: a crash from here on
        // is an uncertain send, never a second one.
        self.sched.store.update(id, |i| {
            i.phase = Phase::Sending;
            i.attempts += 1;
        });
        if !self.sched_flush().await {
            self.sched.store.update(id, |i| {
                i.phase = Phase::Waiting;
                i.attempts = i.attempts.saturating_sub(1);
                i.retry_at_ms = now + model::RETRY_MS;
                i.reason = "store".into();
            });
            return;
        }
        (self.on_change)();
        match self.sched_run(&item, &t).await {
            Ok(()) => {
                let (inner, id) = (self.clone(), id.to_string());
                let _ = tokio::task::spawn_blocking(move || inner.sched.store.remove(&id)).await;
                self.sched_notify(&item, true);
            }
            Err(RunError::Sent(kind @ (ErrorKind::Network | ErrorKind::Service))) => {
                let reason = if kind == ErrorKind::Network {
                    "network"
                } else {
                    "service"
                };
                self.sched_stop(id, Phase::Uncertain, reason, &item).await;
            }
            Err(RunError::Backend(kind) | RunError::Sent(kind)) => match classify(kind) {
                Class::Retry(reason) => {
                    let again = self.sched.now() + model::RETRY_MS;
                    self.sched.store.update(id, |i| {
                        i.phase = Phase::Waiting;
                        i.retry_at_ms = again;
                        i.reason = reason.into();
                    });
                    self.sched_flush().await;
                }
                Class::Cannot(reason) => self.sched_stop(id, Phase::Cannot, reason, &item).await,
                Class::Failed(reason) => self.sched_stop(id, Phase::Failed, reason, &item).await,
            },
            Err(RunError::File) => self.sched_stop(id, Phase::Failed, "file", &item).await,
            Err(RunError::Pgp) => self.sched_stop(id, Phase::Failed, "pgp", &item).await,
            Err(RunError::Limit) => self.sched_stop(id, Phase::Failed, "too-big", &item).await,
        }
        (self.on_change)();
    }

    /// An item that cannot go on: its state and reason are written, the person is told.
    async fn sched_stop(
        self: &Arc<Self>,
        id: &str,
        phase: Phase,
        reason: &'static str,
        item: &Item,
    ) {
        self.sched.store.update(id, |i| {
            i.phase = phase;
            i.reason = reason.into();
        });
        self.sched_flush().await;
        self.sched_notify(item, false);
        (self.on_change)();
    }

    /// Sends the parts of an item that are not sent yet: the text, then each file, one
    /// message each. After every part the count is written, so a taken-up send does not
    /// repeat what arrived.
    async fn sched_run(self: &Arc<Self>, item: &Item, t: &Target) -> Result<(), RunError> {
        let has_text = !item.text.trim().is_empty();
        let mut part = item.progress;
        let parts = item.parts();
        // Nothing goes out when the files could not follow the text.
        if !item.files.is_empty() && item.progress == 0 {
            let key = crate::core::state::conv_key(&item.account, &item.conversation);
            if !self.sends_plain(&key) {
                return Err(RunError::Pgp);
            }
        }
        if parts > item.progress && has_text && item.progress == 0 {
            self.wait_for_process(&item.account)
                .await
                .map_err(RunError::Backend)?;
        }
        while part < parts {
            if has_text && part == 0 {
                let text = item.text.trim().to_string();
                let reply = item
                    .reply_to
                    .clone()
                    .filter(|r| t.caps.replies && !r.is_empty())
                    .map(MessageId);
                let mentions = if t.caps.mentions {
                    mention::resolve(&text, &item.picked)
                } else {
                    Vec::new()
                };
                let (message, _) =
                    crate::core::richsend::outgoing(&text, &mentions, reply, &t.caps.rich_text);
                let key = crate::core::state::conv_key(&item.account, &item.conversation);
                let message = self
                    .pgp_outgoing(&key, message)
                    .await
                    .map_err(|_| RunError::Pgp)?;
                t.instance
                    .send_message_with(&t.account, &t.conversation, &message)
                    .await
                    .map_err(|e| RunError::Sent(e.kind()))?;
            } else {
                let at = (part - u32::from(has_text)) as usize;
                let file = item.files.get(at).cloned().ok_or(RunError::File)?;
                self.sched_send_file(item, t, &file).await?;
            }
            part += 1;
            self.sched.store.update(&item.id, |i| i.progress = part);
            self.sched_flush().await;
        }
        Ok(())
    }

    /// Decrypts one file for the send: inline when it is small, else into the staging folder
    /// of the account's profile (the only place a host reads files from), removed after.
    async fn sched_send_file(
        self: &Arc<Self>,
        item: &Item,
        t: &Target,
        file: &FileRef,
    ) -> Result<(), RunError> {
        let limit = t.caps.max_attachment_bytes.min(MAX_ATTACHMENT_BYTES);
        if !t.caps.attachments || file.size > limit {
            return Err(RunError::Limit);
        }
        // Files are not encrypted by OpenPGP: none goes into a conversation that is meant to be.
        let key = crate::core::state::conv_key(&item.account, &item.conversation);
        if !self.sends_plain(&key) {
            return Err(RunError::Pgp);
        }
        let staging = self.sched_staging(&item.account);
        let (store, f) = (self.sched.store.clone(), file.clone());
        let prepared = tokio::task::spawn_blocking(move || {
            attach::prepare_from(
                f.name.clone(),
                f.mime.clone(),
                f.size,
                staging.as_deref(),
                |out| {
                    store
                        .restore_file(&f, out)
                        .map_err(|_| AttachError::Unreadable)
                },
            )
        })
        .await
        .map_err(|_| RunError::File)?
        .map_err(|_| RunError::File)?;
        let sent = t
            .instance
            .send_attachment(&t.account, &t.conversation, &prepared.upload)
            .await;
        // The staged copy goes now, whatever came out.
        drop(prepared);
        sent.map_err(|e| RunError::Sent(e.kind()))
    }

    // ---- notices ----

    /// Tells that a scheduled message was sent or could not be. The conversation's name is
    /// left out when the content is hidden; the text of the message never appears. A pause,
    /// quiet hours and a do-not-disturb presence hold it back like any other notice.
    fn sched_notify(&self, item: &Item, sent: bool) {
        let probe = self.read(|s| s.probe_of(&item.account, &item.conversation));
        let Some(hidden) = self.notify_allows(&probe) else {
            return;
        };
        let (title_key, body_key) = match (sent, hidden) {
            (true, true) => ("notify-sched-sent-title", "notify-sched-sent-hidden"),
            (true, false) => ("notify-sched-sent-title", "notify-sched-sent-body"),
            (false, true) => ("notify-sched-failed-title", "notify-sched-failed-hidden"),
            (false, false) => ("notify-sched-failed-title", "notify-sched-failed-body"),
        };
        let args = json!({"title": item.title}).to_string();
        let (title, body) = self.read(|s| (s.tr(title_key, None), s.tr(body_key, Some(&args))));
        // Fields other parts of the program add to a notice keep their defaults.
        #[allow(clippy::needless_update)]
        let notice = Notification {
            id: format!("sched:{}", item.id),
            title,
            body,
            account: item.account.clone(),
            conversation: item.conversation.clone(),
            ..Notification::default()
        };
        self.notify.sink().send(&notice);
        (self.on_change)();
    }

    fn sched_notify_missed(&self, n: usize) {
        let probe = crate::core::notify::Incoming::default();
        let Some(_) = self.notify_allows(&probe) else {
            return;
        };
        let args = json!({"n": n}).to_string();
        let (title, body) = self.read(|s| {
            (
                s.tr("notify-sched-missed-title", None),
                s.tr("notify-sched-missed-body", Some(&args)),
            )
        });
        #[allow(clippy::needless_update)]
        let notice = Notification {
            id: "sched:missed".into(),
            title,
            body,
            ..Notification::default()
        };
        self.notify.sink().send(&notice);
    }

    // ---- the view ----

    pub(super) fn sched_view(&self) -> SchedView {
        let now = self.sched.now();
        let items = self.sched.store.items();
        let busy = lock(&self.sched.busy).clone();
        let mut by_conv = serde_json::Map::new();
        let mut listed = Vec::new();
        let mut missed = Vec::new();
        for i in &items {
            let key = conv_key(&i.account, &i.conversation);
            let (card, title) = self.read(|s| {
                (
                    s.account_card(&i.account),
                    s.conversation_title(&i.account, &i.conversation),
                )
            });
            let label = card
                .as_ref()
                .map_or_else(|| i.account_label.clone(), |c| c.0.clone());
            let color = card.map_or_else(String::new, |c| c.1);
            let title = title.unwrap_or_else(|| i.title.clone());
            let phase = match i.phase {
                Phase::Waiting if i.missed(now) => "missed",
                Phase::Waiting if busy.contains(&i.id) => "sending",
                Phase::Waiting if i.due_ms <= now => "due",
                Phase::Waiting => "waiting",
                Phase::Sending => "sending",
                Phase::Uncertain => "uncertain",
                Phase::Failed => "failed",
                Phase::Cannot => "cannot",
            };
            let v = json!({
                "id": i.id, "account": i.account, "accountLabel": label, "accountColor": color,
                "conversation": i.conversation, "title": title, "text": i.text,
                "dueMs": i.due_ms, "createdMs": i.created_ms, "phase": phase,
                "reason": i.reason, "progress": i.progress, "parts": i.parts(),
                "replyTo": i.reply_to.clone().unwrap_or_default(),
                "files": i.files.iter().map(|f| json!({"name": f.name, "size": f.size})).collect::<Vec<_>>(),
                "editable": matches!(i.phase, Phase::Waiting | Phase::Failed | Phase::Cannot)
                    && i.progress == 0 && !busy.contains(&i.id),
            });
            if i.needs_decision(now) && i.progress < i.parts() {
                missed.push(v.clone());
            }
            // The composer mark counts what is still to go out, not what failed or was missed.
            if i.phase == Phase::Waiting && !i.missed(now) {
                let e = by_conv
                    .entry(key)
                    .or_insert_with(|| json!({"count": 0, "nextMs": i.due_ms}));
                e["count"] = json!(e["count"].as_u64().unwrap_or(0) + 1);
            }
            listed.push(v);
        }
        SchedView {
            items_json: Value::Array(listed).to_string(),
            missed_json: Value::Array(missed).to_string(),
            by_conv_json: Value::Object(by_conv).to_string(),
            status: self.sched.store.status().name().to_string(),
            result_json: lock(&self.sched.result_json).clone(),
        }
    }
}

impl super::Core {
    /// What the `Scheduler` singleton shows.
    pub fn sched_view(&self) -> SchedView {
        self.inner.sched_view()
    }

    /// The presets of the dialog as JSON `[{"id","ms"}]` (moments, in the local zone).
    pub fn sched_presets_json(&self) -> String {
        let clock = self.inner.sched.clock.clone();
        let list = model::presets(clock.now_ms(), &|ms| clock.utc_offset_at(ms));
        Value::Array(
            list.into_iter()
                .map(|p| json!({"id": p.id, "ms": p.ms}))
                .collect(),
        )
        .to_string()
    }

    /// The moment of a local date and time as JSON `{"ok","ms","shifted","ambiguous"}`; `ok`
    /// is false for a date that does not exist.
    pub fn sched_resolve_json(
        &self,
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
    ) -> String {
        let clock = self.inner.sched.clock.clone();
        match model::Local::new(year, month, day, hour, minute) {
            Some(l) => {
                let r = model::resolve_local(l, &|ms| clock.utc_offset_at(ms));
                json!({"ok": true, "ms": r.ms, "shifted": r.shifted, "ambiguous": r.ambiguous})
            }
            None => json!({"ok": false}),
        }
        .to_string()
    }

    /// One step of the timer (tests drive it by hand).
    #[cfg(test)]
    pub async fn sched_tick(&self) {
        self.inner.sched_tick().await;
    }
}
