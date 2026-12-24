//! The hub's side of the quick-access features: reply later (with its reminders),
//! bookmarks, text snippets and the command palette. The data is `core::quick`; this file
//! brings it together with the accounts (titles of conversations), the notifications (a
//! reminder follows the pause, the quiet hours and the hide-content switch), the injected
//! clock and the wipe of all local data.
//!
//! Nothing here talks to a service or changes what an account knows: marking a
//! conversation "reply later" does not read it, and a bookmark is not a pin of the service.
//! No log line carries a title, a note or a text.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::{Inner, lock};
use crate::core::notify::{Notification, Skip};
use crate::core::quick::registry::{CommandCtx, CommandRegistry, Entry, Outcome};
use crate::core::quick::snippet::{self, Context};
use crate::core::quick::{self, Refused, data, when};
use crate::core::state::{AccountInfo, ConvInfo, State, conv_key};

/// How many bookmarks a rule may add by itself.
const MAX_RULE_BOOKMARKS: usize = 200;
use crate::core::{Command, NotifyCommand, PrivacyCommand, QuickCommand, QuickView, store};

/// How often the store is written (a change waits at most this long).
const FLUSH_EVERY: std::time::Duration = std::time::Duration::from_secs(2);
/// More reminders than this at once become one notice.
const MAX_SINGLE_NOTICES: usize = 3;
/// The palette lists at most this many commands.
pub const MAX_LISTED: usize = 12;
const SETTINGS_PAGES: [&str; 22] = [
    "general",
    "accounts",
    "areas",
    "notifications",
    "focus",
    "alarm",
    "rules",
    "security",
    "privacy",
    "cache",
    "pgp",
    "plugins",
    "network",
    "policy",
    "support",
    "snippets",
    "crash",
    "translation",
    "summary",
    "backup",
    "connections",
    "appearance",
];

/// What the hub keeps for the quick-access features.
pub(super) struct Quick {
    pub store: Arc<quick::QuickStore>,
    pub registry: Mutex<CommandRegistry>,
    revision: AtomicI32,
    /// How many marks were due when the view was last published (time passing changes it).
    due_seen: AtomicI32,
    shown: Mutex<Shown>,
}

#[derive(Default)]
struct Shown {
    /// The last command for the interface and the last result, as JSON with a counter.
    ui_n: u64,
    ui_json: String,
    result_n: u64,
    result_json: String,
}

impl Quick {
    pub(super) fn new(store: Arc<quick::QuickStore>) -> Self {
        Self {
            store,
            registry: Mutex::new(CommandRegistry::new()),
            revision: AtomicI32::new(1),
            due_seen: AtomicI32::new(0),
            shown: Mutex::new(Shown::default()),
        }
    }
}

/// A message id from the interface: empty means the conversation itself.
fn msg(m: &str) -> Option<&str> {
    Some(m).filter(|m| !m.is_empty())
}

/// A random id for a bookmark or a snippet.
fn new_id() -> String {
    store::random_hex(24)
}

fn refused_key(r: Refused) -> &'static str {
    match r {
        Refused::Invalid | Refused::Unknown => "quick-error-invalid",
        Refused::Full => "quick-error-full",
        Refused::Duplicate => "quick-error-duplicate",
        Refused::AbbrTaken => "quick-error-abbr-taken",
        Refused::Time => "quick-error-time",
        Refused::Snippet(snippet::Problem::EmptyName) => "quick-error-snippet-name",
        Refused::Snippet(snippet::Problem::LongName | snippet::Problem::ControlInName) => {
            "quick-error-snippet-name-bad"
        }
        Refused::Snippet(snippet::Problem::EmptyText) => "quick-error-snippet-empty",
        Refused::Snippet(snippet::Problem::LongText) => "quick-error-snippet-long",
        Refused::Snippet(snippet::Problem::BadAbbr) => "quick-error-snippet-abbr-bad",
    }
}

impl Inner {
    // ---- change and write ----

    /// Something changed: the views are read again and the file is written soon.
    fn quick_changed(self: &Arc<Self>) {
        self.quick.revision.fetch_add(1, Ordering::SeqCst);
        (self.on_change)();
        let store = self.quick.store.clone();
        // The write waits for a free thread of the blocking pool; it never blocks the caller.
        drop(self.rt.spawn_blocking(move || store.flush()));
    }

