//! The application state and its reducer functions. Plain data, no I/O, no
//! locking: the hub wraps it in a mutex and calls these functions in short
//! critical sections.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use whinchat_protocol::i18n::Localizer;
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    Account, AccountId, AccountKind, Attachment, Capabilities, ConnectionState, Conversation,
    ConversationId, ConversationKind, DataSheet, ErrorKind, Event, Mention, Message, MessageId,
    OutgoingMessage, Presence, PrivacySettings, ProtectionLevel, Reaction, ReplyRef, SecurityInfo,
    SecurityPolicy, Verification,
};

use super::markdown;
use super::notify::Incoming;
use super::process::ProcView;
use super::rows::{AccountRow, AreaRow, ConvRow, MsgRow, SheetRow, TrafficRow};
use super::settings::Settings;
use super::store::{self, AccountMeta, Area, StoreData};
use super::suggest;
use super::traffic::{TrafficEntry, TrafficLog};
use super::ui::Ui;
use super::{BackendInfo, Snapshot, i18n};

/// Prefix of the ids of messages that only exist here (not yet confirmed).
const LOCAL_PREFIX: &str = "~local-";

/// The key of the application's own data sheet (the update check).
pub const APP_SHEET: &str = "app";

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
        ErrorKind::InsecureConnection => "error-insecure-connection",
        ErrorKind::Unsupported => "error-unsupported",
        _ => "error-generic",
    }
}

/// The text key of an error of a stepwise sign-in (Telegram): the wrong input
/// of a step, a backend that is not set up (`SignInBlocked`: API id and hash
/// missing, or a step the backend does not offer) and a missing `TDLib`
/// (`Unsupported`).
pub fn stepwise_error_key(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::SignInBlocked => "error-stepwise-blocked",
        ErrorKind::Unsupported => "error-stepwise-unsupported",
        ErrorKind::InvalidInput => "error-stepwise-invalid-input",
        other => error_key(other),
    }
}

/// The text key when an account that exists already is added again.
pub const ERROR_ACCOUNT_EXISTS: &str = "error-account-exists";
/// The disk did not take what the program writes (a full disk, a folder that cannot be written).
pub const ERROR_STORAGE: &str = "error-storage";

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The key of a conversation across accounts. `account` never holds `|`
/// (backend id and profile are `[A-Za-z0-9_-]` joined by `:`).
pub fn conv_key(account: &str, conversation: &str) -> String {
    format!("{account}|{conversation}")
}

/// The quote an answer to `m` shows: the sender and the first 200 characters.
pub fn quote_of(m: &Msg) -> ReplyRef {
    let plain = markdown::strip(&m.text);
    let preview: String = plain.chars().take(200).collect();
    ReplyRef {
        id: MessageId(m.id.clone()),
        sender_name: Some(m.sender.clone()).filter(|s| !s.is_empty()),
        preview: Some(preview).filter(|p| !p.is_empty()),
    }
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

pub fn level_name(level: Option<ProtectionLevel>) -> &'static str {
    match level {
        Some(ProtectionLevel::Unprotected) => "unprotected",
        Some(ProtectionLevel::Encrypted) => "encrypted",
        Some(ProtectionLevel::EndToEnd) => "e2e",
        Some(ProtectionLevel::QuantumSafe) => "quantum",
        _ => "unknown",
    }
}

/// A message of the shown history.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Msg {
    pub id: String,
    pub sender: String,
    /// The writer's id in the account; `""` when the service gives none.
    pub sender_id: String,
    pub text: String,
    /// `text` as safe rich text (`markdown.rs`), made once.
    pub html: String,
    /// `text` without markup (`markdown::strip`), made once with `html`: a list of thousands of
    /// rows is built again at every change and must not render every text again.
    pub plain: String,
    pub sent_at_ms: i64,
    pub from_me: bool,
    pub pending: bool,
    pub failed: bool,
    /// Shown from the cache (the account is not connected), not from the service.
    pub cached: bool,
    pub edited: bool,
    /// A tombstone: the message was deleted and has no text.
    pub deleted: bool,
    pub reply: Option<ReplyRef>,
    pub reactions: Vec<Reaction>,
    pub attachments: Vec<Attachment>,
    pub mentions: Vec<Mention>,
    /// The conversation features of the message (`state/convo.rs`).
    pub convo: ConvoBits,
}

/// The rich text and the plain text of a message text. The plain text is the one without
/// mentions (`markdown::strip`); it is the one the renderer made when there are none.
pub(super) fn html_and_plain(text: &str, mentions: &[Mention]) -> (String, String) {
    let rendered = markdown::render(text, mentions);
    let plain = if mentions.is_empty() {
        rendered.plain
    } else {
        markdown::strip(text)
    };
    (rendered.html, plain)
}

impl Msg {
    pub fn from_message(m: &Message) -> Self {
        // Names only (a backend without details) are shown as the text; with
        // details the files are shown as files.
        let text = if m.text.is_empty() && m.attachment_info.is_empty() {
            m.attachments.join(", ")
        } else {
            m.text.clone()
        };
        let (html, plain) = html_and_plain(&text, &m.mentions);
        Self {
            id: m.id.0.clone(),
            sender: m.sender.name.clone(),
            sender_id: m.sender.id.as_ref().map_or_default(|i| i.0.clone()),
            html,
            plain,
            text,
            sent_at_ms: m.sent_at_ms.unwrap_or(0),
            from_me: m.from_me,
            edited: m.edited,
            deleted: m.deleted,
            failed: m.failed,
            reply: m.reply_to.clone(),
            reactions: m.reactions.clone(),
            attachments: m.attachment_info.clone(),
            mentions: m.mentions.clone(),
            convo: ConvoBits::of(m),
            ..Self::default()
        }
    }

    /// A message of ours that is shown but not confirmed by the service.
    fn is_local(&self) -> bool {
        self.id.starts_with(LOCAL_PREFIX)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccState {
    Connecting,
    Connected,
    Reconnecting,
    Offline,
    Blocked,
}

impl AccState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Reconnecting => "reconnecting",
            Self::Offline => "offline",
            Self::Blocked => "blocked",
        }
    }
}

/// What the state knows about one account (one backend instance).
pub struct Slot {
    pub meta: AccountMeta,
    pub account: Account,
    pub caps: Capabilities,
    pub sheet: DataSheet,
    pub state: AccState,
    pub presence: Presence,
    /// The connection's protection, as the backend reported it.
    pub security: Option<SecurityInfo>,
    /// Protection of single conversations, by the backend's conversation id.
    pub conv_security: HashMap<String, SecurityInfo>,
    pub conversations: Vec<Conversation>,
    /// The cursor of the next page of the conversation list; `None` at its end or when the
    /// backend does not page (`state/paging.rs`).
    pub more: Option<String>,
    /// The pages reached the end of the list (a reload of the first page keeps that).
    pub listed_all: bool,
    /// The backend sends `Event::Unread`; then messages do not count by themselves.
    pub sends_unread: bool,
    /// The host process of the account; `None` when the backend runs in this process.
    pub process: Option<ProcView>,
}

impl Slot {
    fn level(&self) -> &'static str {
        if self.state == AccState::Blocked {
            return level_name(Some(ProtectionLevel::Unprotected));
        }
        level_name(self.security.as_ref().map(SecurityInfo::level))
    }

    fn conv_level(&self, raw: &str) -> &'static str {
        if self.state == AccState::Blocked {
            return self.level();
        }
        self.conv_security
            .get(raw)
            .map_or_else(|| self.level(), |s| level_name(Some(s.level())))
    }
}

#[derive(Clone)]
struct Selected {
    account: String,
    id: ConversationId,
    key: String,
}

/// The conversation of the second pane of the split view, with its own history.
struct Pane {
    sel: Selected,
    title: String,
    messages: Vec<Msg>,
}

/// A message to hand to a backend.
pub struct SendJob {
    pub local_id: String,
    pub account_key: String,
    pub account: AccountId,
    pub conversation: ConversationId,
    pub text: String,
    pub reply_to: Option<MessageId>,
    pub mentions: Vec<Mention>,
    /// The formatting the backend of the account shows.
    pub rich: whinchat_protocol::RichText,
}

impl SendJob {
    /// The text as typed (source syntax), reduced to what the backend shows.
    pub fn outgoing(&self) -> OutgoingMessage {
        super::richsend::outgoing(
            &self.text,
            &self.mentions,
            self.reply_to.clone(),
            &self.rich,
        )
        .0
    }
}

/// What a selection needs loaded.
pub struct SelectJob {
    pub account_key: String,
    pub account: AccountId,
    pub conversation: ConversationId,
}

