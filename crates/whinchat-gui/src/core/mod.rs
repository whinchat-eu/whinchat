//! The Qt-free core: application state and the work with the backends.
//!
//! The bridge calls [`Core::dispatch`] for user actions and reads a
//! [`Snapshot`] and the rows of the list models whenever the `on_change`
//! callback fires. Nothing in here depends on Qt; everything is
//! unit-testable.

mod ai;
mod alarm;
mod applock;
pub use ai::{AiCommand, AiConfig, AiView, SecretStore};
mod agefile;
pub use agefile::{Passphrase, strength as passphrase_strength};
mod attach;
mod backup;
pub mod cache;
mod calendar;
pub mod calls;
pub use calls::{CallCommand, CallsView};
mod callframe;
mod callprefs;
mod callsjson;
mod comfort;
pub mod devices;
pub use calendar::edit::{Draft as CalendarDraft, EditOp as CalendarEditOp};
pub mod contacts;
pub mod convo;
pub use convo::{ConvoCommand, ConvoView};
pub mod crashreport;
pub mod decode;
pub mod demo;
#[cfg(target_os = "linux")]
pub mod desktop;
mod errinfo;
mod focus;
mod fsutil;
mod hub;
mod i18n;
pub mod linkpreview;
pub mod markdown;
pub mod media;
pub mod mention;
pub mod mls;
pub mod netconf;
pub mod netwatch;
pub mod notify;
pub mod options;
pub mod perfmark;
pub mod pgp;
pub mod plugins;
pub mod policy;
mod privlock;
pub mod qrscan;
pub use privlock::{KeyRotator, LockEvent, LockHook, PrivacyCommand, PrivacyView};
mod privprefs;
pub mod process;
pub mod profilecheck;
pub mod quick;
mod richsend;
pub mod rows;
mod rules;
mod sched;
mod schedvault;
pub mod support;
pub use themes::builtin as builtin_theme;
mod settings;
mod shred;
#[cfg(target_os = "linux")]
pub mod sni;
mod sso;
mod state;
pub use state::file_key;
pub mod manual;
mod statussync;
mod store;
mod suggest;
pub mod synth;
#[cfg(test)]
mod tests;
mod themes;
mod tracker;
mod traffic;
pub mod tray;
mod trayicon;
pub mod ui;
pub mod update;
pub mod update_parse;
mod vault;
pub mod voice;
pub mod whatsnew;
mod winprefs;
mod wipe;

use std::path::PathBuf;
use std::sync::Arc;

pub use hub::Core;
pub use store::StoreData;
use whinchat_protocol::{AccountKind, BackendFactory};

/// A password on its way to a backend: printed as nothing, never cloned into
/// the state, dropped (and overwritten) after the one call that needs it.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(pub String);

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password")
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        // Best effort: the text is cleared before its memory is freed.
        // shortcut: no zeroize crate; a copy made by the allocator on growth is not reached.
        self.0.clear();
        self.0.shrink_to_fit();
    }
}