    fn quick_error(&self, key: &str) {
        let mut shown = lock(&self.quick.shown);
        shown.result_n += 1;
        shown.result_json = json!({"n": shown.result_n, "kind": "error", "key": key}).to_string();
        drop(shown);
        (self.on_change)();
    }

    fn quick_result(&self, kind: &str, extra: &Value) {
        let mut shown = lock(&self.quick.shown);
        shown.result_n += 1;
        let mut v = json!({"n": shown.result_n, "kind": kind});
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        shown.result_json = v.to_string();
        drop(shown);
        (self.on_change)();
    }

    /// Writes the store every few seconds (a change also asks for a write at once; this
    /// catches what that could not, such as a keyring that came back).
    pub(super) fn quick_flush_periodically(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.rt.spawn(async move {
            loop {
                tokio::time::sleep(FLUSH_EVERY * 5).await;
                let Some(inner) = weak.upgrade() else { return };
                let store = inner.quick.store.clone();
                let _ = tokio::task::spawn_blocking(move || store.flush()).await;
            }
        });
    }

    // ---- the account is gone, the person answered ----

    pub(super) fn quick_forget_account(self: &Arc<Self>, account: &str) {
        // Its reminders on the screen go too: afterwards no panic lock could find them.
        let ids: Vec<String> = self.quick.store.read(|d| {
            d.later
                .iter()
                .filter(|l| l.account == account)
                .map(|l| format!("later:{}", l.key()))
                .collect()
        });
        for id in &ids {
            self.notify_withdraw(id);
        }
        if self.quick.store.edit(|d| {
            let changed = d.remove_account(account);
            (changed, changed)
        }) {
            self.quick_changed();
        }
    }

    /// The person sent a message here: the mark "reply later" is done.
    pub(super) fn quick_replied(self: &Arc<Self>, account: &str, conversation: &str) {
        if self.quick.store.edit(|d| {
            let changed = d.later_done(account, conversation);
            (changed, changed)
        }) {
            self.notify_withdraw(&format!("later:{}", conv_key(account, conversation)));
            self.quick_changed();
        }
    }

    // ---- reminders ----

    /// The panic lock: the reminders on screen name their conversation, so they go too
    /// (they are not messages, the notifier does not know them). Every mark is asked for: one
    /// snoozed or set again since its notice is no longer marked as announced, but the notice
    /// is still on the screen; a notice that is not there is not affected.
    pub(super) fn quick_withdraw_notices(&self) {
        let ids: Vec<String> = self.quick.store.read(|d| {
            d.later
                .iter()
                .map(|l| format!("later:{}", l.key()))
                .collect()
        });
        if ids.is_empty() {
            return;
        }
        for id in ids.iter().map(String::as_str).chain(["later:summary"]) {
            self.notify_withdraw(id);
        }
    }

