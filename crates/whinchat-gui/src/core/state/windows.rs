//! Chats in windows of their own (docs/windows.md). Each window holds one conversation with its
//! own history, like the second pane of the split view; the unread counters, the drafts and
//! the backends are shared with the main window. A conversation is in one place only: opening
//! it in a window takes it out of the panes of the main window, and choosing it in the list
//! of the main window brings its window to the front.

use serde_json::{Value, json};

use super::{AccState, Msg, Pane, SelectJob, Selected, State, conv_key};
use crate::core::rows::MsgRow;
use crate::core::winprefs::{Geometry, MAX_WINDOWS};
use whinchat_protocol::ConversationId;

pub(super) struct Detached {
    pub id: u32,
    pub pane: Pane,
    pub geometry: Option<Geometry>,
}

#[derive(Default)]
pub(super) struct Windows {
    pub list: Vec<Detached>,
    next: u32,
    /// The window the person works in now, if it is one of these.
    pub focus: Option<u32>,
    /// A window to bring to the front: its id and a counter that grows with each request.
    raise: (u32, u64),
}

/// What opening a window came to.
#[derive(Debug, PartialEq, Eq)]
pub enum WinOpen {
    /// A new window; the history has to be loaded.
    Opened(u32),
    /// The conversation had a window already; it is asked to come to the front.
    Exists(u32),
    /// Unknown or blocked conversation, or too many windows.
    Refused,
}

impl State {
    pub(super) fn win_by_key(&self, ck: &str) -> Option<&Detached> {
        self.wins.list.iter().find(|w| w.pane.sel.key == ck)
    }

    pub(super) fn win_by_key_mut(&mut self, ck: &str) -> Option<&mut Detached> {
        self.wins.list.iter_mut().find(|w| w.pane.sel.key == ck)
    }

    pub(super) fn win_messages_mut(
        &mut self,
        account: &str,
        conversation: &ConversationId,
    ) -> Option<&mut Vec<Msg>> {
        self.win_by_key_mut(&conv_key(account, &conversation.0))
            .map(|w| &mut w.pane.messages)
    }

    pub fn window_id_of(&self, account: &str, conversation: &str) -> Option<u32> {
        self.win_by_key(&conv_key(account, conversation))
            .map(|w| w.id)
    }

    /// Opens the conversation in a window of its own. It is not the one worked in until the
    /// window says so (`window_focus`): a window manager may keep it in the background, and
    /// then nothing there was read.
    pub fn window_open(
        &mut self,
        account: &str,
        conversation: &str,
        geometry: Option<Geometry>,
    ) -> (WinOpen, Option<SelectJob>) {
        let key = conv_key(account, conversation);
        if let Some(id) = self.win_by_key(&key).map(|w| w.id) {
            self.window_raise(id);
            return (WinOpen::Exists(id), None);
        }
        let Some(slot) = self
            .slot(account)
            .filter(|s| s.state != AccState::Blocked)
            .filter(|_| self.wins.list.len() < MAX_WINDOWS)
        else {
            return (WinOpen::Refused, None);
        };
        let Some(conv) = slot.conversations.iter().find(|c| c.id.0 == conversation) else {
            return (WinOpen::Refused, None);
        };
        let (id, title) = (conv.id.clone(), self.display_title(conv));
        let job = SelectJob {
            account_key: account.to_string(),
            account: slot.account.id.clone(),
            conversation: id.clone(),
        };
        // The conversation moves over from the panes of the main window.
        if self.selected.as_ref().is_some_and(|s| s.key == key) {
            self.deselect();
            self.focus = 0;
        }
        if self.second.as_ref().is_some_and(|p| p.sel.key == key) {
            self.close_second();
        }
        self.reset_older(&key);
        self.wins.next += 1;
        let wid = self.wins.next;
        self.wins.list.push(Detached {
            id: wid,
            pane: Pane {
                sel: Selected {
                    account: account.to_string(),
                    id,
                    key,
                },
                title,
                messages: Vec::new(),
            },
            geometry,
        });
        (WinOpen::Opened(wid), Some(job))
    }

    /// Closes a window; `false` when there is none with this id.
    pub fn window_close(&mut self, id: u32) -> bool {
        let before = self.wins.list.len();
        self.wins.list.retain(|w| w.id != id);
        if self.wins.focus == Some(id) {
            self.wins.focus = None;
        }
        self.wins.list.len() != before
    }

    /// The conversation that a closed window showed, for the list of what was open.
    pub fn window_conversation(&self, id: u32) -> Option<(String, String)> {
        let w = self.wins.list.iter().find(|w| w.id == id)?;
        Some((w.pane.sel.account.clone(), w.pane.sel.id.0.clone()))
    }

    pub fn window_raise(&mut self, id: u32) {
        if self.wins.list.iter().any(|w| w.id == id) {
            self.wins.raise = (id, self.wins.raise.1 + 1);
        }
    }

    pub fn window_set_geometry(&mut self, id: u32, g: Geometry) -> Option<(String, String)> {
        let w = self.wins.list.iter_mut().find(|w| w.id == id)?;
        w.geometry = Some(g);
        Some((w.pane.sel.account.clone(), w.pane.sel.id.0.clone()))
    }

