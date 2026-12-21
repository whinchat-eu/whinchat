//! What the local AI features read of the state: the messages of a shown conversation (for a
//! translation or a summary the person asked for), the interface language, and the rows of the
//! data sheet for the two flows of the AI features.

use super::{Msg, State};
use crate::core::markdown;
use crate::core::rows::SheetRow;

/// One shown message, as plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiMsg {
    pub id: String,
    pub sender: String,
    pub text: String,
    pub sent_at_ms: i64,
    pub from_me: bool,
}

fn plain(m: &Msg) -> Option<AiMsg> {
    if m.deleted || m.pending || m.failed {
        return None;
    }
    let text = markdown::strip(&m.text);
    (!text.trim().is_empty()).then(|| AiMsg {
        id: m.id.clone(),
        sender: m.sender.clone(),
        text,
        sent_at_ms: m.sent_at_ms,
        from_me: m.from_me,
    })
}

impl State {
    /// The messages of the conversation (`account`, `conversation`) when it is the one shown in
    /// a pane, oldest first; `None` otherwise (the AI features never read a conversation that
    /// is not open).
    pub fn ai_messages(&self, account: &str, conversation: &str) -> Option<Vec<AiMsg>> {
        let is = |s: &super::Selected| s.account == account && s.id.0 == conversation;
        let list = match (&self.selected, &self.second) {
            (Some(s), _) if is(s) => &self.messages,
            (_, Some(p)) if is(&p.sel) => &p.messages,
            _ => {
                &self
                    .wins
                    .list
                    .iter()
                    .find(|w| is(&w.pane.sel))?
                    .pane
                    .messages
            }
        };
        Some(list.iter().filter_map(plain).collect())
    }

    /// The interface language (`en`, `de`, `fr`).
    pub fn ai_language(&self) -> String {
        self.language.clone()
    }

    /// The data sheet rows of the AI flows (see `hub/ai.rs`).
    pub fn set_ai_sheet(&mut self, rows: Vec<SheetRow>) {
        self.extra.ai_sheet = rows;
    }
}