    /// Time passed: the reminders that are due are announced, once. A reminder that the
    /// quiet rules hold back (pause, quiet hours, do not disturb) waits and is tried again.
    pub(super) fn quick_tick(self: &Arc<Self>) {
        let (now, _) = self.notify_clock();
        let due = self.quick.store.read(|d| {
            i32::try_from(d.later.iter().filter(|l| l.is_due(now)).count()).unwrap_or(i32::MAX)
        });
        if self.quick.due_seen.swap(due, Ordering::SeqCst) != due {
            self.quick_changed();
        }
        let pending: Vec<data::Later> = self
            .quick
            .store
            .read(|d| d.later_pending(now).into_iter().cloned().collect());
        if pending.is_empty() {
            return;
        }
        let mut ready: Vec<(data::Later, bool)> = Vec::new();
        let mut settled: Vec<data::Later> = Vec::new();
        for l in pending {
            let Some(incoming) = self.read(|s| s.quick_reminder_incoming(&l.account, &l.conv))
            else {
                // The account is not there (yet): nothing to say, nothing to wait for.
                continue;
            };
            match self.notify_decide(&incoming) {
                Ok(hidden) => ready.push((l, hidden)),
                // Looking at it now, or the notices of this area are off: the mark stays,
                // the announcement is not needed.
                Err(Skip::Viewing | Skip::Disabled | Skip::Blocked) => settled.push(l),
                Err(_) => {}
            }
        }
        if ready.is_empty() && settled.is_empty() {
            return;
        }
        if ready.len() > MAX_SINGLE_NOTICES {
            let n = ready.len();
            let (title, body) = self.read(|s| {
                (
                    s.tr("later-notify-title", None),
                    s.tr("later-notify-summary", Some(&json!({ "n": n }).to_string())),
                )
            });
            self.notify_send(&Notification {
                id: "later:summary".into(),
                title,
                body,
                account: String::new(),
                conversation: String::new(),
                ..Notification::default()
            });
        } else {
            for (l, hidden) in &ready {
                let info = self
                    .read(State::quick_convs)
                    .remove(&conv_key(&l.account, &l.conv));
                let name = info.map_or_else(|| l.title.clone(), |i| i.title);
                let (title, body) = self.read(|s| {
                    let title = if *hidden || name.is_empty() {
                        s.tr("later-notify-title", None)
                    } else {
                        crate::core::notify::shorten(&name)
                    };
                    (title, s.tr("later-notify-body", None))
                });
                self.notify_send(&Notification {
                    id: format!("later:{}", l.key()),
                    title,
                    body,
                    account: l.account.clone(),
                    conversation: l.conv.clone(),
                    ..Notification::default()
                });
            }
        }
        // A mark snoozed or set again meanwhile has a new time: it is announced at that time.
        self.quick.store.edit(|d| {
            for l in ready.iter().map(|(l, _)| l).chain(&settled) {
                d.later_mark_notified(&l.account, &l.conv, l.due_ms);
            }
            ((), true)
        });
        self.quick_changed();
    }

    // ---- commands ----

    pub(super) fn quick_command(self: &Arc<Self>, c: QuickCommand) {
        let (now, offset) = self.notify_clock();
        let when_of = |when: &str, at_ms: i64| -> Result<i64, Refused> {
            match when {
                "none" => Ok(0),
                "custom" => Ok(at_ms),
                name => when::preset(name, now, offset).ok_or(Refused::Time),
            }
        };
        let outcome: Result<(), Refused> = match c {
            QuickCommand::LaterSet {
                account,
                conversation,
                message,
                when,
                at_ms,
            } => {
                let title = self.conv_title(&account, &conversation);
                when_of(&when, at_ms).and_then(|due| {
                    self.quick.store.edit(|d| {
                        let r =
                            d.later_set(&account, &conversation, msg(&message), &title, due, now);
                        let changed = r.is_ok();
                        (r, changed)
                    })
                })
            }
            QuickCommand::LaterSnooze {
                account,
                conversation,
                when,
                at_ms,
            } => when_of(&when, at_ms)
                .and_then(|due| {
                    if due == 0 {
                        Err(Refused::Time)
                    } else {
                        Ok(due)
                    }
                })
                .and_then(|due| {
                    self.quick.store.edit(|d| {
                        let r = d.later_snooze(&account, &conversation, due, now);
                        let changed = r.is_ok();
                        (r, changed)
                    })
                }),
            QuickCommand::LaterDone {
                account,
                conversation,
            } => {
                self.quick.store.edit(|d| {
                    let changed = d.later_done(&account, &conversation);
                    ((), changed)
                });
                self.notify_withdraw(&format!("later:{}", conv_key(&account, &conversation)));
                Ok(())
            }
            QuickCommand::BookmarkSave {
                account,
                conversation,
                message,
                note,
                tag,
                keep_copy,
                text,
                sender,
                sent_ms,
            } => {
                let title = self.conv_title(&account, &conversation);
                self.quick
                    .store
                    .edit(|d| {
                        let copy = keep_copy.then_some((text.as_str(), sender.as_str()));
                        let r = d.bookmark_add(
                            &new_id(),
                            &account,
                            &conversation,
                            msg(&message),
                            &title,
                            &note,
                            &tag,
                            copy,
                            sent_ms.max(0),
                            now,
                        );
                        let changed = r.is_ok();
                        (r, changed)
                    })
                    .map(|_| ())
            }
            QuickCommand::BookmarkUpdate { id, note, tag } => self.quick.store.edit(|d| {
                let r = d.bookmark_update(&id, &note, &tag);
                let changed = r.is_ok();
                (r, changed)
            }),
            QuickCommand::BookmarkDropCopy(id) => {
                self.quick.store.edit(|d| {
                    let changed = d.bookmark_drop_copy(&id);
                    ((), changed)
                });
                Ok(())
            }
            QuickCommand::BookmarkRemove(id) => {
                self.quick.store.edit(|d| {
                    let changed = d.bookmark_remove(&id);
                    ((), changed)
                });
                Ok(())
            }
            QuickCommand::SnippetSave {
                id,
                name,
                abbr,
                text,
            } => self
                .quick
                .store
                .edit(|d| {
                    let r = d.snippet_save(&id, &new_id(), &name, &abbr, &text);
                    let changed = r.is_ok();
                    (r, changed)
                })
                .map(|_| ()),
            QuickCommand::SnippetRemove(id) => {
                self.quick.store.edit(|d| {
                    let changed = d.snippet_remove(&id);
                    ((), changed)
                });
                Ok(())
            }
            QuickCommand::SnippetImport(path) => {
                self.snippet_import(&path);
                Ok(())
            }
            QuickCommand::SnippetExport(path) => {
                self.snippet_export(&path);
                Ok(())
            }
            QuickCommand::RunCommand(id) => {
                self.quick_run(&id);
                Ok(())
            }
            QuickCommand::DismissResult => {
                lock(&self.quick.shown).result_json.clear();
                (self.on_change)();
                Ok(())
            }
        };
        match outcome {
            Ok(()) => self.quick_changed(),
            Err(r) => self.quick_error(refused_key(r)),
        }
    }