/// A user action. Never blocks; the work runs on the tokio runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// The proxy of the network settings (`mode`: `system`, `direct`, `manual`).
    SetProxy {
        mode: String,
        url: String,
        user: String,
        password: Password,
        no_proxy: String,
    },
    /// Adds the certificates of a PEM file as trusted authorities (besides the system's).
    AddCaFile(String),
    /// Removes an added authority by its fingerprint.
    RemoveCa(String),
    /// Writes the support bundle (no content, no secrets) into `folder`; server host
    /// names only with `include_hosts`.
    WriteSupportBundle {
        folder: String,
        include_hosts: bool,
    },
    BeginSignIn {
        backend: String,
        kind: AccountKind,
        browser: bool,
        /// Server address for backends that need one; `""` for none.
        server: String,
    },
    /// Sign-in with a user name and a password (`needs_password` backends).
    BeginPasswordSignIn {
        backend: String,
        server: String,
        user: String,
        password: Password,
    },
    CompleteSignIn(Option<String>),
    /// Starts the sign-in of a backend that asks for one input after the
    /// other (`stepwise` backends: Telegram).
    BeginStepwiseSignIn {
        backend: String,
    },
    /// The input of the current step (a phone number, a code, a password).
    ContinueSignIn(Password),
    CancelSignIn,
    /// Device verification of an account (emoji comparison): asks the
    /// account's other devices, answers a request, says whether the emoji
    /// match, ends it, or closes the finished dialog.
    StartVerification(String),
    AcceptVerification(String),
    ConfirmVerification(String, bool),
    CancelVerification(String),
    CloseVerification,
    SignOut(String),
    RenameAccount(String, String),
    SetAccountColor(String, String),
    SetAccountAbbr(String, String),
    SetAccountArea(String, String),
    SetAllowUnprotected(String, bool),
    /// Calls of the account accept peers in a private network.
    SetCallsPrivatePeers(String, bool),
    SetReadReceipts(String, bool),
    SetTypingIndicator(String, bool),
    /// `account` `""` is every account; `name` `None` hands the status back
    /// to the service (`auto`).
    SetPresence {
        account: String,
        name: Option<String>,
    },
    /// Status sync: share the presence set on this account with the accounts
    /// that follow (default off).
    SetSyncOut(String, bool),
    /// Status sync: follow the presence set on accounts that share (default off).
    SetSyncIn(String, bool),
    RenameArea(String, String),
    DeleteArea(String),
    SelectArea(String),
    Select {
        account: String,
        conversation: String,
    },
    /// A message for the conversation the draft was written in; refused when
    /// that is not the selected one any more.
    Send {
        account: String,
        conversation: String,
        text: String,
    },
    UnlockExternal {
        account: String,
        conversation: String,
        message: String,
    },
    LoadDataSheet(String),
    SetFeatureEnabled {
        account: String,
        feature: String,
        enabled: bool,
    },
    ClearTraffic,
    DeleteAllLocalData,
    SetRequireQuantumSafe(bool),
    SetLoadExternalOnClick(bool),
    SetNotificationHideContent(bool),
    /// "Hide my IP address" in calls: only relayed routes.
    SetCallsHideIp(bool),
    SetLanguage(String),
    SetTheme(String),
    /// `#rrggbb`, or empty for the theme's own accent.
    SetAccent(String),
    /// One display or input choice by name and value, see [`ui::Ui::set`].
    SetUi(String, String),
    /// A conversation in the second pane of the split view; an empty `conversation` closes it.
    SelectSecond {
        account: String,
        conversation: String,
    },
    /// The pane the person works in: 0 first, 1 second. Only its conversation counts as read.
    FocusPane(u8),
    ClearError,
    /// Settings export: writes the file at this absolute path.
    ExportSettings(String),
    /// Settings import, step 1: reads the file and shows what would change.
    PreviewImport(String),
    /// Settings import, step 2: applies what the preview showed.
    ApplyImport,
    /// Drops the preview; nothing changes.
    CancelImport,
    /// Takes the last import back.
    UndoImport,
    /// Settings export as an encrypted age file (passphrase mode): writes the file at this
    /// absolute path.
    ExportSettingsEncrypted {
        path: String,
        passphrase: Passphrase,
    },
    /// Settings import, step 1b: the passphrase of the encrypted file the preview asked for, and
    /// whether the person allowed the memory its key needs (asked only above 256 MiB).
    ImportPassphrase(Passphrase, bool),
    /// Switches one section of the preview (`settings`, `areas`, `accounts`) on or off.
    ImportSection {
        name: String,
        on: bool,
    },
    /// The next sign-in of this backend fills the placeholder (an imported
    /// account) instead of making a new entry.
    SignInAs(String),
    /// Removes a placeholder of an imported account.
    RemovePlaceholder(String),
    /// The opt-in of the update check (default off).
    SetCheckUpdates(bool),
    /// Hides the notice of the shown version.
    DismissUpdate,
    /// The master switch of the EXPERIMENTAL plugins (default off).
    SetPluginsEnabled(bool),
    /// Switches one plugin of the plugin folder on or off.
    SetPluginEnabled {
        name: String,
        on: bool,
    },
    /// The person agreed to a permission after the dialog showed these hosts (comma separated).
    GrantPlugin {
        name: String,
        permission: String,
        hosts: String,
    },
    /// Takes a granted permission back.
    RevokePlugin {
        name: String,
        permission: String,
    },
    /// Runs the mock search of a mock plugin through the sandbox and the broker.
    TestPlugin(String),
    /// Forgets the failures of a plugin and tries again.
    RetryPlugin(String),
    /// Reads the plugin folder again.
    RescanPlugins,
    /// The retention of one account's message cache: `off`, `7d`, `30d`, `1y`, `forever`.
    SetCacheRetention(String, String),
    /// Deletes the cache of one account.
    ClearCache(String),
    /// Deletes the caches of all accounts.
    ClearAllCaches,
    /// Gives the cache and the drafts new encryption keys (re-encrypts them).
    RotateKeys,
    /// Asks for that at the next start (the panic lock sets it when it cannot rotate now).
    #[allow(dead_code)] // sent by the panic lock
    RotateKeysOnNextStart,
    /// Reads the cache numbers again (the settings page was opened).
    RefreshCache,
    /// The global search; `filters` is JSON, see `docs/gui-contract.md`.
    Search {
        query: String,
        filters: String,
    },
    ClearSearch,
    /// Opens a conversation at one message (from a search hit).
    OpenMessage {
        account: String,
        conversation: String,
        message: String,
    },
    /// The interface scrolled to the message of `jump_message`.
    ClearJump,
    /// Notification settings, the pause, and what the notifications need from the window.
    Notify(NotifyCommand),
    /// Message actions, files and drafts, see [`MessageCommand`].
    Message(MessageCommand),
    /// The image viewer, voice messages, see [`media::MediaCommand`].
    Media(media::MediaCommand),
    /// Verification of people, the people of a conversation and the key
    /// backup, see [`KeyCommand`].
    Keys(KeyCommand),
    /// Single sign-on in the browser, see [`SsoCommand`].
    Sso(SsoCommand),
    /// Matrix spaces, see [`SpaceCommand`].
    Spaces(SpaceCommand),
    /// The calendar view and the mirroring settings, see [`CalendarCommand`].
    Calendar(CalendarCommand),
    /// The contact book, see [`ContactsCommand`].
    Contacts(ContactsCommand),
    /// Focus profiles and alarm mode, see [`FocusCommand`].
    Focus(FocusCommand),
    /// Reply later, bookmarks, text snippets and the command palette, see [`QuickCommand`].
    Quick(QuickCommand),
    /// The panic lock, its passphrase and the tracker remover, see [`PrivacyCommand`].
    Privacy(PrivacyCommand),
    /// Scheduled messages, see [`SchedCommand`].
    Sched(SchedCommand),
    /// The rules that filter incoming messages, see [`RulesCommand`].
    Rules(RulesCommand),
    /// The local translation and summary (off by default), see [`AiCommand`].
    Ai(AiCommand),
    /// Starts the host process of an account again (after it failed).
    RestartProcess(String),
    /// The conversation list was scrolled to its end: the next page of every account that has one.
    LoadMoreConversations,
    /// Asks the services of the accounts that can search titles for `query` (the loaded lists
    /// answer with every `Search` already).
    SearchConversationsOnServer(String),
    /// The upward scroll reached the top of the conversation: loads older messages.
    LoadOlder {
        account: String,
        conversation: String,
    },
    /// Recent emoji, mute for a time and mark as unread, see [`ComfortCommand`].
    Comfort(ComfortCommand),
    /// Chats in windows of their own, see [`WindowCommand`].
    Window(WindowCommand),
    /// The "@ me" list, pinned messages, threads and polls, see [`ConvoCommand`].
    Convo(ConvoCommand),
    /// Voice and video calls, see [`CallCommand`].
    Call(CallCommand),
}

/// A user action of the comfort features (see `core::comfort`, `docs/comfort.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComfortCommand {
    /// Mutes a conversation: `how` is `1h`, `8h`, `1d`, `1w`, `forever` or `off`.
    Mute {
        account: String,
        conversation: String,
        how: String,
    },
    /// Takes every mute of this computer back (and tells the services that were told).
    ClearMutes,
    /// Marks a conversation as unread, or as read again.
    MarkUnread {
        account: String,
        conversation: String,
        unread: bool,
    },
    /// Marks every conversation with unread messages or the mark as read: those of the space
    /// `space` of `account`, else of `account`, else of the area `area` (`""`: all areas).
    MarkAllRead {
        account: String,
        area: String,
        space: String,
    },
    /// An emoji was picked: it goes to the front of the recent ones.
    EmojiUsed(String),
}

