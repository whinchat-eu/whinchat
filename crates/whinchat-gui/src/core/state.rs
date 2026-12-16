//! The application state and its reducer functions. Plain data, no I/O, no
//! locking: the hub wraps it in a mutex and calls these functions in short
//! critical sections.

use std::collections::HashMap;

use serde::Serialize;
use whinchat_protocol::i18n::Localizer;
use whinchat_protocol::{
    Account, AccountKind, ConnectionState, Conversation, ConversationId, ConversationKind,
    ErrorKind, Event, Message, Presence,
};

use super::{Snapshot, i18n, ids};

/// Prefix of the ids of messages that only exist here (not yet confirmed).
const LOCAL_PREFIX: &str = "~local-";

/// Presence names of the contract.
pub fn presence_name(p: Presence) -> &'static str {
    match p {
        Presence::Available => "available",
        Presence::Busy => "busy",
        Presence::DoNotDisturb => "dnd",
        Presence::Away => "away",
        Presence::BeRightBack => "brb",
        Presence::Offline => "offline",
        _ => "unknown",
    }
}

/// The reverse; `None` for a name the contract does not know.
pub fn presence_from_name(name: &str) -> Option<Presence> {
    Some(match name {
        "available" => Presence::Available,
        "busy" => Presence::Busy,
        "dnd" => Presence::DoNotDisturb,
        "away" => Presence::Away,
        "brb" => Presence::BeRightBack,
        "offline" => Presence::Offline,
        _ => return None,
    })
}