    fn conv_title(&self, account: &str, conversation: &str) -> String {
        self.read(|s| s.quick_names(account, conversation).0)
    }

    fn snippet_import(self: &Arc<Self>, path: &str) {
        let Some(p) = crate::core::attach::path_of(path) else {
            return self.quick_error("quick-error-file");
        };
        let Some(text) = crate::core::fsutil::read_bounded(&p, snippet::MAX_IMPORT_BYTES as u64)
        else {
            return self.quick_error("quick-error-file");
        };
        let Some((items, invalid)) = snippet::parse_import(&text) else {
            return self.quick_error("quick-error-not-snippets");
        };
        let (mut added, mut skipped) = (0usize, 0usize);
        self.quick.store.edit(|d| {
            for (name, abbr, body) in &items {
                // A name that exists is left as it is: an import never overwrites. An
                // abbreviation that another snippet has is dropped, the snippet comes in.
                let r = match d.snippet_save("", &new_id(), name, abbr, body) {
                    Err(Refused::AbbrTaken) => d.snippet_save("", &new_id(), name, "", body),
                    r => r,
                };
                match r {
                    Ok(_) => added += 1,
                    Err(_) => skipped += 1,
                }
            }
            ((), added > 0)
        });
        self.quick_result(
            "snippet-import",
            &json!({"added": added, "skipped": skipped, "invalid": invalid}),
        );
        self.quick_changed();
    }

    fn snippet_export(self: &Arc<Self>, path: &str) {
        let Some(p) = crate::core::attach::path_of(path) else {
            return self.quick_error("quick-error-file");
        };
        let items: Vec<snippet::Item> = self.quick.store.read(|d| {
            d.snippets_matching("")
                .iter()
                .map(|s| (s.name.clone(), s.abbr.clone(), s.text.clone()))
                .collect()
        });
        let text = snippet::export(&items);
        match crate::core::fsutil::write_private_atomic(&p, text.as_bytes()) {
            Ok(()) => self.quick_result("snippet-export", &json!({"count": items.len()})),
            Err(_) => self.quick_error("quick-error-file"),
        }
    }

    // ---- the palette ----

