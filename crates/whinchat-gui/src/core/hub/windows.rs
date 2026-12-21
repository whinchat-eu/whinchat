//! Detached chat windows (docs/windows.md): the commands, what the settings file remembers and
//! the restore at the start. The windows themselves live in `state/windows.rs`.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Inner, lock};
use crate::core::state::{State, WinOpen};
use crate::core::winprefs::Geometry;
use crate::core::{WindowCommand, WindowsView};

#[derive(Default)]
pub(super) struct WinHub {
    /// The program ends: windows closing now are not "closed by the person".
    quitting: AtomicBool,
    /// Conversations to open again as soon as their account has its list.
    pending: Mutex<Vec<(String, String)>>,
}

impl WinHub {
    /// At the start: what was open comes back when the person wants that.
    pub(super) fn new(restore: bool, open: Vec<(String, String)>) -> Self {
        Self {
            quitting: AtomicBool::new(false),
            pending: Mutex::new(if restore { open } else { Vec::new() }),
        }
    }
}

impl Inner {
    pub(super) fn windows_command(self: &Arc<Self>, c: WindowCommand) {
        match c {
            WindowCommand::Open {
                account,
                conversation,
            } => self.window_open(&account, &conversation),
            WindowCommand::Close(id) => self.window_close(id),
            WindowCommand::Focus { id, on } => {
                // Working in the chat takes its mark "unread" away, as opening it does.
                if on && let Some((a, c)) = self.read(|s| s.window_conversation(id)) {
                    self.comfort_read(&a, &c);
                }
                if let Some(job) = self.update(|s| s.window_focus(id, on)) {
                    self.notify_read(&job.account_key, &job.conversation.0);
                    let inner = self.clone();
                    self.spawn(async move {
                        if let Some(instance) = inner.instance(&job.account_key) {
                            let _ = instance.mark_read(&job.account, &job.conversation).await;
                        }
                    });
                }
            }
            WindowCommand::Geometry { id, x, y, w, h } => {
                let Some(g) = Geometry::checked(x.into(), y.into(), w.into(), h.into()) else {
                    return;
                };
                if let Some((account, conversation)) = self.update(|s| s.window_set_geometry(id, g))
                {
                    self.save_settings(|f| f.windows.set_geometry(&account, &conversation, g));
                }
            }
            WindowCommand::BeginQuit => self.win.quitting.store(true, Ordering::SeqCst),
        }
    }

    fn window_open(self: &Arc<Self>, account: &str, conversation: &str) {
        let geometry = lock(&self.saved).windows.geometry_of(account, conversation);
        let (opened, job) = self.update(|s| s.window_open(account, conversation, geometry));
        if opened == WinOpen::Refused {
            return;
        }
        if let WinOpen::Opened(_) = opened {
            self.save_settings(|f| f.windows.set_open(account, conversation, true));
        }
        if let Some(job) = job {
            self.load_history(job);
        }
    }

    fn window_close(self: &Arc<Self>, id: u32) {
        let gone = self.update(|s| {
            let conv = s.window_conversation(id);
            s.window_close(id);
            conv
        });
        if let Some((account, conversation)) = gone
            && !self.win.quitting.load(Ordering::SeqCst)
        {
            self.save_settings(|f| f.windows.set_open(&account, &conversation, false));
        }
    }

    /// An account has its conversations: the windows that waited for it open now.
    pub(super) fn windows_restore_pending(self: &Arc<Self>, key: &str) {
        let todo: Vec<(String, String)> = {
            let mut p = lock(&self.win.pending);
            let (mine, rest): (Vec<_>, Vec<_>) = p.drain(..).partition(|(a, _)| a == key);
            *p = rest;
            mine
        };
        for (account, conversation) in todo {
            let known = self.read(|s| s.has_conversation(&account, &conversation));
            if known {
                self.window_open(&account, &conversation);
            } else {
                // Gone at the service: no window, and it is not remembered as open.
                self.save_settings(|f| f.windows.set_open(&account, &conversation, false));
            }
        }
    }

    /// Without the choice to restore, the list of what was open is cleared at the start, so
    /// that it does not come back by surprise when the choice is switched on later.
    pub(super) fn windows_init(self: &Arc<Self>) {
        if !self.read(State::ui_restore_windows) && lock(&self.saved).windows.open_count() > 0 {
            self.save_settings(|f| f.windows.close_all());
        }
    }

    /// "Delete all local data": nothing waits to be restored.
    pub(super) fn windows_wipe(&self) {
        lock(&self.win.pending).clear();
    }

    pub(super) fn windows_forget_account(self: &Arc<Self>, key: &str) {
        lock(&self.win.pending).retain(|(a, _)| a != key);
        self.save_settings(|f| f.windows.forget_account(key));
    }

    pub(super) fn windows_view(&self) -> WindowsView {
        let locked = self.is_locked();
        self.read(|s| {
            let mut v = s.windows_json();
            if locked {
                // The windows stay (they are hidden); what names the chats does not show.
                for w in v["windows"].as_array_mut().into_iter().flatten() {
                    w["title"] = "".into();
                }
            }
            let ids: Vec<u64> = v["windows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|w| w["id"].as_u64())
                .collect();
            WindowsView {
                state_json: v.to_string(),
                ids_json: serde_json::to_string(&ids).unwrap_or_default(),
                focused: i32::try_from(v["focused"].as_u64().unwrap_or(0)).unwrap_or(0),
            }
        })
    }
}