/// What an event asks the hub to do besides the state change.
#[derive(Default)]
pub struct Applied {
    /// The conversation list has to be loaded again (unknown conversation).
    pub reload: bool,
    /// A traffic entry to append to the file.
    pub traffic: Option<TrafficEntry>,
    /// A new message of someone else: the notification logic decides about it.
    pub notify: Option<Incoming>,
    /// The connection came back after it was lost (a restart of the process, a
    /// reconnect): what was missed meanwhile has to be fetched again.
    pub resync: bool,
}

mod actions;
mod ai_view;
mod callring;
mod catchup;
mod comfort;
mod convo;
pub use convo::ConvoBits;
mod extras;
mod keys;
mod media;
pub use media::{Clip, is_voice};
mod notices;
mod offline;
mod paging;
mod people;
mod privlock;
pub use privlock::Open;
mod mls;
mod pgp;
mod process;
mod quick;
mod sched;
pub use sched::Route;
mod spaces;
mod transfers;
mod verify;
mod windows;

use extras::Extras;
use keys::{KeyBackupView, MembersView};
use process::Procs;
pub use quick::{AccountInfo, ConvInfo};
use spaces::{SpacesState, SsoView};
use transfers::Transfers;
pub use transfers::file_key;
pub use verify::VerifyView;
pub use windows::WinOpen;
use windows::Windows;

pub struct Init<'a> {
    pub backends: Vec<BackendInfo>,
    pub store: StoreData,
    pub settings: &'a Settings,
    pub language: &'a str,
    pub theme: &'a str,
    pub accent: &'a str,
    pub traffic: TrafficLog,
}

pub struct State {
    backends: Vec<BackendInfo>,
    pub slots: Vec<Slot>,
    /// Stored accounts without a running instance (not signed in any more).
    orphans: Vec<AccountMeta>,
    /// Stored accounts whose start at the beginning of the program is still under way.
    starting: Vec<String>,
    /// The order of all accounts, by id.
    order: Vec<String>,
    areas: Vec<Area>,
    current_area: String,
    pub require_quantum_safe: bool,
    pub load_external_on_click: bool,
    pub notification_hide_content: bool,
    /// What the settings say about hiding the address in calls, with the organisation's value on
    /// top.
    pub calls_hide_ip: bool,
    /// Unread counters by conversation key; they outlive list reloads.
    unread: HashMap<String, u32>,
    /// The line "New" of conversations opened with unread messages, by key (`state/catchup.rs`).
    first_new: HashMap<String, catchup::FirstNew>,
    selected: Option<Selected>,
    title: String,
    messages: Vec<Msg>,
    /// The split view's second conversation, and which pane the person works in (0 or 1).
    second: Option<Pane>,
    focus: u8,
    /// Chats in windows of their own.
    wins: Windows,
    ui: Ui,
    unlocked: HashSet<(String, String)>,
    next_local: u64,
    traffic: TrafficLog,
    sheet_account: String,
    last_added: String,
    sign_in_state: &'static str,
    sign_in_url: String,
    sign_in_code: String,
    sign_in_backend: String,
    /// The input a `step` sign-in asks for (`phone`, `code`, `password`).
    sign_in_step: &'static str,
    /// JSON of the current step's extras (`hint`, `resendAt`), `""` without.
    sign_in_info: String,
    /// The device verification the dialog shows.
    verify: VerifyView,
    /// The people of the conversation the dialog shows.
    members: MembersView,
    /// The key backup of the account the settings show.
    kb: KeyBackupView,
    /// The Matrix spaces and the single sign-on the typed server offers.
    spaces: SpacesState,
    sso: SsoView,
    /// Fluent key of the shown error (`""` for none), translated when shown.
    error: &'static str,
    /// What the person was doing when it failed (`errinfo::CONTEXTS`), or `""`.
    error_ctx: &'static str,
    busy: u32,
    language: String,
    theme: String,
    accent: String,
    revision: i32,
    loc: Localizer,
    extra: Extras,
    cache_ui: offline::CacheUi,
    /// The title search over all conversations.
    conv_search: paging::ConvSearch,
    procs: Procs,
    /// Files in flight, previews and the people found for a mention.
    mx: Transfers,
    /// The viewer's pictures and the decoded voice messages (memory only).
    media: media::MediaState,
    /// `OpenPGP` messages: what a row shows of a message with a block.
    pgp: Option<std::sync::Arc<super::pgp::Pgp>>,
    mls: Option<std::sync::Arc<super::mls::Mls>>,
    /// What the rules did to conversations (area, order, mute).
    routes: sched::Routes,
    /// Conversations muted or marked as unread on this computer (`core::comfort`).
    marks: comfort::Marks,
}

impl State {
    pub fn new(init: Init<'_>) -> Self {
        let order = init.store.accounts.iter().map(|m| m.id.clone()).collect();
        Self {
            backends: init.backends,
            slots: Vec::new(),
            orphans: init.store.accounts,
            starting: Vec::new(),
            order,
            areas: init.store.areas,
            current_area: String::new(),
            require_quantum_safe: init.settings.require_quantum_safe,
            load_external_on_click: init.settings.load_external_on_click,
            notification_hide_content: init.settings.notification_hide_content,
            calls_hide_ip: init.settings.calls_hide_ip,
            unread: HashMap::new(),
            first_new: HashMap::new(),
            selected: None,
            title: String::new(),
            messages: Vec::new(),
            second: None,
            focus: 0,
            wins: Windows::default(),
            ui: init.settings.ui.clone(),
            unlocked: HashSet::new(),
            next_local: 0,
            traffic: init.traffic,
            sheet_account: String::new(),
            last_added: String::new(),
            sign_in_state: "idle",
            sign_in_url: String::new(),
            sign_in_code: String::new(),
            sign_in_backend: String::new(),
            sign_in_step: "",
            sign_in_info: String::new(),
            verify: VerifyView::default(),
            members: MembersView::default(),
            kb: KeyBackupView::default(),
            spaces: SpacesState::default(),
            sso: SsoView::default(),
            error: "",
            error_ctx: "",
            busy: 0,
            language: init.language.to_string(),
            theme: init.theme.to_string(),
            accent: init.accent.to_string(),
            // QML's `App.revision` starts at 0: the first snapshot must change it.
            revision: 1,
            loc: i18n::localizer(init.language),
            extra: Extras::default(),
            cache_ui: offline::CacheUi::default(),
            conv_search: paging::ConvSearch::default(),
            procs: Procs::default(),
            mx: Transfers::default(),
            media: media::MediaState::default(),
            pgp: None,
            mls: None,
            routes: sched::Routes::default(),
            marks: comfort::Marks::default(),
        }
    }

    // ---- texts and settings ----