    fn quick_ctx(&self) -> CommandCtx {
        let (now, _) = self.notify_clock();
        let paused = self.notify_paused(now);
        let calendar = self.calendar_offered();
        self.read(|s| {
            let (accounts, areas) = s.quick_accounts_and_areas();
            CommandCtx {
                has_accounts: !accounts.is_empty(),
                has_conversation: s.quick_has_selection(),
                paused,
                has_calendar: calendar,
                areas,
                accounts,
            }
        })
    }

    /// The commands that match what was typed, as `[{id, title}]`, best first.
    pub(super) fn quick_commands_json(&self, query: &str, limit: usize) -> String {
        let ctx = self.quick_ctx();
        let hits = self.read(|s| {
            lock(&self.quick.registry).list(query, &ctx, &|k, a| s.tr(k, a), limit.min(MAX_LISTED))
        });
        Value::Array(
            hits.into_iter()
                .map(|h| json!({"id": h.id, "title": h.title}))
                .collect(),
        )
        .to_string()
    }

    fn quick_run(self: &Arc<Self>, id: &str) {
        let ctx = self.quick_ctx();
        let outcome = lock(&self.quick.registry).run(id, &ctx);
        match outcome {
            Some(Outcome::Ui { action, arg }) => {
                let mut shown = lock(&self.quick.shown);
                shown.ui_n += 1;
                shown.ui_json = json!({"n": shown.ui_n, "action": action, "arg": arg}).to_string();
                drop(shown);
                (self.on_change)();
            }
            Some(Outcome::Core(c)) => self.dispatch(c),
            None => {}
        }
    }

    /// Registers a command for the palette; other features call this when the core starts.
    /// `false` when the id is taken or invalid.
    pub(super) fn quick_register(&self, entry: Entry) -> bool {
        lock(&self.quick.registry).register(entry)
    }

    /// The commands every build has.
    pub(super) fn quick_register_builtin(&self) {
        let mut r = lock(&self.quick.registry);
        let ui = |action: &'static str, arg: &'static str| {
            Arc::new(move |_: &CommandCtx| Outcome::ui(action, arg)) as quick::registry::Handler
        };
        r.register(
            Entry::new("later.show", "cmd-later-show", ui("later", "")).when(|c| c.has_accounts),
        );
        r.register(
            Entry::new("later.add", "cmd-later-add", ui("later-add", ""))
                .when(|c| c.has_conversation),
        );
        r.register(
            Entry::new("bookmarks.show", "cmd-bookmarks-show", ui("bookmarks", ""))
                .when(|c| c.has_accounts),
        );
        r.register(
            Entry::new("mentions.show", "cmd-mentions-show", ui("mentions", ""))
                .when(|c| c.has_accounts),
        );
        r.register(
            Entry::new("bookmarks.add", "cmd-bookmarks-add", ui("bookmark-add", ""))
                .when(|c| c.has_conversation),
        );
        r.register(
            Entry::new("window.open", "cmd-window-open", ui("window", ""))
                .when(|c| c.has_conversation),
        );
        r.register(
            Entry::new("snippets.insert", "cmd-snippets-insert", ui("snippets", ""))
                .when(|c| c.has_conversation),
        );
        r.register(Entry::new(
            "privacy.panic-lock",
            "cmd-panic-lock",
            Arc::new(|_: &CommandCtx| Outcome::Core(Command::Privacy(PrivacyCommand::PanicLock))),
        ));
        r.register(
            Entry::new("search.messages", "cmd-search", ui("search", "")).when(|c| c.has_accounts),
        );
        r.register(
            Entry::new("calendar.open", "cmd-calendar", ui("calendar", ""))
                .when(|c| c.has_calendar),
        );
        r.register(
            Entry::new("person.message", "cmd-person", ui("people", "")).when(|c| c.has_accounts),
        );
        r.register(Entry::new(
            "shortcuts.help",
            "cmd-shortcuts",
            ui("shortcuts", ""),
        ));
        r.register(
            Entry::new(
                "notifications.pause",
                "cmd-pause",
                Arc::new(|_: &CommandCtx| {
                    Outcome::Core(Command::Notify(NotifyCommand::Pause("1h".into())))
                }),
            )
            .when(|c| !c.paused),
        );
        r.register(
            Entry::new(
                "notifications.resume",
                "cmd-resume",
                Arc::new(|_: &CommandCtx| {
                    Outcome::Core(Command::Notify(NotifyCommand::Pause("off".into())))
                }),
            )
            .when(|c| c.paused),
        );
        r.register(
            Entry::new(
                "status.shared",
                "cmd-status-shared",
                ui("shared-status", ""),
            )
            .when(|c| c.has_accounts),
        );
        r.register(Entry::new("area.all", "cmd-area-all", ui("area", "")).when(|c| c.has_accounts));
        // Last: with an empty query the list is cut after a few entries, and the daily
        // commands come first.
        for page in SETTINGS_PAGES {
            r.register(Entry::new(
                &format!("settings.{page}"),
                &format!("cmd-settings-{page}"),
                ui("settings", page),
            ));
        }
        r.register_provider(Arc::new(|ctx: &CommandCtx| {
            let mut v = Vec::new();
            for (id, name) in &ctx.areas {
                v.push(Entry::named(
                    &format!("area.{id}"),
                    "cmd-area",
                    name,
                    "",
                    Outcome::ui("area", id),
                ));
            }
            for (id, label) in &ctx.accounts {
                v.push(Entry::named(
                    &format!("account.{id}"),
                    "cmd-account",
                    label,
                    "",
                    Outcome::ui("account", id),
                ));
            }
            v
        }));
    }