/// What the `Comfort` singleton shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComfortView {
    /// The recent emoji, newest first: a JSON array of strings.
    pub recent_emoji_json: String,
    /// The mutes of this computer: `[{"key","account","conversation","title","accountName",
    /// "untilMs" (0: until turned off),"service" (the account's service takes mutes too)}]`.
    pub mutes_json: String,
}

/// A user action on the detached chat windows (docs/windows.md).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowCommand {
    /// Opens the conversation in a window; one that has a window comes to the front.
    Open {
        account: String,
        conversation: String,
    },
    /// The person closed the window (not while the program ends).
    Close(u32),
    /// The window became the one worked in (`on`) or lost that.
    Focus { id: u32, on: bool },
    /// The window was moved or resized (device independent pixels).
    Geometry {
        id: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    },
    /// The program ends: windows that close from now on stay in the list of what to restore.
    BeginQuit,
}

/// What the `Windows` singleton shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowsView {
    /// `{"max","restore","windows":[...],"raise":{"id","n"},"focused"}`, see the contract.
    pub state_json: String,
    /// The ids of the windows, as a JSON array; changes only when a window comes or goes.
    pub ids_json: String,
    /// The window worked in, 0 for none.
    pub focused: i32,
}

/// A user action on the keys of end-to-end encryption: verifying people, the
/// people of a conversation, the key backup. Ids are the ones the models hand out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyCommand {
    /// Asks another person (their account id) to verify the keys.
    StartPersonVerification {
        account: String,
        person: String,
    },
    LoadMembers {
        account: String,
        conversation: String,
    },
    CloseMembers,
    /// Reads where the key backup of the account stands.
    RefreshBackup(String),
    /// Sets up the key backup (the person asked for it); the recovery key
    /// waits for `Core::take_recovery_key`.
    EnableBackup(String),
    /// Restores from the backup with the recovery key the person typed.
    RestoreBackup {
        account: String,
        key: Password,
    },
    CloseBackup,
}

/// A user action on single sign-on in the browser (Matrix).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SsoCommand {
    /// Asks the server what it offers to sign in with.
    Discover { backend: String, server: String },
    /// Signs in through the browser; `provider` `""` lets the server choose.
    Begin {
        backend: String,
        server: String,
        provider: String,
    },
}

/// A user action on spaces. Ids are the ones `spacesJson` hands out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpaceCommand {
    /// Filters the conversation list by a space; `space` `""` shows everything.
    Select {
        account: String,
        space: String,
    },
    /// Reads the rooms of a space from the server (the list of the ones not joined).
    LoadRooms {
        account: String,
        space: String,
    },
    CloseRooms,
    /// Joins a room (or accepts an invitation) of a space.
    Join {
        account: String,
        room: String,
    },
}

/// A user action on messages, files and drafts. Ids are the ones the models hand out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageCommand {
    /// A message with a quote and mentions. `picked_json` is the composer's list of
    /// people (`[{"label","id"}]`), turned into ranges when the message goes out.
    Send {
        account: String,
        conversation: String,
        text: String,
        reply_to: String,
        picked_json: String,
    },
    Edit {
        account: String,
        conversation: String,
        message: String,
        text: String,
        picked_json: String,
    },
    Delete {
        account: String,
        conversation: String,
        message: String,
    },
    React {
        account: String,
        conversation: String,
        message: String,
        emoji: String,
        add: bool,
    },
    SearchPeople {
        account: String,
        query: String,
    },
    ClearPeople,
    /// Sends the file at `path` (a path or a `file://` address from a file chooser).
    SendFile {
        account: String,
        conversation: String,
        path: String,
    },
    /// Saves an attachment to `target` (a path or a `file://` address); only on this call.
    Download {
        account: String,
        conversation: String,
        message: String,
        attachment: String,
        target: String,
    },
    /// The preview of an image attachment.
    Thumbnail {
        account: String,
        conversation: String,
        message: String,
        attachment: String,
    },
    CancelTransfer(u64),
    DismissTransfer(u64),
    SaveDraft {
        account: String,
        conversation: String,
        text: String,
        picked_json: String,
        reply_to: String,
    },
    /// Writes the drafts now (the program ends).
    FlushDrafts,
}

/// A user action of the quick-access features (see `core::quick`, `docs/quick-access.md`).
/// An empty `message` means the conversation itself. Everything stays on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickCommand {
    /// Marks a conversation "reply later". `when` is `10m`, `1h`, `3h`, `evening`, `tomorrow`,
    /// `custom` (then `at_ms`) or `none` (a mark without a reminder).
    LaterSet {
        account: String,
        conversation: String,
        message: String,
        when: String,
        at_ms: i64,
    },
    /// Moves the reminder of a mark (`when` as above, not `none`).
    LaterSnooze {
        account: String,
        conversation: String,
        when: String,
        at_ms: i64,
    },
    /// The mark goes: done.
    LaterDone {
        account: String,
        conversation: String,
    },
    /// Bookmarks a message (or the conversation). The text and the sender are kept only
    /// with `keep_copy`.
    BookmarkSave {
        account: String,
        conversation: String,
        message: String,
        note: String,
        tag: String,
        keep_copy: bool,
        text: String,
        sender: String,
        sent_ms: i64,
    },
    BookmarkUpdate {
        id: String,
        note: String,
        tag: String,
    },
    /// Drops the kept copy of a bookmark, the reference stays.
    BookmarkDropCopy(String),
    BookmarkRemove(String),
    /// Saves a snippet; an empty `id` adds one, an empty `abbr` is none.
    SnippetSave {
        id: String,
        name: String,
        abbr: String,
        text: String,
    },
    SnippetRemove(String),
    /// Reads snippets from the file the person chose (a path or a `file://` address).
    SnippetImport(String),
    /// Writes all snippets to the file the person chose.
    SnippetExport(String),
    /// Runs a command of the palette by its id.
    RunCommand(String),
    /// The person has read the last result.
    DismissResult,
}

