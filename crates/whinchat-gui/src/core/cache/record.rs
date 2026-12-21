//! The records of the cache, as they are serialised inside an encrypted frame.
//!
//! A record is one format byte (`FORMAT`) and a JSON object with a `t` tag.
//! Unknown tags, unknown fields and other format bytes are skipped by the
//! reader, so a later version can add record kinds (drafts) without breaking
//! an older one. No attachment bytes and no thumbnails are ever stored.

use serde::{Deserialize, Serialize};
use whinchat_protocol::{
    Conversation, ConversationId, ConversationKind, Message, MessageId, Sender,
};

/// The format byte in front of every record.
pub const FORMAT: u8 = 1;

/// A message as the cache keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedMsg {
    pub id: String,
    pub conv: String,
    pub sender: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_id: Option<String>,
    pub text: String,
    /// When it was sent, ms since the epoch; 0 when the service gave no time.
    pub sent_ms: i64,
    /// When the cache first saw it.
    pub seen_ms: i64,
    /// Names of the attached files (never their bytes).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    #[serde(default)]
    pub from_me: bool,
    #[serde(default)]
    pub edited: bool,
    /// The service said the message mentions the account (the "@ me" view reads this).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mentions_me: bool,
}

impl CachedMsg {
    pub fn from_message(m: &Message, seen_ms: i64) -> Self {
        Self {
            id: m.id.0.clone(),
            conv: m.conversation.0.clone(),
            sender: m.sender.name.clone(),
            sender_id: m.sender.id.as_ref().map(|i| i.0.clone()),
            text: m.text.clone(),
            sent_ms: m.sent_at_ms.unwrap_or(0).max(0),
            seen_ms,
            attachments: m.attachments.clone(),
            from_me: m.from_me,
            edited: m.edited,
            mentions_me: m.mentions_me && !m.from_me,
        }
    }

    pub fn to_message(&self) -> Message {
        Message {
            id: MessageId(self.id.clone()),
            conversation: ConversationId(self.conv.clone()),
            sender: Sender {
                id: self.sender_id.clone().map(whinchat_protocol::AccountId),
                name: self.sender.clone(),
            },
            text: self.text.clone(),
            sent_at_ms: (self.sent_ms > 0).then_some(self.sent_ms),
            attachments: self.attachments.clone(),
            from_me: self.from_me,
            edited: self.edited,
            mentions_me: self.mentions_me,
            ..Message::default()
        }
    }

    /// The time that orders and ages it: the sent time, else when it was seen.
    pub fn time(&self) -> i64 {
        if self.sent_ms > 0 {
            self.sent_ms
        } else {
            self.seen_ms
        }
    }

    /// Whether two versions differ in anything the cache keeps (`seen_ms` aside).
    pub fn same_content(&self, o: &Self) -> bool {
        self.id == o.id
            && self.conv == o.conv
            && self.sender == o.sender
            && self.sender_id == o.sender_id
            && self.text == o.text
            && self.sent_ms == o.sent_ms
            && self.attachments == o.attachments
            && self.from_me == o.from_me
            && self.edited == o.edited
            && self.mentions_me == o.mentions_me
    }
}

/// A conversation as the cache keeps it (for the offline list).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvMeta {
    pub id: String,
    pub title: String,
    pub kind: String,
    #[serde(default)]
    pub last_activity_ms: Option<i64>,
    #[serde(default)]
    pub preview: Option<String>,
    #[serde(default)]
    pub muted: bool,
}

fn kind_name(k: ConversationKind) -> &'static str {
    match k {
        ConversationKind::Direct => "direct",
        ConversationKind::Channel => "channel",
        ConversationKind::Notes => "notes",
        _ => "group",
    }
}

fn kind_of(name: &str) -> ConversationKind {
    match name {
        "direct" => ConversationKind::Direct,
        "channel" => ConversationKind::Channel,
        "notes" => ConversationKind::Notes,
        _ => ConversationKind::Group,
    }
}

impl ConvMeta {
    pub fn from_conversation(c: &Conversation) -> Self {
        Self {
            id: c.id.0.clone(),
            title: c.title.clone(),
            kind: kind_name(c.kind).to_string(),
            last_activity_ms: c.last_activity_ms,
            preview: c.preview.clone(),
            muted: c.muted,
        }
    }

    /// Unread counts are not cached: an offline list shows none.
    pub fn to_conversation(&self) -> Conversation {
        Conversation {
            id: ConversationId(self.id.clone()),
            title: self.title.clone(),
            kind: kind_of(&self.kind),
            last_activity_ms: self.last_activity_ms,
            preview: self.preview.clone(),
            muted: self.muted,
            unread: 0,
        }
    }
}

/// One record of the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum Rec {
    /// Conversations that are new or changed.
    #[serde(rename = "convs")]
    Convs { list: Vec<ConvMeta> },
    /// Messages that are new or changed (the latest record of an id wins).
    #[serde(rename = "msgs")]
    Msgs { list: Vec<CachedMsg> },
    /// One message was deleted.
    #[serde(rename = "del")]
    Del { conv: String, id: String },
    /// A conversation and its messages are gone.
    #[serde(rename = "delconv")]
    DelConv { conv: String },
    /// Every message older than this time is gone (retention, memory bound).
    #[serde(rename = "prune")]
    Prune { before_ms: i64 },
}

/// The most a record may hold when read back (a bound for the decoder).
pub const MAX_PLAIN: usize = 4 * 1024 * 1024;

impl Rec {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![FORMAT];
        // Serialising plain data cannot fail.
        serde_json::to_writer(&mut out, self).expect("a record serialises");
        out
    }

    /// `None` for another format, an unknown kind or broken JSON.
    pub fn decode(plain: &[u8]) -> Option<Self> {
        let (&format, json) = plain.split_first()?;
        if format != FORMAT || json.len() > MAX_PLAIN {
            return None;
        }
        serde_json::from_slice(json).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn msg(id: &str, conv: &str, text: &str, sent: i64) -> CachedMsg {
        CachedMsg {
            id: id.into(),
            conv: conv.into(),
            sender: "Ada".into(),
            sender_id: None,
            text: text.into(),
            sent_ms: sent,
            seen_ms: sent,
            attachments: vec![],
            from_me: false,
            edited: false,
            mentions_me: false,
        }
    }

    #[test]
    fn a_record_survives_encode_and_decode() {
        let r = Rec::Msgs {
            list: vec![msg("1", "c", "hello ä", 5)],
        };
        assert_eq!(Rec::decode(&r.encode()), Some(r));
    }

    #[test]
    fn other_formats_unknown_kinds_and_garbage_are_skipped() {
        assert_eq!(Rec::decode(&[]), None);
        assert_eq!(Rec::decode(b"\x02{\"t\":\"prune\",\"before_ms\":1}"), None);
        assert_eq!(Rec::decode(b"\x01{\"t\":\"draft\",\"x\":1}"), None);
        assert_eq!(Rec::decode(b"\x01not json"), None);
        // Unknown fields are ignored.
        assert!(Rec::decode(b"\x01{\"t\":\"prune\",\"before_ms\":1,\"later\":true}").is_some());
    }

    #[test]
    fn a_message_round_trips_through_the_protocol_type() {
        let mut m = msg("1", "c", "text", 7);
        m.attachments = vec!["a.pdf".into()];
        let back = CachedMsg::from_message(&m.to_message(), 7);
        assert_eq!(back, m);
    }
}
