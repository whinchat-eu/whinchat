// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The objects of the REST API v4 (and of the WebSocket events, which carry the same
//! ones) and their conversion to the types of `whinchat-protocol`. Everything here is
//! pure: it reads what the server sent, never fails on a field that is missing, and is
//! what the fuzz target `mm_events` feeds.

use std::collections::HashMap;

use serde::{Deserialize, Deserializer};
use serde_json::Value;
use whinchat_protocol::{
    Attachment, AttachmentId, AttachmentKind, Conversation, ConversationId, ConversationKind,
    Mention, Message, MessageId, Presence, Reaction, Sender, sanitize_filename,
};

/// The most different reactions, mentions and files one message keeps; more are dropped.
const MAX_ITEMS: usize = 100;

/// `null` is as good as missing.
fn nn<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Option::<T>::deserialize(d).map(Option::unwrap_or_default)
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct User {
    pub id: String,
    pub username: String,
    pub nickname: String,
    pub first_name: String,
    pub last_name: String,
    pub delete_at: i64,
}

impl User {
    /// What people see: the full name when the profile has one, else the nickname, else the user name.
    /// Without control or direction characters.
    pub fn display(&self) -> String {
        let full = clean(&format!(
            "{} {}",
            clean(&self.first_name),
            clean(&self.last_name)
        ));
        if !full.is_empty() {
            full
        } else if !clean(&self.nickname).is_empty() {
            clean(&self.nickname)
        } else {
            clean(&self.username)
        }
    }
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Team {
    pub id: String,
    pub display_name: String,
    pub name: String,
    pub delete_at: i64,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Channel {
    pub id: String,
    pub team_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub display_name: String,
    pub name: String,
    pub header: String,
    pub purpose: String,
    pub last_post_at: i64,
    pub total_msg_count: i64,
    pub delete_at: i64,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Member {
    pub channel_id: String,
    pub user_id: String,
    pub msg_count: i64,
    pub mention_count: i64,
    pub last_viewed_at: i64,
    #[serde(deserialize_with = "nn")]
    pub notify_props: HashMap<String, String>,
}

impl Member {
    /// The channel is muted: the person gets notified for mentions only (Mattermost's own meaning of "mute").
    pub fn muted(&self) -> bool {
        self.notify_props
            .get("mark_unread")
            .is_some_and(|v| v == "mention")
    }
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct FileInfo {
    pub id: String,
    pub name: String,
    pub size: i64,
    pub mime_type: String,
    pub has_preview_image: bool,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct PostReaction {
    pub user_id: String,
    pub post_id: String,
    pub emoji_name: String,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Metadata {
    #[serde(deserialize_with = "nn")]
    pub files: Vec<FileInfo>,
    #[serde(deserialize_with = "nn")]
    pub reactions: Vec<PostReaction>,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Post {
    pub id: String,
    pub create_at: i64,
    pub update_at: i64,
    pub edit_at: i64,
    pub delete_at: i64,
    pub is_pinned: bool,
    pub user_id: String,
    pub channel_id: String,
    pub root_id: String,
    pub message: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(deserialize_with = "nn")]
    pub props: Value,
    #[serde(deserialize_with = "nn")]
    pub file_ids: Vec<String>,
    pub pending_post_id: String,
    pub metadata: Option<Metadata>,
}

impl Post {
    /// The latest moment anything happened to the post (created, edited, deleted).
    pub fn touched_at(&self) -> i64 {
        self.create_at
            .max(self.update_at)
            .max(self.edit_at)
            .max(self.delete_at)
    }
}

/// The answer of a post list: the ids newest first and the posts by id.
#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct PostList {
    #[serde(deserialize_with = "nn")]
    pub order: Vec<String>,
    #[serde(deserialize_with = "nn")]
    pub posts: HashMap<String, Post>,
}

impl PostList {
    /// The posts oldest first (by creation time, then by id so the order is stable).
    pub fn oldest_first(&self) -> Vec<&Post> {
        let mut v: Vec<&Post> = self.posts.values().collect();
        v.sort_by(|a, b| (a.create_at, &a.id).cmp(&(b.create_at, &b.id)));
        v
    }

    /// The posts in the order the server listed them, newest first, those it did not list last.
    pub fn listed(&self) -> Vec<&Post> {
        let mut out: Vec<&Post> = self
            .order
            .iter()
            .filter_map(|i| self.posts.get(i))
            .collect();
        if out.len() < self.posts.len() {
            let have: std::collections::HashSet<&str> = out.iter().map(|p| p.id.as_str()).collect();
            let mut rest: Vec<&Post> = self
                .posts
                .values()
                .filter(|p| !have.contains(p.id.as_str()))
                .collect();
            rest.sort_by(|a, b| (b.create_at, &b.id).cmp(&(a.create_at, &a.id)));
            out.extend(rest);
        }
        out
    }
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Status {
    pub status: String,
}

/// The channel ids are 26 characters of `a-z0-9`; every id that goes into a path is checked.
pub fn valid_id(id: &str) -> bool {
    id.len() == 26
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

pub fn presence_of(status: &str) -> Presence {
    match status {
        "online" => Presence::Available,
        "away" => Presence::Away,
        "dnd" => Presence::DoNotDisturb,
        "offline" => Presence::Offline,
        _ => Presence::Unknown,
    }
}

/// The status a presence is set to; `None` for what the server has no word for.
pub fn status_of(presence: Presence) -> Option<&'static str> {
    match presence {
        Presence::Available => Some("online"),
        Presence::Away | Presence::BeRightBack => Some("away"),
        Presence::Busy | Presence::DoNotDisturb => Some("dnd"),
        Presence::Offline => Some("offline"),
        _ => None,
    }
}

pub fn kind_of(channel_type: &str) -> ConversationKind {
    match channel_type {
        "D" => ConversationKind::Direct,
        "G" => ConversationKind::Group,
        _ => ConversationKind::Channel,
    }
}

/// The other person of a direct channel (`<id>__<id>`).
pub fn other_of_direct<'a>(name: &'a str, own: &str) -> Option<&'a str> {
    let (a, b) = name.split_once("__")?;
    if a == own {
        Some(b)
    } else if b == own {
        Some(a)
    } else {
        None
    }
}

/// A channel of the account as a conversation. `names` resolves a user id to its display name
/// (a direct channel is titled with the other person); `team` is the team's name when the account
/// is in several teams. A deleted (archived) channel is none.
pub fn conversation_from(
    ch: &Channel,
    member: Option<&Member>,
    own: &str,
    names: &dyn Fn(&str) -> Option<String>,
    team: Option<&str>,
) -> Option<Conversation> {
    if ch.delete_at > 0 || !valid_id(&ch.id) {
        return None;
    }
    let kind = kind_of(&ch.kind);
    let title = match kind {
        ConversationKind::Direct => other_of_direct(&ch.name, own)
            .and_then(names)
            .or_else(|| Some(clean(&ch.display_name)).filter(|n| !n.is_empty()))
            .unwrap_or_else(|| "Direct message".to_string()),
        ConversationKind::Group => {
            let name = clean(&ch.display_name);
            if name.is_empty() {
                "Group message".to_string()
            } else {
                name
            }
        }
        _ => {
            let base = clean(if ch.display_name.is_empty() {
                &ch.name
            } else {
                &ch.display_name
            });
            match team.map(clean) {
                Some(t) if !t.is_empty() => format!("{base} ({t})"),
                _ => base,
            }
        }
    };
    let unread = member.map_or(0, |m| {
        u32::try_from((ch.total_msg_count - m.msg_count).max(0)).unwrap_or(u32::MAX)
    });
    Some(Conversation {
        id: ConversationId(ch.id.clone()),
        title,
        kind,
        last_activity_ms: (ch.last_post_at > 0).then_some(ch.last_post_at),
        preview: None,
        muted: member.is_some_and(Member::muted),
        unread,
    })
}

fn attachment_kind(mime: &str) -> AttachmentKind {
    let main = mime.split('/').next().unwrap_or_default();
    match main {
        "image" => AttachmentKind::Image,
        "video" => AttachmentKind::Video,
        "audio" => AttachmentKind::Audio,
        "text" | "application" => AttachmentKind::Document,
        _ => AttachmentKind::Other,
    }
}

pub fn attachment_from(f: &FileInfo) -> Attachment {
    // (The type of the server's answer is not trusted for the preview: only an image has one.)
    let mime = f
        .mime_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_string();
    let mime = if mime.len() > 127 || mime.chars().any(char::is_control) {
        String::new()
    } else {
        mime
    };
    Attachment {
        id: AttachmentId(f.id.clone()),
        // A name from the server is data: no separators, no hidden direction marks.
        name: sanitize_filename(&f.name),
        kind: attachment_kind(&mime),
        thumbnail_available: f.has_preview_image && mime.starts_with("image/"),
        mime,
        size: u64::try_from(f.size).ok(),
    }
}

/// The reactions of a post, one entry per emoji in the order they first appear (at most
/// [`MAX_ITEMS`] emoji).
pub fn reactions_from(list: &[PostReaction], own: &str) -> Vec<Reaction> {
    let mut out: Vec<Reaction> = Vec::new();
    for r in list {
        let emoji = crate::emoji::glyph(&r.emoji_name);
        if let Some(x) = out.iter_mut().find(|x| x.emoji == emoji) {
            x.count += 1;
            x.mine |= r.user_id == own;
        } else if out.len() < MAX_ITEMS {
            out.push(Reaction {
                emoji,
                count: 1,
                mine: r.user_id == own,
            });
        }
    }
    out
}

/// The `@user` mentions of `text` that name a known user (`ids` maps user name to id).
/// Positions count characters. An address like `a@b.c` is no mention. At most [`MAX_ITEMS`].
pub fn find_mentions(text: &str, ids: &HashMap<String, String>) -> Vec<Mention> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() && out.len() < MAX_ITEMS {
        let after_word = i > 0 && (chars[i - 1].is_alphanumeric() || chars[i - 1] == '_');
        if chars[i] == '@' && !after_word {
            let mut j = i + 1;
            while j < chars.len()
                && (chars[j].is_ascii_alphanumeric() || matches!(chars[j], '.' | '-' | '_'))
            {
                j += 1;
            }
            // (A trailing dot ends the sentence, not the name.)
            while j > i + 1 && chars[j - 1] == '.' {
                j -= 1;
            }
            let name: String = chars[i + 1..j]
                .iter()
                .collect::<String>()
                .to_ascii_lowercase();
            if let Some(id) = ids.get(&name) {
                out.push(Mention {
                    start: i,
                    len: j - i,
                    account_or_user_id: whinchat_protocol::AccountId(id.clone()),
                });
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// What a post needs from outside: who the senders are and who the account is.
pub struct Ctx<'a> {
    pub own: &'a str,
    pub names: &'a dyn Fn(&str) -> Option<String>,
    /// User names to ids, for the mentions in the text.
    pub usernames: &'a HashMap<String, String>,
}

/// A control or direction character: it has no place in a name.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// A name from the server (a person's, a channel's, a team's), as text: without hidden characters.
pub(crate) fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !hidden(*c))
        .collect::<String>()
        .trim()
        .to_string()
}

/// A name a post brings along, as text: no control or direction characters, at most 64.
fn shown_name(s: &str) -> String {
    s.chars()
        .filter(|c| !hidden(*c))
        .take(64)
        .collect::<String>()
        .trim()
        .to_string()
}

/// A post as a message. `mentions_me` is what the server said about the mentions of this post
/// (only the live event does); the text is never guessed from.
pub fn message_from(p: &Post, ctx: &Ctx, mentions_me: bool) -> Message {
    let deleted = p.delete_at > 0;
    let files: Vec<&FileInfo> = p
        .metadata
        .as_ref()
        .map_or_else(Vec::new, |m| m.files.iter().take(MAX_ITEMS).collect());
    let reactions = p
        .metadata
        .as_ref()
        .map_or_else(Vec::new, |m| reactions_from(&m.reactions, ctx.own));
    // A webhook or an integration may show another name than the account's. The account stays
    // in the name, so a post cannot pass for a person it does not come from.
    let real = (ctx.names)(&p.user_id).unwrap_or_else(|| "Unknown".to_string());
    let name = p
        .props
        .get("from_webhook")
        .and_then(Value::as_str)
        .filter(|v| *v == "true")
        .and_then(|_| p.props.get("override_username"))
        .and_then(Value::as_str)
        .map(shown_name)
        .filter(|o| !o.is_empty() && *o != real)
        .map_or_else(|| real.clone(), |o| format!("{o} ({real})"));
    Message {
        id: MessageId(p.id.clone()),
        conversation: ConversationId(p.channel_id.clone()),
        sender: Sender {
            id: (!p.user_id.is_empty()).then(|| whinchat_protocol::AccountId(p.user_id.clone())),
            name,
        },
        text: if deleted {
            String::new()
        } else {
            p.message.clone()
        },
        sent_at_ms: (p.create_at > 0).then_some(p.create_at),
        attachments: files.iter().map(|f| sanitize_filename(&f.name)).collect(),
        from_me: p.user_id == ctx.own,
        attachment_info: files.iter().map(|f| attachment_from(f)).collect(),
        reactions,
        edited: p.edit_at > 0,
        deleted,
        reply_to: None,
        mentions: if deleted {
            Vec::new()
        } else {
            find_mentions(&p.message, ctx.usernames)
        },
        mentions_me: mentions_me && !deleted,
        thread_root: (!p.root_id.is_empty()).then(|| MessageId(p.root_id.clone())),
        poll: None,
        failed: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(id: &str) -> Option<String> {
        match id {
            "u1" => Some("Alice A".into()),
            "u2" => Some("Bob".into()),
            _ => None,
        }
    }

    #[test]
    fn a_post_with_nulls_and_missing_fields_still_reads() {
        let p: Post = serde_json::from_str(
            r#"{"id":"p1","create_at":5,"props":null,"file_ids":null,"metadata":{"files":null,"reactions":null},"message":"hi"}"#,
        )
        .unwrap();
        assert_eq!(p.id, "p1");
        assert!(p.file_ids.is_empty());
        let l: PostList = serde_json::from_str(r#"{"order":null,"posts":null}"#).unwrap();
        assert!(l.posts.is_empty() && l.order.is_empty());
    }

    #[test]
    fn a_post_becomes_a_message_with_thread_reactions_files_and_state() {
        let p: Post = serde_json::from_str(
            r#"{"id":"p1","channel_id":"c1","user_id":"u1","create_at":100,"edit_at":150,"root_id":"p0",
                "message":"hello @bob.","metadata":{"files":[{"id":"f1","name":"a.png","size":12,"mime_type":"image/png","has_preview_image":true}],
                "reactions":[{"user_id":"u2","post_id":"p1","emoji_name":"+1"},{"user_id":"u1","post_id":"p1","emoji_name":"+1"},{"user_id":"u1","post_id":"p1","emoji_name":"my_custom"}]}}"#,
        )
        .unwrap();
        let ids = HashMap::from([("bob".to_string(), "u2".to_string())]);
        let ctx = Ctx {
            own: "u1",
            names: &names,
            usernames: &ids,
        };
        let m = message_from(&p, &ctx, true);
        assert_eq!(m.sender.name, "Alice A");
        assert!(m.from_me && m.edited && !m.deleted && m.mentions_me);
        assert_eq!(m.thread_root, Some(MessageId("p0".into())));
        assert_eq!(m.attachment_info[0].kind, AttachmentKind::Image);
        assert!(m.attachment_info[0].thumbnail_available);
        assert_eq!(m.reactions.len(), 2);
        assert_eq!((m.reactions[0].count, m.reactions[0].mine), (2, true));
        assert_eq!(m.reactions[1].emoji, ":my_custom:");
        // The sentence's dot is not part of the name.
        assert_eq!((m.mentions[0].start, m.mentions[0].len), (6, 4));
        assert_eq!(m.mentions[0].account_or_user_id.0, "u2");
    }

    #[test]
    fn an_overridden_name_never_hides_the_account_and_a_file_name_is_made_safe() {
        let p: Post = serde_json::from_str(
            r#"{"id":"p1","channel_id":"c1","user_id":"u2","message":"hi","create_at":1,
                "props":{"from_webhook":"true","override_username":"Alice A\u202e"},
                "metadata":{"files":[{"id":"f1","name":"..\\x/\u202egpj.exe","size":1,"mime_type":"image/png\u0007"}]}}"#,
        )
        .unwrap();
        let ids = HashMap::new();
        let ctx = Ctx {
            own: "u1",
            names: &names,
            usernames: &ids,
        };
        let m = message_from(&p, &ctx, false);
        assert_eq!(m.sender.name, "Alice A (Bob)");
        assert_eq!(m.sender.id, Some(whinchat_protocol::AccountId("u2".into())));
        assert!(!m.attachments[0].contains(['/', '\\', '\u{202e}']));
        assert_eq!(m.attachment_info[0].name, m.attachments[0]);
        assert_eq!(m.attachment_info[0].mime, "");
        // The account's own name is not doubled; a plain post has no override.
        let same = Post {
            props: serde_json::json!({"from_webhook":"true","override_username":"Bob"}),
            user_id: "u2".into(),
            ..Post::default()
        };
        assert_eq!(message_from(&same, &ctx, false).sender.name, "Bob");
    }

    #[test]
    fn a_deleted_post_has_no_text() {
        let p = Post {
            id: "p".into(),
            message: "secret".into(),
            delete_at: 9,
            ..Post::default()
        };
        let ids = HashMap::new();
        let m = message_from(
            &p,
            &Ctx {
                own: "u1",
                names: &names,
                usernames: &ids,
            },
            true,
        );
        assert!(m.deleted && m.text.is_empty() && !m.mentions_me);
    }

    #[test]
    fn mentions_skip_addresses_and_unknown_names() {
        let ids = HashMap::from([("bob".to_string(), "u2".to_string())]);
        assert!(find_mentions("mail me at x@bob.example", &ids).is_empty());
        assert!(find_mentions("@carol hi", &ids).is_empty());
        let m = find_mentions("@Bob and @bob_", &ids);
        assert_eq!(m.len(), 1);
        assert_eq!((m[0].start, m[0].len), (0, 4));
    }

    #[test]
    fn a_message_keeps_at_most_a_hundred_reactions_mentions_and_files() {
        let reactions: Vec<PostReaction> = (0..20_000)
            .map(|i| PostReaction {
                user_id: "u2".into(),
                post_id: String::new(),
                emoji_name: format!("e{i}"),
            })
            .collect();
        let files = vec![
            FileInfo {
                name: "f".into(),
                ..FileInfo::default()
            };
            30_000
        ];
        let p = Post {
            id: "p".into(),
            message: "@bob ".repeat(1000),
            metadata: Some(Metadata { files, reactions }),
            ..Post::default()
        };
        let ids = HashMap::from([("bob".to_string(), "u2".to_string())]);
        let ctx = Ctx {
            own: "u1",
            names: &names,
            usernames: &ids,
        };
        let started = std::time::Instant::now();
        let m = message_from(&p, &ctx, false);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(m.reactions.len(), 100);
        assert_eq!((m.attachments.len(), m.attachment_info.len()), (100, 100));
        assert_eq!(m.mentions.len(), 100);
    }

    #[test]
    fn names_of_people_channels_and_teams_lose_control_and_direction_characters() {
        let u = User {
            first_name: "Al\u{202E}ice\nX".into(),
            last_name: "\u{2066}".into(),
            ..User::default()
        };
        assert_eq!(u.display(), "AliceX");
        let spaced = User {
            first_name: "Alice ".into(),
            last_name: "Bob".into(),
            ..User::default()
        };
        assert_eq!(spaced.display(), "Alice Bob");
        let nick = User {
            nickname: "\u{200B}Bo\u{202E}b".into(),
            ..User::default()
        };
        assert_eq!(nick.display(), "Bob");
        let open = Channel {
            id: "b".repeat(26),
            kind: "O".into(),
            display_name: "Town\u{202E} Square\n".into(),
            ..Channel::default()
        };
        let c = conversation_from(&open, None, "u1", &names, Some("De\u{2066}mo")).unwrap();
        assert_eq!(c.title, "Town Square (Demo)");
        let group = Channel {
            kind: "G".into(),
            display_name: "a,\u{202E} b".into(),
            ..open
        };
        assert_eq!(
            conversation_from(&group, None, "u1", &names, None)
                .unwrap()
                .title,
            "a, b"
        );
    }

    #[test]
    fn conversations_get_titles_unread_and_mute() {
        let ch = Channel {
            id: "a".repeat(26),
            kind: "D".into(),
            name: "u1__u2".into(),
            last_post_at: 7,
            total_msg_count: 5,
            ..Channel::default()
        };
        let mem = Member {
            msg_count: 2,
            notify_props: HashMap::from([("mark_unread".into(), "mention".into())]),
            ..Member::default()
        };
        let c = conversation_from(&ch, Some(&mem), "u1", &names, None).unwrap();
        assert_eq!((c.title.as_str(), c.unread, c.muted), ("Bob", 3, true));
        assert_eq!(c.kind, ConversationKind::Direct);
        let open = Channel {
            id: "b".repeat(26),
            kind: "O".into(),
            display_name: "Town Square".into(),
            ..Channel::default()
        };
        let c = conversation_from(&open, None, "u1", &names, Some("Demo")).unwrap();
        assert_eq!(c.title, "Town Square (Demo)");
        let gone = Channel {
            delete_at: 1,
            ..open.clone()
        };
        assert!(conversation_from(&gone, None, "u1", &names, None).is_none());
        let odd = Channel {
            id: "../x".into(),
            ..open
        };
        assert!(conversation_from(&odd, None, "u1", &names, None).is_none());
    }

    #[test]
    fn presence_maps_both_ways() {
        for (s, p) in [
            ("online", Presence::Available),
            ("away", Presence::Away),
            ("dnd", Presence::DoNotDisturb),
            ("offline", Presence::Offline),
        ] {
            assert_eq!(presence_of(s), p);
            assert_eq!(status_of(p), Some(s));
        }
        assert_eq!(presence_of("x"), Presence::Unknown);
        assert_eq!(status_of(Presence::Unknown), None);
    }
}
