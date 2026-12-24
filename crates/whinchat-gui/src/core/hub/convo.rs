//! The hub's side of the conversation features: the "@ me" list (what arrives, what the cache
//! holds, what the person has seen), pinned messages, threads and polls.
//!
//! The backends decide what they can do and the capability flags say so; the core asks the flags
//! again here. Nothing here logs a title, a name or a text.

mod ops;
mod polls;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use whinchat_protocol::{Event, Message};

use super::{Inner, lock};
use crate::core::convo::mentions::{self, ConvLine, Entry, Log, Seen};
use crate::core::convo::{ConvoCommand, ConvoView};
use crate::core::state::{State, now_ms};

/// How many mentions of an account the cache is asked for when the view opens.
const FROM_CACHE: usize = 200;

/// What the hub keeps for the conversation features.
pub(super) struct Convo {
    log: Mutex<Log>,
    seen: Mutex<Seen>,
    seen_path: Option<PathBuf>,
    /// The "@ me" view is shown: the list is only built then.
    open: AtomicBool,
    revision: AtomicI32,
    /// The pinned messages of the conversations shown.
    pins: Mutex<ops::Pins>,
    /// The thread shown in the side panel: account, conversation, root.
    thread: Mutex<Option<(String, String, String)>>,
}

impl Convo {
    pub fn new(drafts: &Option<PathBuf>) -> Self {
        let seen_path = mentions::seen_file(drafts);
        Self {
            log: Mutex::new(Log::default()),
            seen: Mutex::new(seen_path.as_deref().map_or_else(Seen::default, Seen::load)),
            seen_path,
            open: AtomicBool::new(false),
            revision: AtomicI32::new(1),
            pins: Mutex::new(ops::Pins::default()),
            thread: Mutex::new(None),
        }
    }

    fn bump(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
    }

    pub(in crate::core::hub) fn save_seen(&self) {
        if let Some(p) = &self.seen_path {
            lock(&self.seen).save(p);
        }
    }
}

/// The entry of a message that mentions the account.
fn entry_of(account: &str, m: &Message) -> Entry {
    Entry {
        account: account.to_string(),
        conversation: m.conversation.0.clone(),
        id: m.id.0.clone(),
        sender: m.sender.name.clone(),
        snippet: mentions::snippet_of(&m.text),
        sent_ms: sent_ms_of(m.sent_at_ms),
    }
}

/// How far ahead of this computer's clock a message may be dated (clocks differ a little).
const MAX_AHEAD_MS: i64 = 5 * 60_000;

/// The time of a message as the list and the seen marks use it. The sender (or its server) sets
/// it, so one in the future is cut: it must not be "newer than anything to come" and mark every
/// later mention of the conversation as seen.
fn sent_ms_of(sent: Option<i64>) -> i64 {
    let now = now_ms();
    sent.filter(|t| *t > 0)
        .map_or(now, |t| t.min(now.saturating_add(MAX_AHEAD_MS)))
}

impl Inner {
    /// Messages that arrived or were loaded: the ones that mention the account go into the
    /// list, an edit that took the mention away takes the entry out again.
    pub(super) fn convo_note(&self, key: &str, list: &[Message]) {
        let mut changed = false;
        let mut seen_moved = false;
        for m in list {
            let mut log = lock(&self.convo.log);
            if m.mentions_me && !m.from_me && !m.deleted {
                let e = entry_of(key, m);
                let (at, conv) = (e.sent_ms, e.conversation.clone());
                changed |= log.note(e);
                drop(log);
                // The conversation is open where the person works: they see it.
                if self.read(|s| s.convo_reading(key, &conv)) {
                    seen_moved |= lock(&self.convo.seen).mark(key, &conv, at);
                }
            } else {
                changed |= log.drop_message(key, &m.conversation.0, &m.id.0);
            }
        }
        if seen_moved {
            self.convo.save_seen();
        }
        if changed || seen_moved {
            self.convo.bump();
            (self.on_change)();
        }
    }

    pub(super) fn convo_event(&self, key: &str, event: &Event) {
        match event {
            Event::Message(m) | Event::MessageEdited(m) => {
                self.convo_note(key, std::slice::from_ref(m));
            }
            Event::MessageDeleted {
                conversation,
                message,
            } if lock(&self.convo.log).drop_message(key, &conversation.0, &message.0) => {
                self.convo.bump();
                (self.on_change)();
            }
            _ => {}
        }
    }

    pub(super) fn convo_forget_account(&self, key: &str) {
        lock(&self.convo.log).drop_account(key);
        lock(&self.convo.seen).forget_account(key);
        self.convo.save_seen();
        lock(&self.convo.pins).forget_account(key);
        let gone = lock(&self.convo.thread)
            .as_ref()
            .is_some_and(|(a, _, _)| a == key);
        if gone {
            *lock(&self.convo.thread) = None;
        }
        self.convo.bump();
    }

    /// The panic lock and "delete all": nothing of the list stays in memory.
    pub(super) fn convo_clear(&self) {
        lock(&self.convo.log).clear();
        lock(&self.convo.pins).clear();
        *lock(&self.convo.thread) = None;
        self.convo.open.store(false, Ordering::SeqCst);
        self.convo.bump();
    }

    /// "Delete all local data": the file is gone, and so is what the memory knew of it. Without
    /// this the next write of the marks would bring the old ones back.
    pub(super) fn convo_wipe(&self) {
        *lock(&self.convo.seen) = Seen::default();
        self.convo_clear();
    }