    /// The notes chat has no title of its own; it gets the translated one.
    fn display_title(&self, c: &Conversation) -> String {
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
                let slot = self.slot(&sel.account)?;
                let c = slot.conversations.iter().find(|c| c.id == sel.id)?;
                Some(self.display_title(c))
            });
            if let Some(title) = title {
                self.title = title;
            }
            let second = self.second.as_ref().and_then(|p| {
                let slot = self.slot(&p.sel.account)?;
                let c = slot.conversations.iter().find(|c| c.id == p.sel.id)?;
                Some(self.display_title(c))
            });
            if let (Some(title), Some(p)) = (second, self.second.as_mut()) {
                p.title = title;
            }
            self.win_retitle();
        }
    }

    pub fn set_theme(&mut self, name: &str) {
        self.theme = name.to_string();
    }

    pub fn set_accent(&mut self, color: &str) {
        self.accent = color.to_string();
    }

    /// Sets a display or input choice; `false` when the name or value is not valid.
    pub fn set_ui(&mut self, key: &str, value: &str) -> bool {
        self.ui.set(key, value)
    }

    pub fn set_error(&mut self, kind: ErrorKind) {
        self.error = error_key(kind);
        self.error_ctx = "";
    }

    /// An error that is told with what the person was doing (`errinfo::CONTEXTS`).
    pub fn set_error_during(&mut self, context: &'static str, kind: ErrorKind) {
        self.error = error_key(kind);
        self.error_ctx = context;
    }

    pub fn clear_error(&mut self) {
        self.error = "";
        self.error_ctx = "";
        self.error_ctx = "";
    }

    /// The disk refused (or takes again) the account store or the settings: the banner says so,
    /// the changes stay in memory and are written with the next save.
    pub fn set_storage_failed(&mut self, failed: bool) {
        if failed {
            self.error = ERROR_STORAGE;
        } else if self.error == ERROR_STORAGE {
            self.error = "";
        }
    }

    pub fn storage_failed(&self) -> bool {
        self.error == ERROR_STORAGE
    }

    pub fn add_busy(&mut self, delta: i32) {
        self.busy = self.busy.saturating_add_signed(delta);
    }

    // ---- accounts ----

    pub fn slot(&self, key: &str) -> Option<&Slot> {
        self.slots.iter().find(|s| s.meta.id == key)
    }

    fn slot_mut(&mut self, key: &str) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|s| s.meta.id == key)
    }

    pub fn signed_in(&self) -> bool {
        !self.slots.is_empty()
    }

    pub fn account_of(&self, key: &str) -> Option<AccountId> {
        self.slot(key).map(|s| s.account.id.clone())
    }

    /// The stored data of an account that is not running (restart after a
    /// failed sign-in check), taken out of the orphans.
    pub fn take_stored(&mut self, backend: &str, profile: &str) -> Option<AccountMeta> {
        let id = store::account_id(backend, profile);
        let pos = self.orphans.iter().position(|m| m.id == id)?;
        Some(self.orphans.remove(pos))
    }

    /// Keeps the stored data of an account that did not start.
    pub fn park_meta(&mut self, meta: AccountMeta) {
        if !self.order.contains(&meta.id) {
            self.order.push(meta.id.clone());
        }
        if !self.orphans.iter().any(|m| m.id == meta.id) {
            self.orphans.push(meta);
        }
    }

    /// The start of a stored account began (`true`) or is over, however it went.
    pub fn set_starting(&mut self, id: &str, on: bool) {
        self.starting.retain(|k| k != id);
        if on {
            self.starting.push(id.to_string());
        }
    }

    /// Backend id and profile of every account, running or not.
    pub fn all_profiles(&self) -> Vec<(String, String)> {
        self.store_data()
            .accounts
            .into_iter()
            .filter(|m| !m.placeholder)
            .map(|m| (m.backend, m.profile))
            .collect()
    }

    /// The ids of the stored accounts of a backend, in store order.
    pub fn stored_profiles(&self, backend: &str) -> Vec<String> {
        self.orphans
            .iter()
            .filter(|m| m.backend == backend && !m.placeholder)
            .map(|m| m.profile.clone())
            .collect()
    }

    pub fn profile_in_use(&self, profile: &str) -> bool {
        self.slots.iter().any(|s| s.meta.profile == profile)
            || self.orphans.iter().any(|m| m.profile == profile)
    }

    /// Fills in label, colour and abbreviation that the person has not set.
    pub fn complete_meta(&self, meta: &mut AccountMeta, server: Option<&str>, name: &str) {
        if meta.server.is_none() {
            meta.server = server.and_then(store::clean_server);
        }
        if meta.label.is_empty() {
            meta.label = suggest::label_for(server, name);
        }
        if meta.color.is_empty() {
            let used: Vec<String> = self.slots.iter().map(|s| s.meta.color.clone()).collect();
            meta.color = suggest::colour_for(&meta.label, &used);
        }
        if meta.abbr.is_empty() {
            meta.abbr = suggest::abbr_for(&meta.label);
        }
    }

    /// An account that runs now. Another slot of the same backend and server
    /// with the same account refuses it (`false`).
    pub fn add_slot(
        &mut self,
        meta: AccountMeta,
        account: Account,
        caps: Capabilities,
        sheet: DataSheet,
    ) -> bool {
        if self.slots.iter().any(|s| {
            s.meta.backend == meta.backend
                && s.account.id == account.id
                && s.meta.maybe_same_server(&meta)
        }) {
            return false;
        }
        if !self.order.contains(&meta.id) {
            self.order.push(meta.id.clone());
        }
        let rank = |id: &str, order: &[String]| order.iter().position(|o| o == id);
        let at = self
            .slots
            .iter()
            .position(|s| rank(&s.meta.id, &self.order) > rank(&meta.id, &self.order))
            .unwrap_or(self.slots.len());
        self.slots.insert(
            at,
            Slot {
                meta,
                account,
                caps,
                sheet,
                state: AccState::Connecting,
                presence: Presence::Unknown,
                security: None,
                conv_security: HashMap::new(),
                conversations: Vec::new(),
                more: None,
                listed_all: false,
                sends_unread: false,
                process: None,
            },
        );
        true
    }

    /// Forgets an account for good (sign-out).
    pub fn remove_slot(&mut self, key: &str) {
        self.slots.retain(|s| s.meta.id != key);
        self.orphans.retain(|m| m.id != key);
        self.order.retain(|o| o != key);
        self.forget(key);
    }

    fn forget(&mut self, key: &str) {
        let prefix = format!("{key}|");
        self.unread.retain(|k, _| !k.starts_with(&prefix));
        self.first_new.retain(|k, _| !k.starts_with(&prefix));
        self.unlocked.retain(|(k, _)| !k.starts_with(&prefix));
        self.traffic.remove_account(key);
        self.spaces_forget(key);
        if self.selected.as_ref().is_some_and(|s| s.account == key) {
            self.deselect();
        }
        self.close_second_of(key);
        self.close_windows_of(key);
        if self.sheet_account == key {
            self.sheet_account.clear();
        }
    }

    /// Whether the account is blocked (no slot counts as blocked: nothing
    /// may be shown for it).
    pub fn is_blocked(&self, key: &str) -> bool {
        self.slot(key).is_none_or(|s| s.state == AccState::Blocked)
    }

    /// A (re)start of the account's connection: the only way out of
    /// `Blocked` besides a changed policy, which starts here too. What was
    /// known about its protection is stale.
    pub fn begin_connect(&mut self, key: &str) {
        if let Some(s) = self.slot_mut(key) {
            s.state = AccState::Connecting;
            s.security = None;
            s.conv_security.clear();
        }
    }

    /// `Blocked` is sticky: only [`State::begin_connect`] lifts it. Whatever
    /// is not a working connection knows nothing about the protection.
    pub fn set_accounts_state(&mut self, key: &str, state: AccState) {
        let Some(s) = self.slot_mut(key) else { return };
        if s.state == AccState::Blocked {
            return;
        }
        s.state = state;
        if state != AccState::Connected {
            s.security = None;
            s.conv_security.clear();
        }
        if state == AccState::Blocked {
            s.conversations.clear();
            s.presence = Presence::Unknown;
            if self.selected.as_ref().is_some_and(|s| s.account == key) {
                self.deselect();
            }
            self.close_second_of(key);
            self.close_windows_of(key);
        }
    }

    /// A backend call of this account failed.
    pub fn account_failed(&mut self, key: &str, kind: ErrorKind) {
        if kind == ErrorKind::InsecureConnection {
            self.set_accounts_state(key, AccState::Blocked);
            return;
        }
        if self
            .slot(key)
            .is_some_and(|s| s.state == AccState::Connecting)
        {
            self.set_accounts_state(key, AccState::Offline);
        }
        // An instance that is not signed in has nothing to tell.
        if kind != ErrorKind::NotSignedIn {
            self.set_error(kind);
        }
    }

    pub fn set_conversations(&mut self, key: &str, conversations: Vec<Conversation>) {
        // A reload that was under way when the account was blocked or removed.
        if self.is_blocked(key) {
            return;
        }
        let mut counters = Vec::new();
        for c in &conversations {
            let ck = conv_key(key, &c.id.0);
            let local = self.unread.get(&ck).copied().unwrap_or(0);
            let count = if self.reading(&ck) {
                0
            } else if c.unread > 0 {
                c.unread
            } else {
                local
            };
            counters.push((ck, count));
        }
        let prefix = format!("{key}|");
        self.unread.retain(|k, _| !k.starts_with(&prefix));
        self.unread
            .extend(counters.into_iter().filter(|(_, n)| *n > 0));
        if let Some(s) = self.slot_mut(key) {
            s.conversations = conversations;
        }
    }

    pub fn set_presence(&mut self, key: &str, presence: Presence) {
        if let Some(s) = self.slot_mut(key) {
            s.presence = presence;
        }
    }

    pub fn set_security(&mut self, key: &str, conversation: Option<&str>, info: SecurityInfo) {
        if let Some(s) = self.slot_mut(key) {
            match conversation {
                None => s.security = Some(info),
                Some(c) => {
                    s.conv_security.insert(c.to_string(), info);
                }
            }
        }
    }

    /// After a reconnect the protection may have changed: forget what is known.
    pub fn clear_security(&mut self, key: &str) {
        if let Some(s) = self.slot_mut(key) {
            s.security = None;
            s.conv_security.clear();
        }
    }

    pub fn selected_conversation(&self) -> Option<(String, ConversationId)> {
        self.selected
            .as_ref()
            .map(|s| (s.account.clone(), s.id.clone()))
    }

    // ---- the person's choices per account ----

    pub fn rename_account(&mut self, key: &str, label: &str) -> bool {
        let Some(label) = store::clean_label(label) else {
            return false;
        };
        self.slot_mut(key).map(|s| s.meta.label = label).is_some()
    }

    pub fn set_account_color(&mut self, key: &str, color: &str) -> bool {
        let Some(color) = store::clean_color(color) else {
            return false;
        };
        self.slot_mut(key).map(|s| s.meta.color = color).is_some()
    }

    pub fn set_account_abbr(&mut self, key: &str, abbr: &str) -> bool {
        let Some(abbr) = store::clean_abbr(abbr) else {
            return false;
        };
        self.slot_mut(key).map(|s| s.meta.abbr = abbr).is_some()
    }

    pub fn set_account_area(&mut self, key: &str, area: &str) -> bool {
        let area = (!area.is_empty()).then(|| area.to_string());
        if area
            .as_ref()
            .is_some_and(|a| !self.areas.iter().any(|x| x.id == *a))
        {
            return false;
        }
        self.slot_mut(key).map(|s| s.meta.area = area).is_some()
    }

    pub fn set_allow_unprotected(&mut self, key: &str, allowed: bool) -> bool {
        self.slot_mut(key)
            .map(|s| s.meta.allow_unprotected = allowed)
            .is_some()
    }

    pub fn set_calls_private_peers(&mut self, key: &str, on: bool) -> bool {
        self.slot_mut(key)
            .map(|s| s.meta.calls_private_peers = on)
            .is_some()
    }

    pub fn set_read_receipts(&mut self, key: &str, on: bool) -> bool {
        self.slot_mut(key)
            .map(|s| s.meta.read_receipts = on)
            .is_some()
    }

    pub fn set_typing_indicator(&mut self, key: &str, on: bool) -> bool {
        self.slot_mut(key)
            .map(|s| s.meta.typing_indicator = on)
            .is_some()
    }

    /// Switches an optional feature. `None` when the account or the feature
    /// is unknown or the feature is not optional; else the settings to push.
    pub fn set_feature_enabled(
        &mut self,
        key: &str,
        feat: &str,
        on: bool,
    ) -> Option<PrivacySettings> {
        let slot = self.slot_mut(key)?;
        if !slot
            .sheet
            .flows
            .iter()
            .any(|f| f.feature == feat && f.optional)
        {
            return None;
        }
        match feat {
            feature::READ_RECEIPTS => slot.meta.read_receipts = on,
            feature::TYPING => slot.meta.typing_indicator = on,
            _ if on => {
                slot.meta.disabled_features.remove(feat);
            }
            _ => {
                slot.meta.disabled_features.insert(feat.to_string());
            }
        }
        Some(privacy_of(&slot.meta))
    }

    pub fn privacy(&self, key: &str) -> Option<PrivacySettings> {
        self.slot(key).map(|s| privacy_of(&s.meta))
    }

    pub fn policy(&self, key: &str) -> Option<SecurityPolicy> {
        self.slot(key)
            .map(|s| self.policy_for(s.meta.allow_unprotected))
    }

    /// The policy of an account that may not exist yet: its own choice and
    /// the global one.
    pub fn policy_for(&self, allow_unprotected: bool) -> SecurityPolicy {
        SecurityPolicy {
            allow_unprotected,
            require_quantum_safe: self.require_quantum_safe,
        }
    }

    pub fn keys(&self) -> Vec<String> {
        self.slots.iter().map(|s| s.meta.id.clone()).collect()
    }

    // ---- areas ----

    pub fn create_area(&mut self, name: &str, id: String) -> Option<String> {
        let name = store::clean_area_name(name)?;
        if self.areas.len() >= store::MAX_AREAS || self.areas.iter().any(|a| a.id == id) {
            return None;
        }
        self.areas.push(Area {
            id: id.clone(),
            name,
        });
        Some(id)
    }

    pub fn rename_area(&mut self, id: &str, name: &str) -> bool {
        let Some(name) = store::clean_area_name(name) else {
            return false;
        };
        self.areas
            .iter_mut()
            .find(|a| a.id == id)
            .map(|a| a.name = name)
            .is_some()
    }

    pub fn delete_area(&mut self, id: &str) -> bool {
        let before = self.areas.len();
        self.areas.retain(|a| a.id != id);
        for m in self
            .slots
            .iter_mut()
            .map(|s| &mut s.meta)
            .chain(self.orphans.iter_mut())
        {
            if m.area.as_deref() == Some(id) {
                m.area = None;
            }
        }
        if self.current_area == id {
            self.current_area.clear();
        }
        self.areas.len() != before
    }

    pub fn select_area(&mut self, id: &str) {
        self.current_area = if self.areas.iter().any(|a| a.id == id) {
            id.to_string()
        } else {
            String::new()
        };
    }

    pub fn area_id_in_use(&self, id: &str) -> bool {
        self.areas.iter().any(|a| a.id == id)
    }

    // ---- the store ----

    pub fn store_data(&self) -> StoreData {
        let find = |id: &str| {
            self.slots
                .iter()
                .map(|s| &s.meta)
                .chain(&self.orphans)
                .find(|m| m.id == id)
                .cloned()
        };
        StoreData {
            areas: self.areas.clone(),
            accounts: self.order.iter().filter_map(|id| find(id)).collect(),
        }
    }

    /// Back to the empty first-run state (after the local data was deleted).
    pub fn reset(&mut self, settings: &Settings) {
        let revision = self.revision + 1;
        let backends = std::mem::take(&mut self.backends);
        *self = Self::new(Init {
            backends,
            store: StoreData::default(),
            settings,
            language: &settings.language,
            theme: &settings.theme,
            accent: &settings.accent,
            traffic: TrafficLog::default(),
        });
        self.revision = revision;
    }

    // ---- traffic ----

    pub fn clear_traffic(&mut self) {
        self.traffic.clear();
    }

    pub fn prune_traffic(&mut self, now: i64) -> bool {
        self.traffic.prune(now)
    }

    pub fn traffic_file_text(&self) -> String {
        self.traffic.to_file_text()
    }

    // ---- events ----

    /// Applies an event of the account `key`. Events of an account that is
    /// gone are dropped; of a blocked one only its traffic is kept (it did
    /// happen).
    pub fn apply_event(&mut self, key: &str, event: Event) -> Applied {
        let mut applied = Applied::default();
        let Some(blocked) = self.slot(key).map(|s| s.state == AccState::Blocked) else {
            return applied;
        };
        if blocked && !matches!(event, Event::Traffic(_)) {
            return applied;
        }
        match event {
            Event::Connection(ConnectionState::Connected) => {
                applied.resync = self
                    .slot(key)
                    .is_some_and(|s| s.state == AccState::Reconnecting);
                self.set_accounts_state(key, AccState::Connected);
            }
            Event::Connection(_) => self.set_accounts_state(key, AccState::Reconnecting),
            Event::Presence { account, presence } => {
                if let Some(s) = self.slot_mut(key)
                    && s.account.id == account
                {
                    s.presence = presence;
                }
            }
            Event::Message(m) => {
                applied.notify = self.incoming_of(key, &m);
                applied.reload = self.apply_message(key, &m);
            }
            Event::MessageEdited(m) => self.apply_edit(key, &m),
            Event::PollChanged {
                conversation,
                message,
                poll,
            } => self.convo_set_poll(key, &conversation.0, &message.0, &poll),
            Event::ReactionsChanged {
                conversation,
                message,
                reactions,
            } => self.set_reactions(key, &conversation, &message.0, reactions),
            Event::MessageDeleted {
                conversation,
                message,
            } => self.apply_delete(key, &conversation, &message.0),
            Event::Unread {
                conversation,
                count,
            } => {
                let ck = conv_key(key, &conversation.0);
                if let Some(s) = self.slot_mut(key) {
                    s.sends_unread = true;
                }
                if count == 0 || self.reading(&ck) {
                    self.unread.remove(&ck);
                } else {
                    self.unread.insert(ck, count);
                }
            }
            Event::Traffic(rec) => applied.traffic = Some(self.traffic.push(key, &rec)),
            _ => {}
        }
        applied
    }

    fn apply_message(&mut self, key: &str, m: &Message) -> bool {
        let ck = conv_key(key, &m.conversation.0);
        let counts = self.slot(key).is_some_and(|s| !s.sends_unread);
        if self.selected.as_ref().is_some_and(|s| s.key == ck) {
            upsert(&mut self.messages, Msg::from_message(m));
        }
        if let Some(p) = self.second.as_mut().filter(|p| p.sel.key == ck) {
            upsert(&mut p.messages, Msg::from_message(m));
        }
        if let Some(w) = self.win_by_key_mut(&ck) {
            upsert(&mut w.pane.messages, Msg::from_message(m));
        }
        // What is shown in the pane that is not worked in still counts as unread.
        if !self.reading(&ck) && !m.from_me && counts {
            let n = self.unread.entry(ck).or_insert(0);
            *n = n.saturating_add(1);
        }
        let Some(conv) = self
            .slot_mut(key)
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

    /// Whether the person works in this conversation: it is open in the focused pane. Only
    /// then it counts as read.
    fn reading(&self, key: &str) -> bool {
        if let Some(r) = self.win_reading(key) {
            return r;
        }
        if self.focus == 1 {
            self.second.as_ref().is_some_and(|p| p.sel.key == key)
        } else {
            self.selected.as_ref().is_some_and(|s| s.key == key)
        }
    }

    // ---- selection and history ----

    /// Selects a conversation, marks it read locally and clears the shown
    /// history. Returns what to load; `None` for an unknown conversation. An
    /// empty `conversation` deselects.
    pub fn select(&mut self, account: &str, conversation: &str) -> Option<SelectJob> {
        if conversation.is_empty() {
            self.deselect();
            return None;
        }
        let slot = self
            .slot(account)
            .filter(|s| s.state != AccState::Blocked)?;
        let conv = slot.conversations.iter().find(|c| c.id.0 == conversation)?;
        let (id, title) = (conv.id.clone(), self.display_title(conv));
        let job = SelectJob {
            account_key: account.to_string(),
            account: slot.account.id.clone(),
            conversation: id.clone(),
        };
        let key = conv_key(account, conversation);
        // The conversation has a window: that comes to the front instead.
        if let Some(id) = self.win_by_key(&key).map(|w| w.id) {
            self.window_raise(id);
            return None;
        }
        // The conversation moves over from the second pane.
        if self.second.as_ref().is_some_and(|p| p.sel.key == key) {
            self.second = None;
        }
        self.focus = 0;
        self.cache_ui.jump.clear();
        self.take_unread(&key, true);
        self.reset_older(&key);
        self.title = title;
        self.messages.clear();
        self.selected = Some(Selected {
            account: account.to_string(),
            id,
            key,
        });
        Some(job)
    }

    /// Opens a conversation in the second pane and works in that pane. Returns what to
    /// load; `None` for an unknown or blocked one, or the one the first pane shows. An
    /// empty `conversation` closes the second pane.
    pub fn select_second(&mut self, account: &str, conversation: &str) -> Option<SelectJob> {
        if conversation.is_empty() {
            self.close_second();
            return None;
        }
        if let Some(id) = self.window_id_of(account, conversation) {
            self.window_raise(id);
            return None;
        }
        let slot = self
            .slot(account)
            .filter(|s| s.state != AccState::Blocked)?;
        let conv = slot.conversations.iter().find(|c| c.id.0 == conversation)?;
        let key = conv_key(account, conversation);
        if self.selected.as_ref().is_some_and(|s| s.key == key) {
            return None;
        }
        let (id, title) = (conv.id.clone(), self.display_title(conv));
        let job = SelectJob {
            account_key: account.to_string(),
            account: slot.account.id.clone(),
            conversation: id.clone(),
        };
        self.focus = 1;
        self.take_unread(&key, true);
        self.reset_older(&key);
        self.second = Some(Pane {
            sel: Selected {
                account: account.to_string(),
                id,
                key,
            },
            title,
            messages: Vec::new(),
        });
        Some(job)
    }

    /// Closes the second pane; the person works in the first one again.
    pub fn close_second(&mut self) {
        self.second = None;
        self.focus = 0;
    }

    fn close_second_of(&mut self, account: &str) {
        if self
            .second
            .as_ref()
            .is_some_and(|p| p.sel.account == account)
        {
            self.close_second();
        }
    }

    /// The person works in pane `n` (0 or 1; 1 only with a second pane). What that pane shows
    /// counts as read now: the job tells the hub to say so to the backend when it had unread
    /// messages.
    pub fn set_focus(&mut self, n: u8) -> Option<SelectJob> {
        self.focus = u8::from(n == 1 && self.second.is_some());
        let sel = if self.focus == 1 {
            self.second.as_ref()?.sel.clone()
        } else {
            self.selected.clone()?
        };
        self.take_unread(&sel.key, false)?;
        self.resolve_first_new(&sel.account, &sel.id);
        let slot = self.slot(&sel.account)?;
        Some(SelectJob {
            account_key: sel.account,
            account: slot.account.id.clone(),
            conversation: sel.id,
        })
    }

    /// Whether the person works in this conversation now (see [`State::reading`]).
    pub fn is_reading(&self, account: &str, conversation: &ConversationId) -> bool {
        self.reading(&conv_key(account, &conversation.0))
    }

    fn deselect(&mut self) {
        self.selected = None;
        self.title.clear();
        self.messages.clear();
    }

    /// The loaded history of a conversation. Messages that arrived or were
    /// sent while loading stay, without duplicates. `false` when the
    /// conversation is not the selected one any more: nothing was shown.
    pub fn set_history(
        &mut self,
        account: &str,
        conversation: &ConversationId,
        loaded: &[Message],
    ) -> bool {
        let is = |s: &Selected| s.account == account && s.id == *conversation;
        if self.selected.as_ref().is_some_and(is) {
            self.messages = merge_history(std::mem::take(&mut self.messages), loaded);
        } else if let Some(p) = self.second.as_mut().filter(|p| is(&p.sel)) {
            p.messages = merge_history(std::mem::take(&mut p.messages), loaded);
        } else if let Some(list) = self.win_messages_mut(account, conversation) {
            *list = merge_history(std::mem::take(list), loaded);
        } else {
            return false;
        }
        self.resolve_first_new(account, conversation);
        true
    }

    pub fn unlock_external(&mut self, account: &str, conversation: &str, message: &str) {
        if self.slot(account).is_some() && !message.is_empty() {
            self.unlocked
                .insert((conv_key(account, conversation), message.to_string()));
        }
    }

    pub fn external_allowed(&self, account: &str, conversation: &str, message: &str) -> bool {
        !self.load_external_on_click
            || self
                .unlocked
                .contains(&(conv_key(account, conversation), message.to_string()))
    }

    // ---- sending ----

    /// Shows a pending message in the conversation the draft was written
    /// for, which has to be the selected one. `None` for an empty text,
    /// another selection or a blocked account.
    #[cfg(test)]
    pub fn begin_send(&mut self, account: &str, conversation: &str, text: &str) -> Option<SendJob> {
        self.begin_send_with(account, conversation, text, None, &[])
    }

    /// As [`State::begin_send`], with a quote and mentions (ranges in characters of `text`).
    pub fn begin_send_with(
        &mut self,
        account: &str,
        conversation: &str,
        text: &str,
        reply_to: Option<&str>,
        mentions: &[Mention],
    ) -> Option<SendJob> {
        // A trimmed text moves the mentions' ranges by what was cut at the front.
        let lead = text.chars().take_while(|c| c.is_whitespace()).count();
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let mentions: Vec<Mention> = mentions
            .iter()
            .filter(|m| m.start >= lead)
            .map(|m| Mention {
                start: m.start - lead,
                ..m.clone()
            })
            .filter(|m| m.start + m.len <= text.chars().count())
            .collect();
        let is = |s: &Selected| s.account == account && s.id.0 == conversation;
        let in_second = self.second.as_ref().is_some_and(|p| is(&p.sel));
        let in_window = self.window_id_of(account, conversation).is_some();
        let sel = if in_second {
            self.second.as_ref().map(|p| &p.sel)
        } else if in_window {
            self.win_by_key(&conv_key(account, conversation))
                .map(|w| &w.pane.sel)
        } else {
            self.selected.as_ref().filter(|s| is(s))
        }?;
        let (account_key, conversation) = (sel.account.clone(), sel.id.clone());
        let slot = self
            .slot(&account_key)
            .filter(|s| s.state != AccState::Blocked)?;
        let (account, sender) = (slot.account.id.clone(), slot.account.display_name.clone());
        let rich = slot.caps.rich_text;
        self.next_local += 1;
        let local_id = format!("{LOCAL_PREFIX}{}", self.next_local);
        let now = now_ms();
        let quoted = reply_to.and_then(|id| {
            let shown = if in_second {
                self.second.as_ref().map(|p| &p.messages)
            } else if in_window {
                self.win_by_key(&conv_key(&account_key, &conversation.0))
                    .map(|w| &w.pane.messages)
            } else {
                Some(&self.messages)
            };
            shown?
                .iter()
                .find(|m| m.id == id)
                .map(quote_of)
                .or_else(|| {
                    Some(ReplyRef {
                        id: MessageId(id.to_string()),
                        ..ReplyRef::default()
                    })
                })
        });
        let (html, plain) = html_and_plain(text, &mentions);
        let msg = Msg {
            id: local_id.clone(),
            sender,
            html,
            plain,
            text: text.to_string(),
            sent_at_ms: now,
            from_me: true,
            pending: true,
            reply: quoted,
            mentions: mentions.clone(),
            ..Msg::default()
        };
        let at_key = conv_key(&account_key, &conversation.0);
        match self.second.as_mut().filter(|_| in_second) {
            Some(p) => p.messages.push(msg),
            None => match self.win_by_key_mut(&at_key).filter(|_| in_window) {
                Some(w) => w.pane.messages.push(msg),
                None => self.messages.push(msg),
            },
        }
        if let Some(conv) = self
            .slot_mut(&account_key)
            .and_then(|s| s.conversations.iter_mut().find(|c| c.id == conversation))
        {
            conv.preview = Some(preview_of(text));
            conv.last_activity_ms = Some(now);
        }
        Some(SendJob {
            local_id,
            account_key,
            account,
            conversation,
            text: text.to_string(),
            reply_to: reply_to.map(|id| MessageId(id.to_string())),
            mentions,
            rich,
        })
    }

    /// The backend's answer for a message shown by [`State::begin_send`].
    pub fn finish_send(&mut self, local_id: &str, result: Result<(), ErrorKind>) {
        if let Err(kind) = result {
            self.set_error_during("send", kind);
        }
        // The echo event may have replaced the local message already.
        let second = self.second.iter_mut().flat_map(|p| p.messages.iter_mut());
        let wins = self
            .wins
            .list
            .iter_mut()
            .flat_map(|w| w.pane.messages.iter_mut());
        if let Some(m) = self
            .messages
            .iter_mut()
            .chain(second)
            .chain(wins)
            .find(|m| m.id == local_id)
        {
            m.pending = false;
            m.failed = result.is_err();
        }
    }

    // ---- sign-in ----

    pub fn sign_in_reset(&mut self) {
        self.sign_in_state = "idle";
        self.sign_in_url.clear();
        self.sign_in_code.clear();
        self.sign_in_backend.clear();
        self.sign_in_step = "";
        self.sign_in_info.clear();
    }

    pub fn sign_in_started(&mut self, backend: &str) {
        self.sign_in_backend = backend.to_string();
    }

    pub fn sign_in_prompt(&mut self, browser: bool, url: &str, code: Option<&str>) {
        self.error = "";
        self.error_ctx = "";
        self.sign_in_state = if browser { "browser" } else { "waiting" };
        self.sign_in_url = url.to_string();
        self.sign_in_code = code.unwrap_or_default().to_string();
    }

    /// A stepwise sign-in asks for the input `step` names (`phone`, `code`,
    /// `password`; `false` for a step the interface does not know). `error` is
    /// the text of a wrong answer to the step before, if any.
    pub fn sign_in_step(&mut self, step: &str, error: Option<ErrorKind>) -> bool {
        let step = match step {
            "phone" => "phone",
            "code" => "code",
            "password" => "password",
            _ => return false,
        };
        self.sign_in_state = "step";
        self.sign_in_step = step;
        self.error = error.map_or("", stepwise_error_key);
        self.error_ctx = "";
        true
    }

    /// What the step that was just shown adds: the hint the account set for
    /// its password (plain text) and when a code can be asked for again
    /// (`wait_secs` from now; 0: not at all). Not called again when the same
    /// step is shown after a wrong input, so the countdown keeps running.
    pub fn sign_in_step_info(&mut self, hint: &str, wait_secs: u64) {
        let resend_at = if wait_secs == 0 {
            0
        } else {
            now_ms().saturating_add(i64::try_from(wait_secs.min(86_400)).unwrap_or(0) * 1000)
        };
        self.sign_in_info = json!({"hint": hint, "resendAt": resend_at}).to_string();
    }

    /// A stepwise sign-in that ended: Telegram's own words for what the
    /// person can do about it.
    pub fn sign_in_failed_stepwise(&mut self, kind: ErrorKind) {
        self.sign_in_failed(kind);
        self.error = stepwise_error_key(kind);
    }

    pub fn sign_in_done(&mut self, added: &str) {
        let backend = std::mem::take(&mut self.sign_in_backend);
        self.sign_in_step = "";
        self.sign_in_info.clear();
        self.sign_in_state = "done";
        self.sign_in_url.clear();
        self.sign_in_code.clear();
        self.last_added = added.to_string();
        self.sign_in_backend = backend;
    }

    pub fn sign_in_failed(&mut self, kind: ErrorKind) {
        self.sign_in_reset();
        self.sign_in_state = "failed";
        self.set_error_during("sign-in", kind);
    }

    /// The sign-in worked but the account is already there.
    pub fn sign_in_duplicate(&mut self) {
        self.sign_in_reset();
        self.sign_in_state = "failed";
        self.error = ERROR_ACCOUNT_EXISTS;
        self.error_ctx = "";
    }

    /// Leaves a `failed` sign-in together with its error text.
    pub fn sign_in_cancel(&mut self) {
        if self.sign_in_state == "failed" {
            self.error = "";
            self.error_ctx = "";
        }
        self.sign_in_reset();
    }

    pub fn backend_info(&self, id: &str) -> Option<&BackendInfo> {
        self.backends.iter().find(|b| b.id == id)
    }

    // ---- output ----

    fn account_unread(&self, slot: &Slot) -> u32 {
        slot.conversations
            .iter()
            .map(|c| self.counted_unread(&slot.meta.id, c))
            .fold(0, u32::saturating_add)
    }

    /// What one conversation adds to a badge: nothing when it is muted (by the
    /// service, a rule or locally), one when it is only marked as unread.
    /// The account and the space counters share it.
    fn counted_unread(&self, account: &str, c: &Conversation) -> u32 {
        let key = conv_key(account, &c.id.0);
        if c.muted || self.rule_muted(&key) || self.local_muted(&key) {
            return 0;
        }
        let n = self.unread.get(&key).copied().unwrap_or(0);
        // A conversation marked as unread counts as one until it is opened.
        if n == 0 && self.marked_unread(&key) {
            1
        } else {
            n
        }
    }

    fn selected_slot(&self) -> Option<&Slot> {
        self.selected.as_ref().and_then(|s| self.slot(&s.account))
    }

    fn in_current_area(&self, slot: &Slot) -> bool {
        self.current_area.is_empty()
            || slot.meta.area.as_deref() == Some(self.current_area.as_str())
    }

    pub fn accounts_rows(&self) -> Vec<AccountRow> {
        self.slots
            .iter()
            .map(|s| {
                let c = s.caps;
                let (process_state, process_text, process_tip, process_restarts, sandbox_summary) =
                    self.process_columns(s);
                AccountRow {
                    process_state,
                    process_text,
                    process_tip,
                    process_restarts,
                    sandbox_summary,
                    account_id: s.meta.id.clone(),
                    backend: s.meta.backend.clone(),
                    name: s.account.display_name.clone(),
                    label: s.meta.label.clone(),
                    color: s.meta.color.clone(),
                    abbr: s.meta.abbr.clone(),
                    area_id: s.meta.area.clone().unwrap_or_default(),
                    kind: account_kind_name(s.account.kind).into(),
                    state: s.state.name().into(),
                    error_text: if s.state == AccState::Blocked {
                        self.tr(error_key(ErrorKind::InsecureConnection), None)
                    } else {
                        String::new()
                    },
                    presence: presence_name(s.presence).into(),
                    level: s.level().into(),
                    unread: self.account_unread(s),
                    allow_unprotected: s.meta.allow_unprotected,
                    read_receipts: s.meta.read_receipts,
                    typing_indicator: s.meta.typing_indicator,
                    sync_out: s.meta.sync_out,
                    sync_in: s.meta.sync_in,
                    caps: caps_array(c),
                    cap_verification: c.device_verification,
                    cap_key_backup: c.key_backup,
                    calls_private_peers: s.meta.calls_private_peers,
                }
            })
            .collect()
    }

    pub fn areas_rows(&self) -> Vec<AreaRow> {
        self.areas
            .iter()
            .map(|a| {
                let members = self
                    .slots
                    .iter()
                    .filter(|s| s.meta.area.as_deref() == Some(a.id.as_str()));
                AreaRow {
                    area_id: a.id.clone(),
                    name: a.name.clone(),
                    unread: members
                        .clone()
                        .map(|s| self.account_unread(s))
                        .fold(0, u32::saturating_add),
                    account_count: u32::try_from(members.count()).unwrap_or(u32::MAX),
                }
            })
            .collect()
    }

    pub fn conversation_rows(&self) -> Vec<ConvRow> {
        let mut rows: Vec<ConvRow> = self
            .slots
            .iter()
            .filter(|s| s.state != AccState::Blocked)
            .flat_map(|s| {
                s.conversations.iter().filter_map(move |c| {
                    let key = conv_key(&s.meta.id, &c.id.0);
                    // A rule may list the conversation under another area.
                    if !self.conv_in_area(s, &key) || !self.in_current_space(&s.meta.id, &c.id.0) {
                        return None;
                    }
                    Some(ConvRow {
                        unread: self.unread.get(&key).copied().unwrap_or(0),
                        muted: c.muted || self.rule_muted(&key) || self.local_muted(&key),
                        marked_unread: self.marked_unread(&key),
                        key,
                        account_id: s.meta.id.clone(),
                        conv_id: c.id.0.clone(),
                        title: self.display_title(c),
                        kind: conversation_kind_name(c.kind).into(),
                        preview: c.preview.clone().unwrap_or_default(),
                        last_activity_ms: c.last_activity_ms.unwrap_or(0),
                        account_color: s.meta.color.clone(),
                        account_abbr: s.meta.abbr.clone(),
                        account_name: s.meta.label.clone(),
                        level: self.level_of(s, &c.id.0).into(),
                        stale: Self::is_stale(s),
                    })
                })
            })
            .collect();
        // Stable: equal times keep the account order. Unknown times go last, and what a rule
        // marked as low priority goes after everything else.
        rows.sort_by_key(|c| (self.rule_low(&c.key), std::cmp::Reverse(c.last_activity_ms)));
        rows
    }

    pub fn message_rows(&self) -> Vec<MsgRow> {
        let Some(sel) = &self.selected else {
            return Vec::new();
        };
        self.rows_of(&sel.key, &self.messages)
    }

    pub fn second_message_rows(&self) -> Vec<MsgRow> {
        let Some(p) = &self.second else {
            return Vec::new();
        };
        self.rows_of(&p.sel.key, &p.messages)
    }

    /// The rows of a pane's messages.
    pub(super) fn rows_of(&self, conv_key: &str, messages: &[Msg]) -> Vec<MsgRow> {
        let counts = convo::reply_counts(messages);
        let rows = messages
            .iter()
            .map(|m| self.row_of(conv_key, m, &counts))
            .collect();
        // After the rows: they read the wire messages, which may start the session.
        let mut rows = self.mls_mark_plain(conv_key, messages, rows);
        if let Some(row) = self
            .first_new_index(conv_key, messages)
            .and_then(|i| rows.get_mut(i))
        {
            row.first_new = true;
        }
        rows
    }

    fn row_of(&self, conv_key: &str, m: &Msg, counts: &HashMap<String, usize>) -> MsgRow {
        let (shown, pgp_json) = self
            .mls_shown(conv_key, m)
            .unwrap_or_else(|| self.pgp_shown(m));
        let m = shown.as_ref().unwrap_or(m);
        let row = MsgRow {
            pgp_json,
            id: m.id.clone(),
            sender: m.sender.clone(),
            text: m.text.clone(),
            sent_at_ms: m.sent_at_ms,
            from_me: m.from_me,
            pending: m.pending,
            failed: m.failed,
            external_unlocked: !self.unlocked.is_empty()
                && self
                    .unlocked
                    .contains(&(conv_key.to_string(), m.id.clone())),
            cached: m.cached,
            convo_json: m.convo.json(counts.get(&m.id).copied().unwrap_or(0)),
            ..MsgRow::default()
        };
        actions::fill_row(row, m)
    }

    /// What the header of the second pane shows, as JSON for QML; `""` without a second pane.
    fn second_json(&self) -> String {
        self.second
            .as_ref()
            .map_or_else(String::new, |p| self.pane_value(p).to_string())
    }

    /// What the header of a pane or window shows.
    fn pane_value(&self, p: &Pane) -> Value {
        let slot = self.slot(&p.sel.account);
        let text = |f: fn(&Slot) -> String| slot.map_or_else(String::new, f);
        let process = self.process_pair(slot);
        let older = self.older_flags(&p.sel.key);
        json!({
            "key": p.sel.key, "accountId": p.sel.account, "convId": p.sel.id.0,
            "title": p.title,
            "accountName": text(|s| s.meta.label.clone()),
            "accountColor": text(|s| s.meta.color.clone()),
            "accountAbbr": text(|s| s.meta.abbr.clone()),
            "accountState": slot.map_or("", |s| s.state.name()),
            "level": slot.map_or("unknown", |s| self.level_of(s, &p.sel.id.0)),
            "capLinkPreviews": slot.is_some_and(|s| s.caps.link_previews),
            "processState": process.0, "processText": process.1,
            "hasOlder": older.0, "loadingOlder": older.1,
        })
    }

    pub fn traffic_rows(&self) -> Vec<TrafficRow> {
        self.traffic
            .newest_first()
            .map(|e| {
                let slot = self.slot(&e.account);
                TrafficRow {
                    seq: i64::try_from(e.seq).unwrap_or(i64::MAX),
                    time_ms: e.time_ms,
                    host: e.host.clone(),
                    feature: e.feature.clone(),
                    category: e.category.to_string(),
                    bytes_out: i64::try_from(e.bytes_out).unwrap_or(i64::MAX),
                    bytes_in: i64::try_from(e.bytes_in).unwrap_or(i64::MAX),
                    account_id: e.account.clone(),
                    account_label: slot.map_or_else(String::new, |s| s.meta.label.clone()),
                    account_color: slot.map_or_else(String::new, |s| s.meta.color.clone()),
                }
            })
            .collect()
    }

    pub fn set_sheet_account(&mut self, key: &str) {
        self.sheet_account = if self.slot(key).is_some() || key == APP_SHEET {
            key.to_string()
        } else {
            String::new()
        };
    }

    pub fn sheet_rows(&self) -> Vec<SheetRow> {
        if self.sheet_account == APP_SHEET {
            return self.app_sheet_rows();
        }
        let Some(slot) = self.slot(&self.sheet_account) else {
            return Vec::new();
        };
        let privacy = privacy_of(&slot.meta);
        slot.sheet
            .flows
            .iter()
            .map(|f| SheetRow {
                feature: f.feature.clone(),
                hosts: f.hosts.join(", "),
                categories: f
                    .categories
                    .iter()
                    .map(|c| super::traffic::category_name(*c))
                    .collect::<Vec<_>>()
                    .join(","),
                third_party: f.third_party,
                optional: f.optional,
                enabled: !f.optional
                    || match f.feature.as_str() {
                        feature::READ_RECEIPTS => privacy.read_receipts,
                        feature::TYPING => privacy.typing_indicator,
                        other => privacy.feature_enabled(other),
                    },
                // Off, Matrix still sends a private receipt and the read marker to the homeserver.
                note: if slot.sheet.backend == "matrix" && f.feature == feature::READ_RECEIPTS {
                    "sheet-note-matrix-read-receipts"
                } else {
                    ""
                },
            })
            .collect()
    }

    /// The JSON for the security details dialog.
    pub fn security_details(&self, account: &str, conversation: &str) -> String {
        let Some(slot) = self.slot(account) else {
            return "{}".into();
        };
        let info = if conversation.is_empty() {
            slot.security.as_ref()
        } else {
            slot.conv_security
                .get(conversation)
                .or(slot.security.as_ref())
        };
        let level = if conversation.is_empty() {
            slot.level()
        } else {
            self.level_of(slot, conversation)
        };
        let mut v = json!({
            "accountId": account,
            "convId": conversation,
            "level": level,
            "known": info.is_some() && slot.state != AccState::Blocked,
            "transport": Value::Null,
            "e2e": Value::Null,
            "policy": {
                "allowUnprotected": slot.meta.allow_unprotected,
                "requireQuantumSafe": self.require_quantum_safe,
            },
            "network": {
                "ownAuthorities": self.extra.net_authorities,
                "proxy": if self.extra.net_proxy.is_empty() { "off" } else { self.extra.net_proxy },
            },
        });
        if let Some(i) = info.filter(|_| slot.state != AccState::Blocked) {
            v["transport"] = json!({
                "secure": i.transport.secure,
                "tlsVersion": i.transport.tls_version,
                "keyExchange": i.transport.key_exchange,
                "postQuantum": i.transport.post_quantum,
                "host": i.transport.host,
            });
            v["e2e"] = json!({
                "enabled": i.end_to_end.enabled,
                "method": i.end_to_end.method,
                "postQuantum": i.end_to_end.post_quantum,
                "verification": match i.end_to_end.verification {
                    Verification::Unverified | Verification::Partial => "unverified",
                    Verification::Verified => "verified",
                    _ => "notApplicable",
                },
            });
        }
        // An active MLS session: end-to-end, whatever the service offers.
        if let Some(verified) = self
            .mls
            .as_ref()
            .and_then(|m| m.active(&conv_key(account, conversation)))
            .filter(|_| !conversation.is_empty() && slot.state != AccState::Blocked)
        {
            v["e2e"] = json!({
                "enabled": true,
                "method": "MLS (RFC 9420), experimental, not externally audited",
                "postQuantum": false,
                "verification": if verified { "verified" } else { "unverified" },
            });
        }
        v.to_string()
    }

    pub fn snapshot(&self) -> Snapshot {
        let selected = self.selected_slot();
        let first = self.slots.first();
        let caps = selected.map_or([false; 8], |s| caps_array(s.caps));
        let presence = selected
            .or(first)
            .map_or("unknown", |s| presence_name(s.presence));
        let connection = if self.slots.iter().any(|s| s.state == AccState::Connected) {
            "connected"
        } else if self.slots.iter().any(|s| s.state == AccState::Reconnecting) {
            "reconnecting"
        } else {
            "offline"
        };
        let backends: Vec<Value> = self
            .backends
            .iter()
            .map(|b| json!({"id": b.id, "needsServer": b.needs_server, "needsPassword": b.needs_password, "stepwise": b.stepwise, "experimental": b.experimental, "kinds": b.kinds}))
            .collect();
        let current_process = self.process_pair(selected);
        let current_older = self
            .selected
            .as_ref()
            .map_or((false, false), |sel| self.older_flags(&sel.key));
        let conv_level = self
            .selected
            .as_ref()
            .zip(selected)
            .map_or("unknown", |(sel, s)| self.level_of(s, &sel.id.0));
        Snapshot {
            signed_in: self.signed_in(),
            connection: connection.into(),
            busy: self.busy > 0,
            error_text: if self.error.is_empty() {
                String::new()
            } else {
                self.tr(self.error, None)
            },
            error_info: super::errinfo::info_json(self.error, self.error_ctx, &|k| {
                self.tr(k, None)
            }),
            first_start_done: self.ui.first_start_done,
            language: self.language.clone(),
            theme: self.theme.clone(),
            accent: self.accent.clone(),
            revision: self.revision,
            sign_in_state: self.sign_in_state.into(),
            sign_in_url: self.sign_in_url.clone(),
            sign_in_code: self.sign_in_code.clone(),
            sign_in_backend: self.sign_in_backend.clone(),
            sign_in_step: self.sign_in_step.into(),
            sign_in_info: self.sign_in_info.clone(),
            verify_json: self.verify_json(),
            members_json: self.members_json(),
            key_backup_json: self.kb_json(),
            spaces_json: self.spaces_json(),
            sso_json: self.sso_json(),
            last_added_account: self.last_added.clone(),
            backends_json: Value::Array(backends).to_string(),
            current_area: self.current_area.clone(),
            all_unread: self.unread_total(),
            current_key: self
                .selected
                .as_ref()
                .map_or_else(String::new, |s| s.key.clone()),
            current_account_id: self
                .selected
                .as_ref()
                .map_or_else(String::new, |s| s.account.clone()),
            current_conv_id: self
                .selected
                .as_ref()
                .map_or_else(String::new, |s| s.id.0.clone()),
            current_title: self.title.clone(),
            current_account_name: selected.map_or_else(String::new, |s| s.meta.label.clone()),
            current_account_color: selected.map_or_else(String::new, |s| s.meta.color.clone()),
            current_account_abbr: selected.map_or_else(String::new, |s| s.meta.abbr.clone()),
            current_account_state: selected.map_or("", |s| s.state.name()).into(),
            current_level: conv_level.into(),
            current_caps: caps,
            presence: presence.into(),
            require_quantum_safe: self.require_quantum_safe,
            load_external_on_click: self.load_external_on_click,
            notification_hide_content: self.notification_hide_content,
            calls_hide_ip: self.calls_hide_ip,
            data_sheet_account: self.sheet_account.clone(),
            backup_json: self.extra.backup_json.clone(),
            placeholders_json: self.placeholders_json(),
            check_updates: self.extra.check_updates,
            plugins_enabled: self.extra.plugins_enabled,
            plugins_json: self.extra.plugins_json.clone(),
            policy_json: self.extra.policy_json.clone(),
            support_json: self.extra.support_json.clone(),
            net_json: self.extra.net_json.clone(),
            update_version: self
                .update_notice()
                .map_or_else(String::new, |a| a.version.clone()),
            update_url: self
                .update_notice()
                .map_or_else(String::new, |a| a.url.clone()),
            font_scale: i32::from(self.ui.font_scale),
            compact: self.ui.compact,
            show_abbr: self.ui.show_abbr,
            format_bar: self.ui.format_bar,
            split: self.ui.split,
            split_ratio: i32::from(self.ui.split_ratio),
            send_mode: self.ui.send_mode.clone(),
            reduced_motion: self.ui.reduced_motion.clone(),
            motion_reduced: self.ui.motion_reduced(),
            second: self.second_json(),
            focused_pane: i32::from(self.focus),
            search_json: self.cache_ui.search_json.clone(),
            conversations_more: self.conversations_more(),
            conv_search_json: self.conv_search_json(),
            cache_json: self.cache_ui.cache_json.clone(),
            jump_message: self.cache_ui.jump.clone(),
            current_process_state: current_process.0,
            current_process_text: current_process.1,
            current_has_older: current_older.0,
            current_loading_older: current_older.1,
        }
    }
}