/// What the `Quick` singleton shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuickView {
    /// `stored`, `memory`, `unreadable` or `rolled-back`: how the lists are kept.
    pub status: String,
    /// Grows whenever a list changed (bindings that call the lookup functions use it).
    pub revision: i32,
    /// `[{key, accountId, convId, message, title, accountName, accountColor, accountAbbr,
    /// dueMs, due, createdMs, gone}]`, in the order of the view.
    pub later_json: String,
    /// `{conversationKey: "due" | "set"}` for the markers in the conversation list.
    pub marks_json: String,
    /// How many marks are due.
    pub due_count: i32,
    /// `[{id, name, text}]`, by name.
    pub snippets_json: String,
    /// The tags of the bookmarks.
    pub tags_json: String,
    pub bookmark_count: i32,
    /// `{n, action, arg}`: the last command that is for the interface; `n` grows.
    pub ui_action_json: String,
    /// `{n, kind, ...}`: the result of the last import or export, or a refusal; `""` for none.
    pub result_json: String,
}

/// A user action of the calendar (see `core::calendar`). Accounts are the ids of
/// `AccountsModel`. Every kind of mirroring is off until the person switches it on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalendarCommand {
    /// The view shows this period (milliseconds since the epoch, UTC); the events
    /// are fetched when they are not at hand.
    SetRange { start_ms: i64, end_ms: i64 },
    /// Fetches the events again; `force` also skips the time to live.
    Refresh { force: bool },
    /// Mirror the events of `source` as "Busy" blocks into `target` on request.
    /// Switching it off switches real time off too.
    SetBusyBlock {
        source: String,
        target: String,
        on: bool,
    },
    /// Keep the blocks in step by itself. Switching it on needs `confirmed`
    /// (the person saw the warning) and the mirroring being on.
    SetRealtime {
        source: String,
        target: String,
        on: bool,
        confirmed: bool,
    },
    /// Works out what mirroring would do, without writing anything.
    DryRun { source: String, target: String },
    /// Mirrors now (needs the mirroring to be on for the pair).
    MirrorNow { source: String, target: String },
    /// Allows or forbids creating, changing and deleting appointments of `account`
    /// from the calendar view. Off by default, never exported.
    SetEditAllowed { account: String, on: bool },
    /// Asks to create (`event` empty), change or delete an appointment of
    /// `account` (`event` is the id the agenda JSON gave). This only makes a
    /// proposal, which `CalendarView::edit_json` shows; nothing is written until
    /// [`CalendarCommand::ConfirmEdit`] brings back its token.
    ProposeEdit {
        op: CalendarEditOp,
        account: String,
        event: String,
        draft: CalendarDraft,
    },
    /// The person confirmed the waiting proposal; `token` is the one it carries.
    ConfirmEdit { token: String },
    /// Drops the waiting proposal.
    CancelEdit,
    /// The person has read the result of the last write.
    DismissEditResult,
}

/// A user action on the contact book (see `core::contacts`). `a`, `b` and `id` are the ids of
/// the entries `ContactsView::json` lists. Nothing is merged unless one of these is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContactsCommand {
    Merge {
        a: String,
        b: String,
    },
    /// Takes the identity at `part` out of a contact, with its own name and notes.
    Unmerge {
        id: String,
        part: usize,
    },
    /// Gives every identity of a contact back.
    SplitAll(String),
    /// Makes a lone identity a contact of the book.
    Keep(String),
    Rename {
        id: String,
        name: String,
    },
    SetNotes {
        id: String,
        notes: String,
    },
    SetAvatar {
        id: String,
        avatar: String,
    },
    /// "Not the same person": the pair is not suggested again.
    Dismiss {
        a: String,
        b: String,
    },
    ClearDismissed,
}

/// What the `Contacts` singleton shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContactsView {
    /// `{"status","dismissed","entries","suggestions"}`, see `docs/gui-contract.md`.
    pub json: String,
    /// `stored`, `memory` or `unreadable`: how the book is kept.
    pub status: String,
}

/// A user action on the focus profiles and the alarm mode (see `core::focus`, `core::alarm`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusCommand {
    /// Starts a profile; `minutes` 0 uses the end the profile has. Ends the one that is on first
    /// without putting the presences back in between.
    Start {
        id: String,
        minutes: u32,
    },
    /// Ends the profile that is on and puts the presences back.
    End,
    /// Sets one presence on the chosen accounts until a time (`30m`, `1h`, `2h`, `4h` or
    /// `tomorrow`, 08:00 local time), then puts back what was there. Replaces the profile
    /// that is on; accounts that cannot show it are skipped.
    Share {
        presence: String,
        accounts: Vec<String>,
        until: String,
    },
    /// Saves a profile (JSON); an empty or unknown `id` makes a new one.
    Save(String),
    Delete(String),
    SetAlarmEnabled(bool),
    SetAlarmSound(bool),
    SetAlarmContact {
        id: String,
        on: bool,
    },
    SetAlarmSender {
        account: String,
        person: String,
        name: String,
        on: bool,
    },
    AddKeyword {
        text: String,
        whole_word: bool,
    },
    RemoveKeyword(usize),
    /// Shows a test notification the way an alarm looks.
    TestAlarm,
}

/// What the `Focus` singleton shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FocusView {
    /// `[{"id","name","presence","accounts",...}]`, see `docs/gui-contract.md`.
    pub profiles_json: String,
    /// `null` or `{"id","name","startedMs","endMs","bySchedule","ending","policy","presence",
    /// "shared","results"}`.
    pub active_json: String,
    /// Whether each account can show a shared status: `[{"account","name","state"}]` with the
    /// state `ok` or `skipped-capability|blocked|privacy`.
    pub peers_json: String,
    /// The alarm settings, as in `gui.json`.
    pub alarm_json: String,
    pub active_id: String,
    pub active_name: String,
    pub end_ms: i64,
}

/// What the person decides about a message whose time passed (or whose send is uncertain).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissedChoice {
    /// Send it now.
    SendNow,
    /// Send it at this moment instead (milliseconds since the epoch).
    Reschedule(i64),
    /// Throw it away.
    Discard,
}