    pub(super) fn convo_command(self: &Arc<Self>, c: ConvoCommand) {
        match c {
            ConvoCommand::MentionsOpen => {
                self.convo.open.store(true, Ordering::SeqCst);
                self.convo.bump();
                self.convo_load_cached();
                (self.on_change)();
            }
            ConvoCommand::MentionsClose => {
                self.convo.open.store(false, Ordering::SeqCst);
                self.convo.bump();
                (self.on_change)();
            }
            ConvoCommand::MentionsSeen {
                account,
                conversation,
            } => self.mentions_seen(&account, &conversation),
            ConvoCommand::Pin {
                account,
                conversation,
                message,
            } => self.convo_pin(&account, &conversation, &message, true),
            ConvoCommand::Unpin {
                account,
                conversation,
                message,
            } => self.convo_pin(&account, &conversation, &message, false),
            ConvoCommand::PinsLoad {
                account,
                conversation,
            } => self.convo_pins_load(&account, &conversation),
            ConvoCommand::ThreadOpen {
                account,
                conversation,
                root,
            } => self.convo_thread_open(&account, &conversation, &root),
            ConvoCommand::ThreadClose => self.convo_thread_close(),
            ConvoCommand::SendInThread {
                account,
                conversation,
                root,
                text,
                picked_json,
            } => self.convo_send_in_thread(&account, &conversation, &root, &text, &picked_json),
            ConvoCommand::PollCreate {
                account,
                conversation,
                question,
                options,
                multiple,
            } => self.convo_poll_create(&account, &conversation, &question, &options, multiple),
            ConvoCommand::PollVote {
                account,
                conversation,
                message,
                options,
            } => self.convo_poll_vote(&account, &conversation, &message, &options),
            ConvoCommand::PollClose {
                account,
                conversation,
                message,
            } => self.convo_poll_close(&account, &conversation, &message),
        }
    }

    /// Something the interface shows changed.
    pub(super) fn convo_changed(&self) {
        self.convo.bump();
        (self.on_change)();
    }

    fn mentions_seen(&self, account: &str, conversation: &str) {
        let accounts: Vec<String> = if account.is_empty() {
            self.read(State::keys)
        } else {
            vec![account.to_string()]
        };
        // Up to the newest mention there is, not the clock: a mention that arrives later is
        // unseen, also when this computer's clock was ahead (the mark is kept and never goes back).
        let mut moved = false;
        {
            let log = lock(&self.convo.log);
            let mut seen = lock(&self.convo.seen);
            for a in &accounts {
                let newest = log
                    .entries()
                    .iter()
                    .filter(|e| {
                        e.account == *a
                            && (conversation.is_empty() || e.conversation == conversation)
                    })
                    .map(|e| e.sent_ms)
                    .max();
                if let Some(up_to) = newest {
                    moved |= seen.mark(a, conversation, up_to);
                }
            }
        }
        if moved {
            self.convo.save_seen();
            self.convo.bump();
            (self.on_change)();
        }
    }

    /// Reads the mentions the cache holds into the list (off the runtime's threads).
    pub(super) fn convo_load_cached(self: &Arc<Self>) {
        let Some(w) = self.cache.clone() else { return };
        let (inner, keys) = (self.clone(), self.read(State::keys));
        self.rt.spawn_blocking(move || {
            let mut added = false;
            for k in keys {
                for m in w.cache.mentions(&k, FROM_CACHE) {
                    added |= lock(&inner.convo.log).note(entry_of(&k, &m));
                }
            }
            if added {
                inner.convo.bump();
                (inner.on_change)();
            }
        });
    }

    /// What the `Convo` singleton shows now.
    pub(super) fn convo_view(&self) -> ConvoView {
        // While the panic lock is on the interface gets no titles, names or texts.
        if self.is_locked() {
            return ConvoView {
                revision: self.convo.revision.load(Ordering::SeqCst),
                mentions_count: 0,
                mentions_json: "[]".to_string(),
                pinned_json: ops::Pins::default().json(),
                thread_json: String::new(),
            };
        }
        let focus = self.notify_focus_rules();
        let line = |s: &State, account: &str, conv: &str| -> Option<ConvLine> {
            let (title, muted, area) = s.convo_line(account, conv)?;
            let key = crate::core::state::conv_key(account, conv);
            let held = focus
                .as_ref()
                .is_some_and(|f| f.blocks(account, &area, &key, false));
            Some(ConvLine {
                title,
                quiet: muted || held,
            })
        };
        let log = lock(&self.convo.log);
        let seen = lock(&self.convo.seen);
        let count = self.read(|s| mentions::badge(&log, &seen, &|a, c| line(s, a, c)));
        let json = if self.convo.open.load(Ordering::SeqCst) {
            self.read(|s| {
                mentions::groups_json(&log, &seen, &|a, c| line(s, a, c), &|a| s.account_card(a))
            })
        } else {
            "[]".to_string()
        };
        ConvoView {
            revision: self.convo.revision.load(Ordering::SeqCst),
            mentions_count: i32::try_from(count).unwrap_or(i32::MAX),
            mentions_json: json,
            pinned_json: lock(&self.convo.pins).json(),
            thread_json: self.convo_thread_view(),
        }
    }
}