    // ---- views ----

    pub(super) fn quick_view(&self) -> QuickView {
        let (now, _) = self.notify_clock();
        let (convs, accounts) = self.read(|s| (s.quick_convs(), s.quick_account_infos()));
        let status = self.quick.store.status().name().to_string();
        let (later_json, marks_json, due_count, snippets_json, tags_json, bookmark_count) =
            self.quick.store.read(|d| {
                let rows: Vec<Value> = d
                    .later_sorted(now)
                    .iter()
                    .map(|l| later_row(l, now, &convs, &accounts))
                    .collect();
                let mut marks = serde_json::Map::new();
                let mut due = 0;
                for l in &d.later {
                    let is_due = l.is_due(now);
                    due += i32::from(is_due);
                    marks.insert(l.key(), json!(if is_due { "due" } else { "set" }));
                }
                let snippets: Vec<Value> = d
                    .snippets_matching("")
                    .iter()
                    .map(|s| json!({"id": s.id, "name": s.name, "abbr": s.abbr, "text": s.text}))
                    .collect();
                (
                    Value::Array(rows).to_string(),
                    Value::Object(marks).to_string(),
                    due,
                    Value::Array(snippets).to_string(),
                    json!(d.tags()).to_string(),
                    i32::try_from(d.bookmarks.len()).unwrap_or(i32::MAX),
                )
            });
        let shown = lock(&self.quick.shown);
        QuickView {
            status,
            revision: self.quick.revision.load(Ordering::SeqCst),
            later_json,
            marks_json,
            due_count,
            snippets_json,
            tags_json,
            bookmark_count,
            ui_action_json: shown.ui_json.clone(),
            result_json: shown.result_json.clone(),
        }
    }

    /// The rule action `bookmark`: a reference to the message (no copy of its text), tagged
    /// `rules`. A bookmark the person made of the same message stays as it is.
    pub(super) fn quick_bookmark_by_rule(
        self: &Arc<Self>,
        incoming: &crate::core::notify::Incoming,
    ) {
        if incoming.id.is_empty() {
            return;
        }
        let (now, _) = self.notify_clock();
        let added = self.quick.store.edit(|d| {
            if d.bookmark_of(
                &incoming.account,
                &incoming.conversation,
                Some(&incoming.id),
            )
            .is_some()
            {
                return (false, false);
            }
            // A chatty sender cannot fill the whole list through a rule.
            if d.bookmarks.iter().filter(|b| b.tag == "rules").count() >= MAX_RULE_BOOKMARKS {
                return (false, false);
            }
            let r = d.bookmark_add(
                &new_id(),
                &incoming.account,
                &incoming.conversation,
                Some(&incoming.id),
                &incoming.title,
                "",
                "rules",
                None,
                0,
                now,
            );
            (r.is_ok(), r.is_ok())
        });
        if added {
            self.quick_changed();
        }
    }