/// A user action on scheduled messages (see `core::sched`). Ids are the ones `SchedView` gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchedCommand {
    /// Keeps a message for later. `files` are paths or `file://` addresses; they are copied
    /// into the sealed store. `token` comes back in `SchedView::result_json`.
    Add {
        token: String,
        account: String,
        conversation: String,
        text: String,
        picked_json: String,
        reply_to: String,
        files: Vec<String>,
        due_ms: i64,
    },
    /// Another time (milliseconds since the epoch).
    SetTime { id: String, due_ms: i64 },
    /// Another text (only while nothing of the item went out).
    SetText { id: String, text: String },
    /// Send now.
    SendNow { id: String },
    /// Delete the item and its files.
    Cancel { id: String },
    /// The answer to the question about a missed time or an uncertain send.
    Resolve { id: String, choice: MissedChoice },
    /// The interface has read the result of the last `Add`.
    ClearResult,
}

/// What the `Scheduler` singleton shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SchedView {
    /// `[{"id","account","accountLabel","accountColor","conversation","title","text","dueMs",
    /// "createdMs","phase","reason","progress","parts","replyTo","files":[{"name","size"}],
    /// "editable"}]`; `phase` is `waiting`, `due`, `sending`, `missed`, `uncertain`, `failed`
    /// or `cannot`.
    pub items_json: String,
    /// The items that wait for a decision (`missed`, `uncertain`), same shape.
    pub missed_json: String,
    /// `{"<account>|<conversation>": {"count","nextMs"}}`.
    pub by_conv_json: String,
    /// `stored`, `memory`, `unreadable` or `rolledback`: how the items are kept.
    pub status: String,
    /// `{"token","ok","id"}` or `{"token","ok":false,"error"}` of the last `Add`; `""` for none.
    pub result_json: String,
}

/// A user action on the rules (see `core::rules`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulesCommand {
    /// Adds a rule or replaces the one with the same `id` (one rule as JSON, see
    /// `docs/scheduling-rules.md`).
    Save {
        rule_json: String,
    },
    Delete {
        id: String,
    },
    /// One place up or down.
    Move {
        id: String,
        up: bool,
    },
    SetEnabled {
        id: String,
        on: bool,
    },
    /// Which of the recent messages the rule would catch; the answer is `RulesView::test_json`.
    Test {
        rule_json: String,
    },
    /// Writes the rules to this file (a path or a `file://` address).
    Export {
        path: String,
    },
    /// Reads rules from this file; `replace` drops the present ones first.
    Import {
        path: String,
        replace: bool,
    },
    /// Forgets what rules did to conversations (area, order, mute).
    ClearRoutes,
    /// The interface has read the last answer.
    ClearStatus,
}

/// What the `Rules` singleton shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RulesView {
    /// `[{"id","name","enabled","match","conditions":[...],"actions":[...],"stop"}]`.
    pub rules_json: String,
    /// `{"op","ok","count","warnings"}` or `{"op","ok":false,"error","rule"}` of the last action.
    pub status_json: String,
    /// `{"ok","checked","matches":[{"account","sender","title","text"}]}` or an error.
    pub test_json: String,
    /// How many conversations a rule changed.
    pub route_count: u32,
    /// The rules file did not read and was moved aside (`rules.json.rejected`).
    pub rejected: bool,
}

/// What the `Calendar` singleton shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CalendarView {
    /// At least one account offers a calendar (or says what permission it lacks).
    pub available: bool,
    /// The events are being fetched.
    pub loading: bool,
    /// `{"startMs","endMs","accounts","events","conflicts"}`; `""` before the first fetch.
    pub agenda_json: String,
    /// `[{"source","target","busyBlock","realtime",...}]`, see `docs/gui-contract.md`.
    pub pairs_json: String,
    /// `{"accounts":{key:{allowed,canWrite,scope}},"pending":null|{...},"result":null|{...}}`,
    /// see `docs/gui-contract.md`.
    pub edit_json: String,
}

/// What the `Messaging` singleton shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessagingView {
    /// What each account's backend offers, `{accountId: {...}}`.
    pub caps_json: String,
    /// `[{"id","direction","name","total","done","state","error",...}]`.
    pub transfers_json: String,
    /// Grows whenever a preview arrived.
    pub thumbs_revision: i32,
    /// `[{"id","name","detail"}]` found for `people_query`.
    pub people_json: String,
    pub people_query: String,
    /// `stored`, `memory`, `unreadable` or `rolledback`: how the drafts are kept.
    pub drafts_status: String,
    /// The conversations with a draft, `{"account|conv":true}` (no texts); `{}` while locked.
    pub draft_keys_json: String,
}

/// A user action of the notifications (see `core::notify`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotifyCommand {
    /// Notifications of an area on or off; `area` `""` is "All".
    SetEnabled { area: String, on: bool },
    /// The notifications of an area say that a message came, not what it says.
    SetHideContent { area: String, on: bool },
    /// The do-not-disturb rules of an area, a JSON array
    /// `[{"days":[1..7],"start":"22:00","end":"07:00"}]`.
    SetSchedule { area: String, rules_json: String },
    /// Closing the window leaves the program in the tray.
    SetCloseToTray(bool),
    /// An area was deleted: its settings go too.
    ForgetArea(String),
    /// `30m`, `1h`, `tomorrow` or `off`.
    Pause(String),
    /// The window is shown and in use (or not).
    WindowActive(bool),
    /// The person clicked a notification (or the tray): show the window and open the conversation.
    Open {
        account: String,
        conversation: String,
    },
    /// Show the window, without selecting anything (tray: Open).
    Show,
}

/// What the `Notifications` singleton shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotifyView {
    /// The saved settings, as in `gui.json`.
    pub prefs_json: String,
    /// The end of a manual pause in ms since the epoch, 0 for none.
    pub paused_until_ms: i64,
    pub close_to_tray: bool,
    /// Unread messages of all accounts.
    pub unread: u32,
    /// A tray host shows the icon: closing the window may leave the program running.
    pub tray_available: bool,
    /// Closing the window leaves the program running: the person chose it and a tray host
    /// shows the icon. Without the second, closing quits.
    pub keep_in_tray: bool,
    /// Grows whenever the window is to be shown.
    pub show_request: i32,
    /// Grows whenever the program is to quit (the tray menu).
    pub quit_request: i32,
    /// What a recording sink got (demo): `[{"title","body"}]`; `""` for a real sink.
    pub recorded_json: String,
}

