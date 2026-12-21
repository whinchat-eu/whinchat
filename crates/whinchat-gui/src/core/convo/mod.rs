//! The conversation features: the "@ me" list, pinned messages, threads and polls.
//!
//! This is the Qt-free part (what the person asks for, what the interface shows); the hub's
//! side is `hub/convo.rs`, the state's side `state/convo.rs`. See `docs/conversations.md`.

pub mod mentions;

use std::path::PathBuf;

/// The file of the seen marks of the "@ me" list, for `delete_all`.
pub fn files_of(drafts: &Option<PathBuf>) -> Vec<PathBuf> {
    mentions::seen_file(drafts).into_iter().collect()
}

/// The most options a list from the interface may hold (a poll has at most ten).
const MAX_TEXTS: usize = 32;
/// The longest text of such a list, in characters.
const MAX_TEXT_CHARS: usize = 400;

/// A JSON array of texts as the interface hands it over; anything else is an empty list, an
/// over-long list or text is cut.
pub fn texts_of(json: &str) -> Vec<String> {
    if json.len() > 64 * 1024 {
        return Vec::new();
    }
    serde_json::from_str::<Vec<String>>(json)
        .unwrap_or_default()
        .into_iter()
        .take(MAX_TEXTS)
        .map(|t| t.chars().take(MAX_TEXT_CHARS).collect())
        .collect()
}

/// A user action of the conversation features. Accounts and conversations are the ids of the
/// models; every action checks the capability of the account again, so a call from a hidden
/// control does nothing the backend did not offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvoCommand {
    /// The "@ me" view is shown: fills the list from the message cache and starts to count.
    MentionsOpen,
    /// The "@ me" view is closed.
    MentionsClose,
    /// Marks mentions as seen: of one conversation, of an account (`conversation` empty), or
    /// of every account (`account` empty).
    MentionsSeen {
        account: String,
        conversation: String,
    },
    /// Pins a message (`Capabilities::pins`).
    Pin {
        account: String,
        conversation: String,
        message: String,
    },
    Unpin {
        account: String,
        conversation: String,
        message: String,
    },
    /// Fetches the pinned messages of a conversation again.
    PinsLoad {
        account: String,
        conversation: String,
    },
    /// Shows the thread of a root message in the side panel (`Capabilities::threads`).
    ThreadOpen {
        account: String,
        conversation: String,
        root: String,
    },
    ThreadClose,
    /// Sends a message into the open thread of `root`; `picked_json` are the people picked
    /// for mentions, as in `MessageCommand::Send`.
    SendInThread {
        account: String,
        conversation: String,
        root: String,
        text: String,
        picked_json: String,
    },
    /// Creates a poll (`Capabilities::polls`).
    PollCreate {
        account: String,
        conversation: String,
        question: String,
        options: Vec<String>,
        multiple: bool,
    },
    /// Sets the own vote on a poll to exactly `options` (ids of the poll's options).
    PollVote {
        account: String,
        conversation: String,
        message: String,
        options: Vec<String>,
    },
    PollClose {
        account: String,
        conversation: String,
        message: String,
    },
}

/// What the `Convo` singleton shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConvoView {
    /// Grows whenever something here changed.
    pub revision: i32,
    /// The unseen mentions in conversations that are not muted or held back by a focus
    /// profile: the badge.
    pub mentions_count: i32,
    /// The groups of the "@ me" view (`mentions::groups_json`); `"[]"` while it is closed.
    pub mentions_json: String,
    /// `[{id, sender, preview, sentAtMs}]`: the pinned messages of the open conversation,
    /// oldest pin first; `"[]"` for none.
    pub pinned_json: String,
    /// `{accountId, convId, root, messages}`: the thread in the side panel; `""` for none.
    pub thread_json: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_of_takes_a_list_of_texts_and_nothing_else() {
        assert_eq!(texts_of(r#"["a","b"]"#), ["a", "b"]);
        for bad in ["", "x", "{}", "[1]", r#"["a",null]"#, "[", "null"] {
            assert!(texts_of(bad).is_empty(), "{bad}");
        }
        assert!(texts_of(&format!("[\"{}\"]", "x".repeat(70_000))).is_empty());
        let long = format!("[\"{}\"]", "ä".repeat(1000));
        assert_eq!(texts_of(&long)[0].chars().count(), MAX_TEXT_CHARS);
        let many = format!("[{}]", vec!["\"x\""; 100].join(","));
        assert_eq!(texts_of(&many).len(), MAX_TEXTS);
    }
}