/// Adds a message to a shown history: replaces the one with the same id, or our own
/// unconfirmed one it echoes, else appends.
fn upsert(list: &mut Vec<Msg>, new: Msg) {
    let pos = list.iter().position(|m| m.id == new.id).or_else(|| {
        new.from_me
            .then(|| {
                list.iter()
                    .position(|m| m.is_local() && !m.failed && m.text == new.text)
            })
            .flatten()
    });
    match pos {
        Some(i) => list[i] = new,
        None => list.push(new),
    }
}

/// The loaded history with what arrived or was sent while loading. The
/// loaded window is the newest part of the history: what is held and older
/// than its first message stays in front of it, what arrived or was sent
/// meanwhile (and is not in the window) goes behind it.
fn merge_history(current: Vec<Msg>, loaded: &[Message]) -> Vec<Msg> {
    let window: HashSet<&str> = loaded.iter().map(|m| m.id.0.as_str()).collect();
    let echoed_texts: HashSet<&str> = loaded
        .iter()
        .filter(|m| m.from_me)
        .map(|m| m.text.as_str())
        .collect();
    // A send that failed here may still be in the service's history, as failed.
    let failed_texts: HashSet<&str> = loaded
        .iter()
        .filter(|m| m.from_me && m.failed)
        .map(|m| m.text.as_str())
        .collect();
    // The held messages before the first one the window knows are older than the window.
    let first_known = current.iter().position(|m| window.contains(m.id.as_str()));
    let mut merged: Vec<Msg> = Vec::with_capacity(current.len().max(loaded.len()));
    let mut newer = Vec::new();
    for (i, m) in current.into_iter().enumerate() {
        let texts = if m.failed {
            &failed_texts
        } else {
            &echoed_texts
        };
        let echoed = m.is_local() && !m.pending && texts.contains(m.text.as_str());
        if window.contains(m.id.as_str()) || echoed {
            continue;
        }
        // The service answered: what was shown from the cache is current again.
        let m = Msg { cached: false, ..m };
        match first_known {
            Some(p) if i < p => merged.push(m),
            _ => newer.push(m),
        }
    }
    merged.extend(loaded.iter().map(Msg::from_message));
    for m in newer {
        // A message of the cache that the window does not hold goes where its time says.
        offline::insert_by_time(&mut merged, m);
    }
    merged
}

fn privacy_of(meta: &AccountMeta) -> PrivacySettings {
    PrivacySettings {
        read_receipts: meta.read_receipts,
        typing_indicator: meta.typing_indicator,
        disabled_features: meta.disabled_features.clone(),
    }
}

fn caps_array(c: Capabilities) -> [bool; 8] {
    [
        c.calendar,
        c.calls,
        c.reactions,
        c.attachments,
        c.read_receipts,
        c.typing_indicator,
        c.presence,
        c.link_previews,
    ]
}

fn account_kind_name(k: AccountKind) -> &'static str {
    match k {
        AccountKind::Work => "work",
        _ => "personal",
    }
}

fn conversation_kind_name(k: ConversationKind) -> &'static str {
    match k {
        ConversationKind::Group => "group",
        ConversationKind::Channel => "channel",
        ConversationKind::Notes => "notes",
        _ => "direct",
    }
}
