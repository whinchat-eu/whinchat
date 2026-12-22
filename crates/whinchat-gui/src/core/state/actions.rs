//! The state side of the message actions: what a message row carries besides
//! its text (quote, reactions, files, mentions), the answers of edit, delete and
//! react, what an account's backend offers, and the lookups the hub needs.

use serde_json::{Value, json};
use whinchat_protocol::{
    Attachment, AttachmentId, AttachmentKind, Capabilities, ConversationId, Mention, Reaction,
    sanitize_filename,
};

use super::{Msg, State, conv_key};
use crate::core::mention::{self, Picked};
use crate::core::rows::MsgRow;

/// The reactions Teams knows (the backend's own list, `docs/backend-contract.md`).
/// A Nextcloud server names its list at run time; the interface does not know it
/// and shows the server's refusal.
const TEAMS_REACTIONS: [&str; 6] = [
    "\u{1F44D}",
    "\u{2764}",
    "\u{1F606}",
    "\u{1F62E}",
    "\u{1F622}",
    "\u{1F620}",
];

/// The fixed list of reactions of a backend, `None` when it has no fixed list.
pub fn reaction_set(backend: &str) -> Option<&'static [&'static str]> {
    (backend == "corp").then_some(&TEAMS_REACTIONS[..])
}

pub fn kind_name(k: AttachmentKind) -> &'static str {
    match k {
        AttachmentKind::Image => "image",
        AttachmentKind::Video => "video",
        AttachmentKind::Audio => "audio",
        AttachmentKind::Document => "document",
        _ => "other",
    }
}

/// The quote, reactions, files and mentions of `m` as the JSON roles of the row.
pub(super) fn fill_row(mut row: MsgRow, m: &Msg) -> MsgRow {
    row.html = m.html.clone();
    row.plain = m.plain.clone();
    row.edited = m.edited;
    row.deleted = m.deleted;
    row.reply_json = m.reply.as_ref().map_or_else(String::new, |r| {
        json!({
            "id": r.id.0,
            "sender": r.sender_name.clone().unwrap_or_default(),
            "preview": r.preview.clone().unwrap_or_default(),
        })
        .to_string()
    });
    // The common message has neither: the same text as the general case gives, without building it.
    row.reactions_json = if m.reactions.is_empty() {
        "[]".to_string()
    } else {
        Value::Array(
            m.reactions
                .iter()
                .filter(|r| r.count > 0 || r.mine)
                .map(|r| json!({"emoji": r.emoji, "count": r.count, "mine": r.mine}))
                .collect(),
        )
        .to_string()
    };
    row.attachments_json = if m.attachments.is_empty() {
        "[]".to_string()
    } else {
        Value::Array(m.attachments.iter().map(attachment_json).collect()).to_string()
    };
    row.mentions_json =
        serde_json::to_string(&mention::picked_of(&m.text, &m.mentions)).unwrap_or_default();
    row
}

fn attachment_json(a: &Attachment) -> Value {
    json!({
        "id": a.id.0,
        // What a peer sent is shown cleaned: no direction marks, no folders.
        "name": sanitize_filename(&a.name),
        "size": a.size.and_then(|s| i64::try_from(s).ok()).unwrap_or(-1),
        "mime": a.mime,
        "kind": kind_name(a.kind),
        "thumb": a.thumbnail_available,
        // A voice note: played in the app (docs/media.md).
        "voice": super::is_voice(a.kind, &a.mime, &a.name),
    })
}

impl State {
    /// Runs `f` on every shown list of the conversation (both panes may show it).
    fn each_list(&mut self, key: &str, conversation: &ConversationId, mut f: impl FnMut(&mut Msg)) {
        let ck = conv_key(key, &conversation.0);
        if self.selected.as_ref().is_some_and(|s| s.key == ck) {
            self.messages.iter_mut().for_each(&mut f);
        }
        if let Some(p) = self.second.as_mut().filter(|p| p.sel.key == ck) {
            p.messages.iter_mut().for_each(&mut f);
        }
        if let Some(w) = self.win_by_key_mut(&ck) {
            w.pane.messages.iter_mut().for_each(&mut f);
        }
    }

    pub fn set_reactions(
        &mut self,
        key: &str,
        conversation: &ConversationId,
        id: &str,
        reactions: Vec<Reaction>,
    ) {
        self.each_list(key, conversation, |m| {
            if m.id == id {
                m.reactions.clone_from(&reactions);
            }
        });
    }