    /// The person works in window `id` (`on`), or left it. What the window shows counts as
    /// read from now on; the job says so to the backend when it had unread messages.
    pub fn window_focus(&mut self, id: u32, on: bool) -> Option<SelectJob> {
        if !on {
            if self.wins.focus == Some(id) {
                self.wins.focus = None;
            }
            return None;
        }
        // No window with this id (0: the main window): the person works in the main window.
        let Some(w) = self.wins.list.iter().find(|w| w.id == id) else {
            self.wins.focus = None;
            return None;
        };
        self.wins.focus = Some(id);
        let (account, conv, key) = (
            w.pane.sel.account.clone(),
            w.pane.sel.id.clone(),
            w.pane.sel.key.clone(),
        );
        self.unread.remove(&key)?;
        let slot = self.slot(&account)?;
        Some(SelectJob {
            account_key: account,
            account: slot.account.id.clone(),
            conversation: conv,
        })
    }

    /// Windows of an account that is blocked or gone close with it; returns their ids.
    pub(super) fn close_windows_of(&mut self, account: &str) -> Vec<u32> {
        let gone: Vec<u32> = self
            .wins
            .list
            .iter()
            .filter(|w| w.pane.sel.account == account)
            .map(|w| w.id)
            .collect();
        for id in &gone {
            self.window_close(*id);
        }
        gone
    }

    pub fn ui_restore_windows(&self) -> bool {
        self.ui.restore_windows
    }

    /// Whether the account has the conversation in its list.
    pub fn has_conversation(&self, account: &str, conversation: &str) -> bool {
        self.slot(account)
            .is_some_and(|s| s.conversations.iter().any(|c| c.id.0 == conversation))
    }

    /// Whether the conversation is shown in a window of its own that is not the one worked in.
    pub fn in_unfocused_window(&self, account: &str, conversation: &ConversationId) -> bool {
        let key = conv_key(account, &conversation.0);
        self.win_by_key(&key)
            .is_some_and(|w| self.wins.focus != Some(w.id))
    }

    /// Whether the person works in this conversation's window.
    pub(super) fn win_reading(&self, key: &str) -> Option<bool> {
        let id = self.wins.focus?;
        Some(self.win_by_key(key).is_some_and(|w| w.id == id))
    }

    pub fn window_message_rows(&self, id: u32) -> Vec<MsgRow> {
        let Some(w) = self.wins.list.iter().find(|w| w.id == id) else {
            return Vec::new();
        };
        let counts = super::convo::reply_counts(&w.pane.messages);
        w.pane
            .messages
            .iter()
            .map(|m| self.row_of(&w.pane.sel.key, m, &counts))
            .collect()
    }

    /// The windows the main window of QML builds its own windows from.
    pub fn windows_json(&self) -> Value {
        let list: Vec<Value> = self
            .wins
            .list
            .iter()
            .map(|w| {
                let mut v = self.pane_value(&w.pane);
                v["id"] = json!(w.id);
                v["geometry"] = w.geometry.map_or(Value::Null, Geometry::to_value);
                v
            })
            .collect();
        json!({
            "max": MAX_WINDOWS, "restore": self.ui.restore_windows, "windows": list,
            "raise": {"id": self.wins.raise.0, "n": self.wins.raise.1},
            "focused": self.wins.focus.unwrap_or(0),
        })
    }

    /// The conversations in windows, for the panic lock to open them again.
    pub(super) fn win_open_list(&self) -> Vec<(String, String)> {
        self.wins
            .list
            .iter()
            .map(|w| (w.pane.sel.account.clone(), w.pane.sel.id.0.clone()))
            .collect()
    }

    /// What every window shows is dropped (the panic lock); the windows stay.
    pub(super) fn win_clear_messages(&mut self) {
        for w in &mut self.wins.list {
            w.pane.messages = Vec::new();
        }
    }

    /// Titles follow the language (the notes chat has a translated one).
    pub(super) fn win_retitle(&mut self) {
        let titles: Vec<(u32, String)> = self
            .wins
            .list
            .iter()
            .filter_map(|w| {
                let slot = self.slot(&w.pane.sel.account)?;
                let c = slot.conversations.iter().find(|c| c.id == w.pane.sel.id)?;
                Some((w.id, self.display_title(c)))
            })
            .collect();
        for (id, title) in titles {
            if let Some(w) = self.wins.list.iter_mut().find(|w| w.id == id) {
                w.pane.title = title;
            }
        }
    }

    /// The histories the windows show of this account (see `history_jobs`).
    pub fn win_history_jobs(&self, key: &str) -> Vec<SelectJob> {
        let Some(slot) = self.slot(key) else {
            return Vec::new();
        };
        self.wins
            .list
            .iter()
            .filter(|w| w.pane.sel.account == key)
            .map(|w| SelectJob {
                account_key: key.to_string(),
                account: slot.account.id.clone(),
                conversation: w.pane.sel.id.clone(),
            })
            .collect()
    }
}