    /// The bookmarks that match, as JSON (newest first).
    pub(super) fn quick_bookmarks_json(&self, query: &str, tag: &str, account: &str) -> String {
        let (convs, accounts) = self.read(|s| (s.quick_convs(), s.quick_account_infos()));
        self.quick.store.read(|d| {
            Value::Array(
                d.bookmarks_matching(query, tag, account)
                    .iter()
                    .map(|b| bookmark_row(b, &convs, &accounts))
                    .collect(),
            )
            .to_string()
        })
    }

    /// The bookmark of a message (or conversation), `""` when there is none.
    pub(super) fn quick_bookmark_of_json(
        &self,
        account: &str,
        conversation: &str,
        message: &str,
    ) -> String {
        let (convs, accounts) = self.read(|s| (s.quick_convs(), s.quick_account_infos()));
        self.quick.store.read(|d| {
            d.bookmark_of(
                account,
                conversation,
                Some(message).filter(|m| !m.is_empty()),
            )
            .map_or_else(String::new, |b| {
                bookmark_row(b, &convs, &accounts).to_string()
            })
        })
    }

    /// The mark of a conversation, `""` when there is none.
    pub(super) fn quick_later_of_json(&self, account: &str, conversation: &str) -> String {
        let (now, _) = self.notify_clock();
        let (convs, accounts) = self.read(|s| (s.quick_convs(), s.quick_account_infos()));
        self.quick.store.read(|d| {
            d.later_get(account, conversation)
                .map_or_else(String::new, |l| {
                    later_row(l, now, &convs, &accounts).to_string()
                })
        })
    }

    /// The text of a snippet with its placeholders filled in for this conversation, by the
    /// clock of the notifications. `""` for a snippet that is not there.
    pub(super) fn quick_expand(&self, id: &str, account: &str, conversation: &str) -> String {
        let (now, offset) = self.notify_clock();
        let (name, me) = self.read(|s| s.quick_names(account, conversation));
        let ctx = Context::at(now, offset, &name, &me);
        self.quick
            .store
            .read(|d| d.snippet_get(id).map(|s| snippet::expand(&s.text, &ctx)))
            .unwrap_or_default()
    }
}

fn account_fields(
    account: &str,
    conv: Option<&ConvInfo>,
    accounts: &HashMap<String, AccountInfo>,
) -> (String, String, String) {
    match (conv, accounts.get(account)) {
        (Some(c), _) => (
            c.account_name.clone(),
            c.account_color.clone(),
            c.account_abbr.clone(),
        ),
        (None, Some(a)) => (a.name.clone(), a.color.clone(), a.abbr.clone()),
        (None, None) => (String::new(), String::new(), String::new()),
    }
}

fn later_row(
    l: &data::Later,
    now: i64,
    convs: &HashMap<String, ConvInfo>,
    accounts: &HashMap<String, AccountInfo>,
) -> Value {
    let info = convs.get(&l.key());
    let (name, color, abbr) = account_fields(&l.account, info, accounts);
    json!({
        "key": l.key(), "accountId": l.account, "convId": l.conv,
        "message": l.message.clone().unwrap_or_default(),
        "title": info.map_or(l.title.as_str(), |i| i.title.as_str()),
        "accountName": name, "accountColor": color, "accountAbbr": abbr,
        "dueMs": l.due_ms, "due": l.is_due(now), "createdMs": l.created_ms,
    })
}

fn bookmark_row(
    b: &data::Bookmark,
    convs: &HashMap<String, ConvInfo>,
    accounts: &HashMap<String, AccountInfo>,
) -> Value {
    let info = convs.get(&conv_key(&b.account, &b.conv));
    let (name, color, abbr) = account_fields(&b.account, info, accounts);
    json!({
        "id": b.id, "accountId": b.account, "convId": b.conv,
        "message": b.message.clone().unwrap_or_default(),
        "title": info.map_or(b.title.as_str(), |i| i.title.as_str()),
        "accountName": name, "accountColor": color, "accountAbbr": abbr,
        "note": b.note, "tag": b.tag,
        "copy": b.copy, "sender": b.sender,
        "sentMs": b.sent_ms, "createdMs": b.created_ms,
    })
}