    /// The own reaction as it will be once the service confirms it; the event
    /// that follows replaces the list.
    pub fn react_local(
        &mut self,
        key: &str,
        conversation: &ConversationId,
        id: &str,
        emoji: &str,
        add: bool,
    ) {
        self.each_list(key, conversation, |m| {
            if m.id != id {
                return;
            }
            match m.reactions.iter_mut().find(|r| r.emoji == emoji) {
                Some(r) if add && !r.mine => {
                    r.mine = true;
                    r.count += 1;
                }
                Some(r) if !add && r.mine => {
                    r.mine = false;
                    r.count = r.count.saturating_sub(1);
                }
                None if add => m.reactions.push(Reaction {
                    emoji: emoji.to_string(),
                    count: 1,
                    mine: true,
                }),
                _ => {}
            }
            m.reactions.retain(|r| r.count > 0 || r.mine);
        });
    }

    /// An own message after a successful edit.
    pub fn edit_local(
        &mut self,
        key: &str,
        conversation: &ConversationId,
        id: &str,
        text: &str,
        mentions: &[Mention],
    ) {
        let (html, plain) = super::html_and_plain(text, mentions);
        self.each_list(key, conversation, |m| {
            if m.id == id {
                m.text = text.to_string();
                m.html.clone_from(&html);
                m.plain.clone_from(&plain);
                m.mentions = mentions.to_vec();
                m.edited = true;
            }
        });
    }

    /// The text and the picked people of a shown message, to edit it.
    pub fn text_for_edit(
        &self,
        key: &str,
        conversation: &str,
        id: &str,
    ) -> Option<(String, Vec<Picked>)> {
        let ck = conv_key(key, conversation);
        let list = if self.selected.as_ref().is_some_and(|s| s.key == ck) {
            &self.messages
        } else if let Some(w) = self.win_by_key(&ck) {
            &w.pane.messages
        } else {
            &self.second.as_ref().filter(|p| p.sel.key == ck)?.messages
        };
        let m = list.iter().find(|m| m.id == id)?;
        Some((m.text.clone(), mention::picked_of(&m.text, &m.mentions)))
    }

    /// The file `attachment` of a shown message.
    pub fn attachment_of(
        &self,
        key: &str,
        conversation: &str,
        message: &str,
        attachment: &str,
    ) -> Option<Attachment> {
        let ck = conv_key(key, conversation);
        let list = if self.selected.as_ref().is_some_and(|s| s.key == ck) {
            &self.messages
        } else if let Some(w) = self.win_by_key(&ck) {
            &w.pane.messages
        } else {
            &self.second.as_ref().filter(|p| p.sel.key == ck)?.messages
        };
        list.iter()
            .find(|m| m.id == message)?
            .attachments
            .iter()
            .find(|a| a.id == AttachmentId(attachment.to_string()))
            .cloned()
    }

    /// An own message that was deleted at the service: it leaves the shown history.
    pub fn remove_message(&mut self, key: &str, conversation: &ConversationId, id: &str) {
        self.apply_delete(key, conversation, id);
    }

    /// Whether the message is an own, confirmed one (the only kind that is edited
    /// or deleted).
    pub fn is_own_confirmed(&self, key: &str, conversation: &str, id: &str) -> bool {
        self.own_confirmed(key, conversation, id).is_some()
    }

    /// An own, confirmed message whose text can be edited: not a poll, a voice note or a file
    /// without text.
    pub fn is_own_editable(&self, key: &str, conversation: &str, id: &str) -> bool {
        self.own_confirmed(key, conversation, id)
            .is_some_and(|m| !m.convo.no_edit)
    }

    fn own_confirmed(&self, key: &str, conversation: &str, id: &str) -> Option<&Msg> {
        let ck = conv_key(key, conversation);
        let list = if self.selected.as_ref().is_some_and(|s| s.key == ck) {
            &self.messages
        } else if let Some(p) = self.second.as_ref().filter(|p| p.sel.key == ck) {
            &p.messages
        } else {
            &self.win_by_key(&ck)?.pane.messages
        };
        list.iter()
            .find(|m| m.id == id && m.from_me && !m.is_local() && !m.deleted)
    }

    /// What the backend of the account offers now.
    pub fn caps_of(&self, key: &str) -> Option<Capabilities> {
        self.slot(key).map(|s| s.caps)
    }