/// A backend the person can add an account of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendInfo {
    pub id: String,
    /// `beginSignIn` needs a server address.
    pub needs_server: bool,
    /// `beginPasswordSignIn` is how an account is added: a server address,
    /// a user name and a password instead of `beginSignIn`.
    pub needs_password: bool,
    /// The account kinds to choose from; empty for no choice.
    pub kinds: Vec<&'static str>,
    /// `beginStepwiseSignIn` is how an account is added: one input after the
    /// other (phone number, code, password).
    pub stepwise: bool,
    /// Offered with a warning: not yet tried against the real service.
    pub experimental: bool,
}

impl BackendInfo {
    /// What the interface knows about a backend by its id.
    pub fn of(id: &str) -> Self {
        let (needs_server, needs_password, kinds) = match id {
            "talk" => (true, false, vec![]),
            "matrix" | "teamserver" => (true, true, vec![]),
            "telegram" => (false, false, vec![]),
            _ => (false, false, vec!["work", "personal"]),
        };
        Self {
            id: id.to_string(),
            needs_server,
            needs_password,
            kinds,
            stepwise: id == "telegram",
            experimental: id == "telegram",
        }
    }
}

/// Everything the scalar properties of `App` show, as the strings and values
/// of `docs/gui-contract.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub signed_in: bool,
    pub connection: String,
    pub busy: bool,
    pub error_text: String,
    /// JSON `{"title", "next", "detail"}` for the error shown (core/errinfo.rs), `""` for none.
    pub error_info: String,
    /// The setup wizard of the first start was finished or skipped.
    pub first_start_done: bool,
    pub language: String,
    pub theme: String,
    pub accent: String,
    pub revision: i32,
    pub sign_in_state: String,
    pub sign_in_url: String,
    pub sign_in_code: String,
    pub sign_in_backend: String,
    /// The input a `step` sign-in asks for: `phone`, `code` or `password`.
    pub sign_in_step: String,
    /// JSON `{"hint": text, "resendAt": epoch ms or 0}` of the step shown, or `""`.
    pub sign_in_info: String,
    pub last_added_account: String,
    pub backends_json: String,
    pub current_area: String,
    pub all_unread: u32,
    pub current_key: String,
    pub current_account_id: String,
    pub current_conv_id: String,
    pub current_title: String,
    pub current_account_name: String,
    pub current_account_color: String,
    pub current_account_abbr: String,
    pub current_account_state: String,
    pub current_level: String,
    /// calendar, calls, reactions, attachments, readReceipts, typingIndicator,
    /// presence, linkPreviews
    pub current_caps: [bool; 8],
    pub presence: String,
    pub require_quantum_safe: bool,
    pub load_external_on_click: bool,
    pub notification_hide_content: bool,
    pub calls_hide_ip: bool,
    pub data_sheet_account: String,
    /// `{"state", "error", "items", ...}` of the settings export and import,
    /// see `docs/gui-contract.md`.
    pub backup_json: String,
    /// `[{"id", "backend", "label", ...}]`: imported accounts that wait for a sign-in.
    pub placeholders_json: String,
    /// `{"state", "account", "emojis", "reason", "error"}` of the device
    /// verification, see `docs/gui-contract.md`.
    pub verify_json: String,
    /// `{"state", "account", "conversation", "members", "error"}`: the people
    /// of a conversation with the verification state of their keys.
    pub members_json: String,
    /// `{"state", "account", "working", "keyWaiting", "restored", "error"}`: the
    /// key backup of an account (never the recovery key).
    pub key_backup_json: String,
    /// `{"available", "current", "spaces", "rooms"}`: the Matrix spaces and the rooms of
    /// one of them the account has not joined, see `docs/gui-contract.md`.
    pub spaces_json: String,
    /// `{"state", "server", "providers"}`: what the typed server offers for single sign-on.
    pub sso_json: String,
    pub check_updates: bool,
    /// The master switch of the plugins.
    pub plugins_enabled: bool,
    /// `{"available", "plugins": [...], "problems": [...]}`, see `docs/gui-contract.md`.
    pub plugins_json: String,
    /// `{"present", "active", "files", "warnings", "locked", "rules"}`: the organisation's
    /// policy, see `docs/gui-contract.md`.
    pub policy_json: String,
    /// `{"state": "idle|done|failed", "name"}` of the support bundle.
    pub support_json: String,
    /// `{"mode", "url", "user", "hasPassword", "noProxy", "ca", "error", "systemProxy"}` of the
    /// network settings.
    pub net_json: String,
    /// The newer version, `""` for none (or dismissed).
    pub update_version: String,
    /// The release page of `update_version`.
    pub update_url: String,
    pub font_scale: i32,
    pub compact: bool,
    pub show_abbr: bool,
    /// The formatting bar of the composer is shown.
    pub format_bar: bool,
    pub split: bool,
    pub split_ratio: i32,
    pub send_mode: String,
    pub reduced_motion: String,
    /// Animations are off, by choice or by the desktop.
    pub motion_reduced: bool,
    /// JSON of the second pane's conversation, `""` for none.
    pub second: String,
    pub focused_pane: i32,
    /// `{"query", "building", "total", "hits": [...]}` of the global search, `""` for none.
    pub search_json: String,
    /// Some account's conversation list goes on beyond what is loaded (`state/paging.rs`).
    pub conversations_more: bool,
    /// `{"query", "running", "server", "asked", "hits": [...]}` of the title search over all
    /// conversations, `""` for none.
    pub conv_search_json: String,
    /// `{"available", "building", "indexed", "accounts": [...]}` of the message cache.
    pub cache_json: String,
    /// The message the interface scrolls to once, `""` for none.
    pub jump_message: String,
    /// The process of the selected conversation's account, see `AccountsModel.processState`;
    /// `""` without a process.
    pub current_process_state: String,
    /// The message about that process, `""` while it runs.
    pub current_process_text: String,
    /// More history can be loaded by scrolling up.
    pub current_has_older: bool,
    /// Older history is being loaded.
    pub current_loading_older: bool,
}