/// The Fluent key of the text for an error.
pub fn error_key(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::NotSignedIn => "error-not-signed-in",
        ErrorKind::SessionExpired => "error-session-expired",
        ErrorKind::SignInDeclined => "error-sign-in-declined",
        ErrorKind::SignInExpired => "error-sign-in-expired",
        ErrorKind::SignInBlocked => "error-sign-in-blocked",
        ErrorKind::Network => "error-network",
        ErrorKind::RateLimited => "error-rate-limited",
        ErrorKind::NotFound => "error-not-found",
        ErrorKind::PermissionDenied => "error-permission-denied",
        ErrorKind::InvalidInput => "error-invalid-input",
        ErrorKind::Unsupported => "error-unsupported",
        _ => "error-generic",
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// One line of at most 80 characters for the conversation list.
fn preview_of(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let line = line.trim();
    if line.chars().count() > 80 {
        let cut: String = line.chars().take(79).collect();
        format!("{cut}…")
    } else {
        line.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Msg {
    pub id: String,
    pub sender: String,
    pub text: String,
    pub sent_at_ms: i64,
    pub from_me: bool,
    pub pending: bool,
    pub failed: bool,
}

impl Msg {
    fn from_message(m: &Message) -> Self {
        let text = if m.text.is_empty() {
            m.attachments.join(", ")
        } else {
            m.text.clone()
        };
        Self {
            id: m.id.0.clone(),
            sender: m.sender.name.clone(),
            text,
            sent_at_ms: m.sent_at_ms.unwrap_or(0),
            from_me: m.from_me,
            pending: false,
            failed: false,
        }
    }

    /// A message of ours that is shown but not confirmed by the service.
    fn is_local(&self) -> bool {
        self.id.starts_with(LOCAL_PREFIX)
    }
}

/// What the state knows about one backend.
pub struct Slot {
    pub backend: String,
    pub accounts: Vec<Account>,
    pub conversations: Vec<Conversation>,
    pub presence: Presence,
    pub connection: Option<ConnectionState>,
}

struct Selected {
    backend: usize,
    id: ConversationId,
    encoded: String,
}

/// A message to hand to a backend.
pub struct SendJob {
    pub local_id: String,
    pub backend: usize,
    pub conversation: ConversationId,
    pub text: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountJson<'a> {
    id: String,
    backend: &'a str,
    name: &'a str,
    kind: &'static str,
    active: bool,
    presence: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConversationJson<'a> {
    id: String,
    backend: &'a str,
    title: String,
    kind: &'static str,
    preview: &'a str,
    last_activity_ms: i64,
    unread: u32,
    muted: bool,
}

pub struct State {
    pub slots: Vec<Slot>,
    /// Unread counters by encoded conversation id; they outlive list reloads.
    unread: HashMap<String, u32>,
    selected: Option<Selected>,
    title: String,
    messages: Vec<Msg>,
    next_local: u64,
    sign_in_state: &'static str,
    sign_in_url: String,
    sign_in_code: String,
    /// Fluent key of the shown error (`""` for none), translated when shown.
    error: &'static str,
    busy: u32,
    language: String,
    theme: String,
    revision: i32,
    loc: Localizer,
}

impl State {
    pub fn new(backend_ids: &[&str], language: &str, theme: &str) -> Self {
        Self {
            slots: backend_ids
                .iter()
                .map(|id| Slot {
                    backend: (*id).to_string(),
                    accounts: Vec::new(),
                    conversations: Vec::new(),
                    presence: Presence::Unknown,
                    connection: None,
                })
                .collect(),
            unread: HashMap::new(),
            selected: None,
            title: String::new(),
            messages: Vec::new(),
            next_local: 0,
            sign_in_state: "idle",
            sign_in_url: String::new(),
            sign_in_code: String::new(),
            error: "",
            busy: 0,
            language: language.to_string(),
            theme: theme.to_string(),
            revision: 0,
            loc: i18n::localizer(language),
        }
    }

    // ---- texts and settings ----

    /// The notes chat has no title of its own; it gets the translated one.
    fn display_title(&self, c: &whinchat_protocol::Conversation) -> String {
        if c.kind == ConversationKind::Notes {
            self.tr("conversation-notes", None)
        } else {
            c.title.clone()
        }
    }

    pub fn tr(&self, key: &str, args_json: Option<&str>) -> String {
        i18n::translate(&self.loc, key, args_json)
    }

    pub fn set_language(&mut self, code: &str) {
        if self.language != code {
            self.language = code.to_string();
            self.loc = i18n::localizer(code);
            self.revision += 1;
            // The notes chat's title is a translated text.
            let title = self.selected.as_ref().and_then(|sel| {
                let c = self.slots.get(sel.backend)?;
                let c = c.conversations.iter().find(|c| c.id == sel.id)?;
                Some(self.display_title(c))
            });
            if let Some(title) = title {
                self.title = title;
            }
        }
    }

    pub fn set_theme(&mut self, name: &str) {
        self.theme = name.to_string();
    }

    pub fn set_error(&mut self, kind: ErrorKind) {
        self.error = error_key(kind);
    }

    pub fn clear_error(&mut self) {
        self.error = "";
    }

    pub fn add_busy(&mut self, delta: i32) {
        self.busy = self.busy.saturating_add_signed(delta);
    }

    // ---- loading results ----

    /// Another active account forgets the old one's conversations, unread
    /// counters and selection (a send would go out as the new account).
    pub fn set_accounts(&mut self, backend: usize, accounts: Vec<Account>) {
        let active = |list: &[Account]| list.iter().find(|a| a.active).map(|a| a.id.clone());
        if let Some(s) = self.slots.get(backend)
            && !s.accounts.is_empty()
            && active(&s.accounts) != active(&accounts)
        {
            // The live connection is the backend's, not the account's.
            let connection = s.connection;
            self.clear_backend(backend);
            self.set_connection(backend, connection);
        }
        if let Some(s) = self.slots.get_mut(backend) {
            s.accounts = accounts;
        }
    }

    /// Replaces the conversation list of a backend.
    pub fn set_conversations(&mut self, backend: usize, conversations: Vec<Conversation>) {
        if let Some(s) = self.slots.get_mut(backend) {
            s.conversations = conversations;
        }
    }

    pub fn set_presence(&mut self, backend: usize, presence: Presence) {
        if let Some(s) = self.slots.get_mut(backend) {
            s.presence = presence;
        }
    }

    pub fn set_connection(&mut self, backend: usize, connection: Option<ConnectionState>) {
        if let Some(s) = self.slots.get_mut(backend) {
            s.connection = connection;
        }
    }

    /// Forgets everything of a backend (sign-out, no account).
    pub fn clear_backend(&mut self, backend: usize) {
        let Some(s) = self.slots.get_mut(backend) else {
            return;
        };
        s.accounts.clear();
        s.conversations.clear();
        s.presence = Presence::Unknown;
        s.connection = None;
        self.unread
            .retain(|id, _| ids::decode(id).is_none_or(|(b, _)| b != backend));
        if self
            .selected
            .as_ref()
            .is_some_and(|sel| sel.backend == backend)
        {
            self.deselect();
        }
    }

    pub fn signed_in(&self) -> bool {
        self.slots.iter().any(|s| !s.accounts.is_empty())
    }

    /// The account of the backend instance that calls are made for.
    pub fn active_account(&self, backend: usize) -> Option<whinchat_protocol::AccountId> {
        let s = self.slots.get(backend)?;
        s.accounts
            .iter()
            .find(|a| a.active)
            .or(s.accounts.first())
            .map(|a| a.id.clone())
    }

    pub fn has_accounts(&self, backend: usize) -> bool {
        self.slots
            .get(backend)
            .is_some_and(|s| !s.accounts.is_empty())
    }

    // ---- events ----

    /// Applies an event of backend `backend`. Returns `true` when the
    /// conversation list has to be loaded again (unknown conversation).
    pub fn apply_event(&mut self, backend: usize, event: Event) -> bool {
        match event {
            Event::Connection(c) => self.set_connection(backend, Some(c)),
            Event::Presence { account, presence } => {
                if let Some(s) = self.slots.get_mut(backend)
                    && s.accounts.iter().any(|a| a.id == account)
                {
                    s.presence = presence;
                }
            }
            Event::Message(m) => return self.apply_message(backend, &m),
            _ => {}
        }
        false
    }

    fn apply_message(&mut self, backend: usize, m: &Message) -> bool {
        let encoded = ids::encode(backend, &m.conversation.0);
        let selected = self.selected.as_ref().is_some_and(|s| s.encoded == encoded);
        if selected {
            self.upsert(Msg::from_message(m));
        } else if !m.from_me {
            *self.unread.entry(encoded).or_insert(0) += 1;
        }
        let Some(conv) = self
            .slots
            .get_mut(backend)
            .and_then(|s| s.conversations.iter_mut().find(|c| c.id == m.conversation))
        else {
            // shortcut: an unknown conversation reloads the whole list; an
            // edit of an old message bumps the preview like a new one.
            return true;
        };
        conv.preview = Some(preview_of(&m.text));
        let at = m.sent_at_ms.unwrap_or_else(now_ms);
        conv.last_activity_ms = Some(conv.last_activity_ms.map_or(at, |old| old.max(at)));
        false
    }

    /// Adds a message to the shown history: replaces the one with the same
    /// id, or our own unconfirmed one it echoes, else appends.
    fn upsert(&mut self, new: Msg) {
        let pos = self
            .messages
            .iter()
            .position(|m| m.id == new.id)
            .or_else(|| {
                new.from_me
                    .then(|| {
                        self.messages
                            .iter()
                            .position(|m| m.is_local() && !m.failed && m.text == new.text)
                    })
                    .flatten()
            });
        match pos {
            Some(i) => self.messages[i] = new,
            None => self.messages.push(new),
        }
    }

    // ---- selection and history ----

    /// Selects a conversation (encoded id), marks it read and clears the
    /// shown history. Returns what to load; `""` deselects.
    pub fn select(&mut self, encoded: &str) -> Option<(usize, ConversationId)> {
        if encoded.is_empty() {
            self.deselect();
            return None;
        }
        let (b, raw) = ids::decode(encoded)?;
        let conv = self
            .slots
            .get(b)?
            .conversations
            .iter()
            .find(|c| c.id.0 == raw)?;
        let (id, title) = (conv.id.clone(), self.display_title(conv));
        self.unread.remove(encoded);
        self.title = title;
        self.messages.clear();
        self.selected = Some(Selected {
            backend: b,
            id: id.clone(),
            encoded: encoded.to_string(),
        });
        Some((b, id))
    }

    fn deselect(&mut self) {
        self.selected = None;
        self.title.clear();
        self.messages.clear();
    }

    /// The loaded history of a conversation. Messages that arrived or were
    /// sent while loading stay, without duplicates.
    pub fn set_history(
        &mut self,
        backend: usize,
        conversation: &ConversationId,
        loaded: &[Message],
    ) {
        if !self
            .selected
            .as_ref()
            .is_some_and(|s| s.backend == backend && s.id == *conversation)
        {
            return;
        }
        let mut merged: Vec<Msg> = loaded.iter().map(Msg::from_message).collect();
        for m in std::mem::take(&mut self.messages) {
            let known = merged.iter().any(|x| x.id == m.id);
            let echoed = m.is_local()
                && !m.pending
                && !m.failed
                && merged.iter().any(|x| x.from_me && x.text == m.text);
            if !known && !echoed {
                merged.push(m);
            }
        }
        self.messages = merged;
    }

    // ---- sending ----

    /// Shows a pending message in the selected conversation. `None` for an
    /// empty text or without a selection.
    pub fn begin_send(&mut self, text: &str) -> Option<SendJob> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let sel = self.selected.as_ref()?;
        let (backend, conversation, encoded) = (sel.backend, sel.id.clone(), sel.encoded.clone());
        let sender = self
            .slots
            .get(backend)
            .and_then(|s| s.accounts.iter().find(|a| a.active).or(s.accounts.first()))
            .map_or_else(String::new, |a| a.display_name.clone());
        self.next_local += 1;
        let local_id = format!("{LOCAL_PREFIX}{}", self.next_local);
        let now = now_ms();
        self.messages.push(Msg {
            id: local_id.clone(),
            sender,
            text: text.to_string(),
            sent_at_ms: now,
            from_me: true,
            pending: true,
            failed: false,
        });
        if let Some(conv) = self.slots.get_mut(backend).and_then(|s| {
            s.conversations
                .iter_mut()
                .find(|c| ids::encode(backend, &c.id.0) == encoded)
        }) {
            conv.preview = Some(preview_of(text));
            conv.last_activity_ms = Some(now);
        }
        Some(SendJob {
            local_id,
            backend,
            conversation,
            text: text.to_string(),
        })
    }

    /// The backend's answer for a message shown by [`State::begin_send`].
    pub fn finish_send(&mut self, local_id: &str, result: Result<(), ErrorKind>) {
        if let Err(kind) = result {
            self.set_error(kind);
        }
        // The echo event may have replaced the local message already.
        if let Some(m) = self.messages.iter_mut().find(|m| m.id == local_id) {
            m.pending = false;
            m.failed = result.is_err();
        }
    }

    // ---- sign-in ----

    pub fn sign_in_reset(&mut self) {
        self.sign_in_state = "idle";
        self.sign_in_url.clear();
        self.sign_in_code.clear();
    }

    pub fn sign_in_prompt(&mut self, browser: bool, url: &str, code: Option<&str>) {
        self.error = "";
        self.sign_in_state = if browser { "browser" } else { "waiting" };
        self.sign_in_url = url.to_string();
        self.sign_in_code = code.unwrap_or_default().to_string();
    }

    pub fn sign_in_done(&mut self) {
        self.sign_in_state = "done";
        self.sign_in_url.clear();
        self.sign_in_code.clear();
    }

    pub fn sign_in_failed(&mut self, kind: ErrorKind) {
        self.sign_in_reset();
        self.sign_in_state = "failed";
        self.set_error(kind);
    }

    /// Leaves a `failed` sign-in together with its error text.
    pub fn sign_in_cancel(&mut self) {
        if self.sign_in_state == "failed" {
            self.error = "";
        }
        self.sign_in_reset();
    }

    // ---- output ----

    pub fn snapshot(&self) -> Snapshot {
        let accounts: Vec<AccountJson> = self
            .slots
            .iter()
            .enumerate()
            .flat_map(|(b, s)| {
                s.accounts.iter().map(move |a| AccountJson {
                    id: ids::encode(b, &a.id.0),
                    backend: &s.backend,
                    name: &a.display_name,
                    kind: match a.kind {
                        AccountKind::Work => "work",
                        _ => "personal",
                    },
                    active: a.active,
                    presence: if a.active {
                        presence_name(s.presence)
                    } else {
                        "unknown"
                    },
                })
            })
            .collect();
        let mut conversations: Vec<ConversationJson> = self
            .slots
            .iter()
            .enumerate()
            .flat_map(|(b, s)| {
                s.conversations.iter().map(move |c| {
                    let id = ids::encode(b, &c.id.0);
                    ConversationJson {
                        unread: self.unread.get(&id).copied().unwrap_or(0),
                        id,
                        backend: &s.backend,
                        title: self.display_title(c),
                        kind: match c.kind {
                            ConversationKind::Group => "group",
                            ConversationKind::Channel => "channel",
                            ConversationKind::Notes => "notes",
                            _ => "direct",
                        },
                        preview: c.preview.as_deref().unwrap_or(""),
                        last_activity_ms: c.last_activity_ms.unwrap_or(0),
                        muted: c.muted,
                    }
                })
            })
            .collect();
        // Stable: equal times keep the backend order. Unknown times go last.
        conversations.sort_by_key(|c| std::cmp::Reverse(c.last_activity_ms));
        let presence = self
            .slots
            .iter()
            .find(|s| !s.accounts.is_empty())
            .map_or("unknown", |s| presence_name(s.presence));
        let states: Vec<_> = self.slots.iter().filter_map(|s| s.connection).collect();
        let connection = if states.contains(&ConnectionState::Connected) {
            "connected"
        } else if states.contains(&ConnectionState::Reconnecting) {
            "reconnecting"
        } else {
            "offline"
        };
        Snapshot {
            signed_in: self.signed_in(),
            accounts_json: to_json(&accounts),
            conversations_json: to_json(&conversations),
            messages_json: to_json(&self.messages),
            current_conversation: self
                .selected
                .as_ref()
                .map_or_else(String::new, |s| s.encoded.clone()),
            current_title: self.title.clone(),
            presence: presence.into(),
            connection: connection.into(),
            sign_in_state: self.sign_in_state.into(),
            sign_in_url: self.sign_in_url.clone(),
            sign_in_code: self.sign_in_code.clone(),
            error_text: if self.error.is_empty() {
                String::new()
            } else {
                self.tr(self.error, None)
            },
            language: self.language.clone(),
            theme: self.theme.clone(),
            revision: self.revision,
            busy: self.busy > 0,
        }
    }
}

fn to_json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}
