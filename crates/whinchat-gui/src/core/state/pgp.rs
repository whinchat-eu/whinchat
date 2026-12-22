//! The state's side of the OpenPGP messages: what a row shows of a message that holds an
//! OpenPGP block, and the conversation the composer is about.

// The texts name OpenPGP, GnuPG and the like; they are not code.
#![allow(clippy::doc_markdown)]

use std::sync::Arc;

use super::{Msg, State, markdown};
use crate::core::pgp::Pgp;

impl State {
    pub fn set_pgp(&mut self, pgp: Arc<Pgp>) {
        self.pgp = Some(pgp);
    }

    /// The message as it is shown (the plaintext in place of the block) and the JSON for
    /// its badge; `(None, "")` for a message that is shown as it is.
    pub(super) fn pgp_shown(&self, m: &Msg) -> (Option<Msg>, String) {
        let Some(view) = self.pgp.as_ref().and_then(|p| p.row_view(&m.text)) else {
            return (None, String::new());
        };
        let mut shown = m.clone();
        let rendered = markdown::render(&view.text, &[]);
        shown.html = rendered.html;
        shown.plain = rendered.plain;
        shown.text = view.text;
        shown.mentions.clear();
        (Some(shown), view.json)
    }

    /// The conversations on screen (the shown one and the second pane) with whether their
    /// newest messages were all encrypted.
    pub fn pgp_conversations(&self) -> Vec<(String, bool)> {
        let Some(pgp) = &self.pgp else {
            return Vec::new();
        };
        let hint = |messages: &[Msg]| {
            let texts: Vec<&str> = messages
                .iter()
                .rev()
                .filter(|m| !m.deleted && !m.pending)
                .take(5)
                .map(|m| m.text.as_str())
                .collect();
            texts.len() >= 2 && pgp.all_encrypted(&texts)
        };
        let mut out = Vec::new();
        if let Some(sel) = &self.selected {
            out.push((sel.key.clone(), hint(&self.messages)));
        }
        if let Some(p) = &self.second {
            out.push((p.sel.key.clone(), hint(&p.messages)));
        }
        for w in &self.wins.list {
            out.push((w.pane.sel.key.clone(), hint(&w.pane.messages)));
        }
        out
    }
}