/// Where Whinchat keeps local files. `None` means: not stored at all.
#[derive(Clone, Default)]
pub struct LocalPaths {
    /// `gui.json`: language, theme, global privacy switches.
    pub settings: Option<PathBuf>,
    /// The account store (accounts, areas, per-account choices).
    pub store: Option<PathBuf>,
    /// The log of outgoing connections (JSON lines).
    pub traffic: Option<PathBuf>,
    /// Further files and directories that `delete_all` removes (chat names,
    /// download history).
    pub extra: Vec<PathBuf>,
    /// Directories whose entries `delete_all` removes (the cache); the
    /// directory itself stays, as a root.
    pub contents: Vec<PathBuf>,
    /// Everything that is deleted lies strictly inside one of these.
    pub roots: Vec<PathBuf>,
    /// The directory of the stored state of a backend instance (`backend`,
    /// `profile`), deleted by `delete_all`; `None` when it has none. Backends
    /// sign out and remove their own sign-in; this removes what is left.
    pub profile_dir: Option<ProfileDir>,
    /// `settings-backup.json`: the state before the last import, for one undo.
    pub backup: Option<PathBuf>,
    /// `update-state.json`: the update check's opt-in, last request and notice.
    pub update_state: Option<PathBuf>,
    /// `<data>/whinchat/cache`: the encrypted message cache; `delete_all` removes it.
    pub cache_dir: Option<PathBuf>,
    /// `<data>/whinchat/drafts.bin`: the encrypted drafts; `delete_all` removes it.
    pub drafts: Option<PathBuf>,
    /// `<data>/whinchat/contacts.bin`: the encrypted contact book; `delete_all` removes it.
    pub contacts: Option<PathBuf>,
    /// `<data>/whinchat/quick.bin`: the encrypted reply-later list, bookmarks and snippets;
    /// `delete_all` removes it.
    pub quick: Option<PathBuf>,
    /// `<data>/whinchat/plugins`: where the person puts plugins (never deleted by the program).
    pub plugin_dir: Option<PathBuf>,
    /// `<config>/plugin-state`: the plugin switch and the permission decisions; `delete_all`
    /// removes it.
    pub plugin_state: Option<PathBuf>,
    /// The app folders (`<config>/whinchat`, `<data>/whinchat`) in which a copy of an old
    /// folder layout may lie (`talk.pre-migration-1`, ...): `delete_all` removes those too.
    pub layout_copies_in: Vec<PathBuf>,
    /// `<config>/ai.json`: what the person chose for the local AI features; `delete_all` removes it.
    pub ai_state: Option<PathBuf>,
    /// `<data>/whinchat/models`: the downloaded translation models; `delete_all` removes it.
    pub ai_models: Option<PathBuf>,
}

/// See [`LocalPaths::profile_dir`].
pub type ProfileDir = Arc<dyn Fn(&str, &str) -> Option<PathBuf> + Send + Sync>;

/// `<base>/whinchat`: `xdg` when it is an absolute path, else `<home>/<fallback>`.
fn whinchat_dir(xdg: Option<&str>, home: Option<&str>, fallback: &str) -> Option<PathBuf> {
    let base = match (xdg, home) {
        (Some(x), _) if std::path::Path::new(x).is_absolute() => PathBuf::from(x),
        (_, Some(h)) if !h.is_empty() => PathBuf::from(h).join(fallback),
        _ => return None,
    };
    let dir = base.join("whinchat");
    whinchat_protocol::paths::refuse_real_profile(&dir);
    Some(dir)
}

impl LocalPaths {
    /// The folder of the scheduled messages (`scheduled.bin` and `scheduled/`), beside the
    /// drafts; `None` when the drafts are not stored.
    pub fn sched_dir(&self) -> Option<PathBuf> {
        self.drafts.as_ref()?.parent().map(PathBuf::from)
    }

    /// The rules file, beside `gui.json`.
    pub fn rules_file(&self) -> Option<PathBuf> {
        Some(self.settings.as_ref()?.parent()?.join("rules.json"))
    }

    /// What "Delete all local data" removes besides the other files: the scheduled messages
    /// with their sealed files, the rules and the copy of a rejected rules file.
    pub fn sched_doomed(&self) -> Vec<PathBuf> {
        let mut v = Vec::new();
        if let Some(d) = self.sched_dir() {
            v.extend([d.join("scheduled.bin"), d.join("scheduled")]);
            v.extend(profilecheck::asides_of(&d.join("scheduled.bin")));
        }
        if let Some(r) = self.rules_file() {
            v.extend(profilecheck::asides_tagged(&r, "rejected"));
            v.push(r);
        }
        v
    }

    /// The places of a normal run, from the environment (`var` reads one
    /// variable): `gui.json` and its siblings in the config directory; the
    /// data, cache and state directories of Whinchat are deletable roots too.
    pub fn standard(var: &dyn Fn(&str) -> Option<String>) -> Self {
        let home = var("HOME");
        let Some(config) = whinchat_dir(
            var("XDG_CONFIG_HOME").as_deref(),
            home.as_deref(),
            ".config",
        ) else {
            return Self::default();
        };
        Self::beside(config.join("gui.json"), Vec::new()).with_app_dirs(var)
    }

    /// The files next to `settings`, which is the default `gui.json` or the
    /// path of `--settings`. The roots are that directory and `roots`.
    pub fn beside(settings: PathBuf, roots: Vec<PathBuf>) -> Self {
        let dir = settings
            .parent()
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        let mut roots = roots;
        roots.push(dir.clone());
        Self {
            // Not `accounts.json`: the corporate backend keeps its own list there.
            store: Some(dir.join("gui-accounts.json")),
            traffic: Some(dir.join("traffic.jsonl")),
            extra: vec![
                dir.join("chat-names.json"),
                dir.join("plugin-state"),
                // The network settings: the file and the added authorities.
                dir.join("netconf.json"),
                // What was chosen for the devices of calls (the ids of a microphone, a camera).
                dir.join("devices.json"),
                dir.join("trust"),
                dir.join(linkpreview::SETTINGS_FILE),
                dir.join(whinchat_crashreport::config::FILE),
            ],
            contents: Vec::new(),
            settings: Some(settings),
            roots,
            profile_dir: None,
            backup: Some(dir.join("settings-backup.json")),
            update_state: Some(dir.join("update-state.json")),
            cache_dir: None,
            drafts: None,
            contacts: None,
            quick: None,
            plugin_dir: None,
            plugin_state: Some(dir.join("plugin-state")),
            layout_copies_in: Vec::new(),
            ai_state: Some(dir.join("ai.json")),
            ai_models: None,
        }
    }

