//! The state side of the panic lock: what shows message content is emptied; what the person had
//! open is remembered so that the unlock can open it again.

use super::State;
use super::keys::MembersView;

/// What the person had open when the lock came.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Open {
    /// Account and conversation of the first pane.
    pub first: Option<(String, String)>,
    /// Account and conversation of the second pane.
    pub second: Option<(String, String)>,
    /// Account and conversation of every window of its own.
    pub windows: Vec<(String, String)>,
}

impl State {
    /// Empties the message lists of both panes, the search result, the people of the open
    /// conversation, the preview pictures and the people found for a mention. The conversation
    /// list stays (titles and previews are hidden by the core's accessors while locked).
    pub fn lock_clear(&mut self) -> Open {
        let open = Open {
            first: self
                .selected
                .as_ref()
                .map(|s| (s.account.clone(), s.id.0.clone())),
            second: self
                .second
                .as_ref()
                .map(|p| (p.sel.account.clone(), p.sel.id.0.clone())),
            windows: self.win_open_list(),
        };
        self.messages = Vec::new();
        if let Some(p) = self.second.as_mut() {
            p.messages = Vec::new();
        }
        self.win_clear_messages();
        // The windows are hidden: nobody works in one, so nothing there counts as read.
        self.wins.focus = None;
        self.cache_ui.search_json = String::new();
        self.begin_conv_search("", &[]);
        self.cache_ui.jump = String::new();
        self.members = MembersView::default();
        self.forget_previews_and_people();
        self.revision += 1;
        open
    }
}