    /// The backend's capabilities changed (Talk learns them from the server).
    pub fn set_caps(&mut self, key: &str, caps: Capabilities) {
        if let Some(s) = self.slot_mut(key) {
            s.caps = caps;
        }
    }

    /// The backend id and the profile of an account.
    pub fn backend_of(&self, key: &str) -> Option<(String, String)> {
        self.slot(key)
            .map(|s| (s.meta.backend.clone(), s.meta.profile.clone()))
    }

    /// Shows an error by its text key (the ones of the actions have their own).
    pub fn set_error_key(&mut self, key: &'static str) {
        self.error = key;
        self.error_ctx = "";
    }

    /// What every account's backend offers, as JSON for QML: `{accountId: {...}}`.
    ///
    /// `calls` is whether this program can carry a call at all; without an engine every call
    /// capability is reported as off, so no call button appears for a backend that offers calls.
    pub fn caps_json(&self, calls: bool) -> String {
        let mut out = serde_json::Map::new();
        for s in &self.slots {
            let c = s.caps;
            // The backends show these only when the interface may use them: a
            // blocked account or one whose host process is down does nothing.
            out.insert(
                s.meta.id.clone(),
                json!({
                    "replies": c.replies,
                    "mentions": c.mentions,
                    "peopleSearch": c.people_search,
                    "edit": c.edit_messages,
                    "delete": c.delete_messages,
                    "reactions": c.reactions,
                    "attachments": c.attachments,
                    "verification": c.device_verification,
                    "maxAttachmentBytes": c.max_attachment_bytes,
                    "voiceMessages": c.voice_messages,
                    "richText": rich_text_json(&c.rich_text),
                    "reactionSet": reaction_set(&s.meta.backend),
                    "muteChats": c.mute_chats,
                    "markUnread": c.mark_unread,
                    "threads": c.threads, "pins": c.pins, "polls": c.polls,
                    "callAudio": calls && c.call_audio, "callVideo": calls && c.call_video,
                    "callScreenShare": calls && c.call_screen_share, "callGroup": calls && c.call_group,
                    "callSecurity": call_security_name(c.call_security),
                }),
            );
        }
        Value::Object(out).to_string()
    }
}

/// The protection a backend's calls can reach, for QML.
fn call_security_name(s: whinchat_protocol::CallSecurity) -> &'static str {
    match s {
        whinchat_protocol::CallSecurity::EndToEnd => "end_to_end",
        whinchat_protocol::CallSecurity::TransportOnly => "transport",
        _ => "none",
    }
}

/// The formatting a backend shows, for QML: `{bold, italic, ..., codeBlock, ...}`.
fn rich_text_json(r: &whinchat_protocol::RichText) -> Value {
    json!({
        "bold": r.bold, "italic": r.italic, "underline": r.underline, "strike": r.strike,
        "code": r.code, "codeBlock": r.code_block, "quote": r.quote, "lists": r.lists,
        "links": r.links, "color": r.color, "headings": r.headings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_carries_the_quote_the_reactions_and_the_cleaned_file_names() {
        let m = Msg {
            id: "m1".into(),
            text: "hi".into(),
            reactions: vec![
                Reaction {
                    emoji: "\u{1F44D}".into(),
                    count: 2,
                    mine: true,
                },
                Reaction {
                    emoji: "x".into(),
                    count: 0,
                    mine: false,
                },
            ],
            attachments: vec![Attachment {
                id: AttachmentId("a1".into()),
                name: "../evil\u{202E}name.png".into(),
                size: Some(12),
                kind: AttachmentKind::Image,
                thumbnail_available: true,
                ..Attachment::default()
            }],
            ..Msg::default()
        };
        let row = fill_row(MsgRow::default(), &m);
        let reactions: Value = serde_json::from_str(&row.reactions_json).unwrap();
        assert_eq!(reactions.as_array().unwrap().len(), 1);
        let files: Value = serde_json::from_str(&row.attachments_json).unwrap();
        let name = files[0]["name"].as_str().unwrap();
        assert!(!name.contains('/') && !name.contains('\u{202E}'), "{name}");
        assert_eq!(
            (files[0]["size"].as_i64(), files[0]["thumb"].as_bool()),
            (Some(12), Some(true))
        );
        assert_eq!(row.reply_json, "");
    }

    #[test]
    fn teams_has_a_fixed_reaction_list_and_talk_has_none() {
        assert_eq!(reaction_set("corp").map(<[&str]>::len), Some(6));
        assert!(reaction_set("talk").is_none());
    }
}