    /// Adds what the backends keep outside the config directory, found by the
    /// XDG variables `var` reads: the data directory, the cache (its entries
    /// go) and the state directory with the download history.
    #[must_use]
    pub fn with_app_dirs(mut self, var: &dyn Fn(&str) -> Option<String>) -> Self {
        let home = var("HOME");
        let dir = |xdg: &str, fallback: &str| {
            whinchat_dir(var(xdg).as_deref(), home.as_deref(), fallback)
        };
        let (data, cache, state) = (
            dir("XDG_DATA_HOME", ".local/share"),
            dir("XDG_CACHE_HOME", ".cache"),
            dir("XDG_STATE_HOME", ".local/state"),
        );
        // The backup of the last import is data, not configuration.
        if let Some(d) = &data {
            self.backup = Some(d.join("settings-backup.json"));
        }
        self.cache_dir = data.as_ref().map(|d| d.join("cache"));
        self.drafts = data.as_ref().map(|d| d.join("drafts.bin"));
        self.contacts = data.as_ref().map(|d| d.join("contacts.bin"));
        self.quick = data.as_ref().map(|d| d.join("quick.bin"));
        self.extra
            .extend(data.as_ref().map(|d| d.join(crashreport::REPORTS_DIR)));
        self.plugin_dir = data.as_ref().map(|d| d.join("plugins"));
        self.ai_models = data.as_ref().map(|d| d.join("models"));
        self.layout_copies_in.extend(
            [dir("XDG_CONFIG_HOME", ".config"), data.clone()]
                .into_iter()
                .flatten(),
        );
        self.contents.extend(cache.clone());
        self.extra
            .extend(state.as_ref().map(|d| d.join("downloads.json")));
        self.roots
            .extend([data, cache, state].into_iter().flatten());
        self
    }
}

/// How the core starts.
#[derive(Clone, Default)]
pub struct CoreConfig {
    /// The backends the person can add accounts of; one line per backend.
    pub factories: Vec<Arc<dyn BackendFactory>>,
    pub paths: LocalPaths,
    /// Language (`en`, `de`, `fr`) for this run only; never saved.
    pub language_override: Option<String>,
    /// Theme (see `settings::THEMES`) for this run only; never saved.
    pub theme_override: Option<String>,
    /// Accent (`#rrggbb`, or empty for the theme's own) for this run only; never saved.
    pub accent_override: Option<String>,
    /// Font scale in percent for this run only; never saved.
    pub font_scale_override: Option<u16>,
    /// Compact view on or off for this run only; never saved.
    pub compact_override: Option<bool>,
    /// Split view on or off for this run only; never saved.
    pub split_override: Option<bool>,
    /// Stored accounts and areas instead of reading the store (demo).
    pub initial_store: Option<StoreData>,
    /// Asks for the latest releases when the person switched the update
    /// check on; `None` never asks (demo, tests).
    pub release_provider: Option<Arc<dyn update::ReleaseProvider>>,
    /// The version the update check compares with; `None` is this program's own.
    pub app_version: Option<String>,
    /// Where the message cache keeps its keys; `None` has no cache (demo, tests). The
    /// real one is the OS keyring, tests hand in a fake.
    pub key_store: Option<Arc<dyn cache::KeyStore>>,
    /// Where notifications go; `None` shows none (tests).
    pub notify_sink: Option<Arc<dyn notify::NotificationSink>>,
    /// The time and the zone of the local time; `None` is the system's time in UTC.
    pub clock: Option<Arc<dyn notify::Clock>>,
    /// The tray icon; `None` shows none (tests, demo).
    pub tray: Option<Arc<dyn tray::TrayHost>>,
    /// The supervisors of the backends that run in their own processes, by backend
    /// id. Empty for in-process and demo runs.
    pub controls: Vec<(String, process::Control)>,
    /// Demo only: the process state every demo account shows, see `--process`.
    pub demo_process: Option<String>,
    /// Where a backend reads the files that go out by path: `(backend, profile)` to its
    /// staging folder. `None`: only files up to 1 MiB can be sent.
    pub staging: Option<StagingResolver>,
    /// Turns the preview image of an attachment into a PNG the interface may show;
    /// `None` shows no previews (the decoder process is missing).
    pub decoder: Option<Arc<dyn decode::ImageDecoder>>,
    /// The EXPERIMENTAL plugins; `None` has none (demo, tests).
    pub plugins: Option<plugins::PluginsConfig>,
    /// What the organisation allows and fixes; none by default (demo, tests).
    pub policy: whinchat_policy::PolicyView,
    /// The keyring, for the proxy credentials; `None` has none (demo, tests).
    pub secrets: Option<Arc<dyn whinchat_protocol::secrets::SecretStore>>,
    /// How `OpenPGP` key lookups are made and where the `GnuPG` agent is; `None` makes no
    /// lookup and finds no agent (demo, tests).
    pub pgp: Option<pgp::Wiring>,
    /// Link previews on click; `None` has none (tests).
    pub link_previews: Option<linkpreview::LinkPreviewsConfig>,
    /// Crash reports (opt-in); `None` has none (demo, tests).
    pub crash_reports: Option<Arc<crashreport::CrashService>>,
    /// Plug-in points of the local AI features; `None` is a real run (tests hand in fakes).
    pub ai: Option<AiConfig>,
    /// Where the media of calls is made (default: nowhere, a call cannot connect) and the timers.
    pub calls: calls::CallsConfig,
}

/// See [`CoreConfig::staging`].
pub type StagingResolver = Arc<dyn Fn(&str, &str) -> Option<PathBuf> + Send + Sync>;
