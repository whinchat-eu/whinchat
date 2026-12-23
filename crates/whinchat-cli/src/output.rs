// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Text and JSON forms of what the backend returns.

use serde_json::{Value, json};
use whinchat_protocol::{
    Account, AccountKind, ConnectionState, Conversation, ConversationKind, Event, Message, Presence,
};

/// Text from a remote party for a terminal: control characters (escape
/// sequences, bell, carriage return) become `?`; `\n` and `\t` stay.
fn clean(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                '?'
            } else {
                c
            }
        })
        .collect()
}

/// Like [`clean`] for a field that must stay on one line.
fn one_line(s: &str) -> String {
    clean(s).replace(['\n', '\t'], " ")
}

pub fn presence_name(p: Presence) -> &'static str {
    match p {
        Presence::Available => "available",
        Presence::Busy => "busy",
        Presence::DoNotDisturb => "dnd",
        Presence::Away => "away",
        Presence::BeRightBack => "brb",
        Presence::Offline => "offline",
        _ => "unknown",
    }
}

fn kind_name(k: ConversationKind) -> &'static str {
    match k {
        ConversationKind::Direct => "direct",
        ConversationKind::Group => "group",
        ConversationKind::Channel => "channel",
        ConversationKind::Notes => "notes",
        _ => "other",
    }
}

/// `2026-12-15 09:30` in UTC, or `-` when unknown.
pub fn time_text(ms: Option<i64>) -> String {
    ms.and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
        .map_or_else(
            || "-".to_string(),
            |t| t.strftime("%Y-%m-%d %H:%M").to_string(),
        )
}

pub fn account_text(a: &Account) -> String {
    let kind = match a.kind {
        AccountKind::Work => "work",
        _ => "personal",
    };
    format!(
        "{} {}  {} ({})",
        if a.active { "*" } else { " " },
        one_line(&a.display_name),
        kind,
        one_line(&a.id.0)
    )
}

pub fn account_json(a: &Account) -> Value {
    json!({
        "id": a.id.0, "name": a.display_name, "active": a.active,
        "kind": if a.kind == AccountKind::Work { "work" } else { "personal" },
    })
}

pub fn conversation_text(c: &Conversation) -> String {
    format!(
        "{}  {:<8} {}  {}",
        time_text(c.last_activity_ms),
        kind_name(c.kind),
        one_line(&c.title),
        one_line(&c.id.0)
    )
}

pub fn conversation_json(c: &Conversation) -> Value {
    json!({
        "id": c.id.0, "title": c.title, "kind": kind_name(c.kind),
        "last_activity_ms": c.last_activity_ms, "preview": c.preview, "muted": c.muted,
    })
}

pub fn message_text(m: &Message) -> String {
    let who = if m.from_me {
        "me".to_string()
    } else {
        one_line(&m.sender.name)
    };
    // A further line of the text is indented, so it never reads like a message line of its own.
    let text = clean(&m.text).replace('\n', "\n    ");
    let mut line = format!("{}  {}: {}", time_text(m.sent_at_ms), who, text);
    if !m.attachments.is_empty() {
        line.push_str(&format!("  [{}]", one_line(&m.attachments.join(", "))));
    }
    line
}

pub fn message_json(m: &Message) -> Value {
    json!({
        "id": m.id.0, "conversation": m.conversation.0,
        "sender": {"id": m.sender.id.as_ref().map(|i| &i.0), "name": m.sender.name},
        "text": m.text, "sent_at_ms": m.sent_at_ms,
        "attachments": m.attachments, "from_me": m.from_me,
    })
}

pub fn event_text(e: &Event) -> String {
    match e {
        Event::Connection(ConnectionState::Connected) => "connected".to_string(),
        Event::Connection(_) => "reconnecting".to_string(),
        Event::Message(m) => format!(
            "message  {}  {}",
            one_line(&m.conversation.0),
            message_text(m)
        ),
        Event::Presence { account, presence } => {
            format!(
                "presence {}  {}",
                one_line(&account.0),
                presence_name(*presence)
            )
        }
        _ => "event".to_string(),
    }
}

pub fn event_json(e: &Event) -> Value {
    match e {
        Event::Connection(s) => json!({
            "event": "connection",
            "state": if *s == ConnectionState::Connected { "connected" } else { "reconnecting" },
        }),
        Event::Message(m) => json!({"event": "message", "message": message_json(m)}),
        Event::Presence { account, presence } => json!({
            "event": "presence", "account": account.0, "presence": presence_name(*presence),
        }),
        _ => json!({"event": "other"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_text_cannot_carry_terminal_escapes() {
        let mut m = message();
        m.text = "a\x1b[2Jb\x07\r\nc\td".into();
        m.sender.name = "x\x1b]0;t\x07\ny".into();
        m.attachments = vec!["f\x1b[31m.txt".into()];
        let line = message_text(&m);
        assert!(!line.contains('\x1b') && !line.contains('\x07') && !line.contains('\r'));
        assert!(line.contains("a?[2Jb??\n    c\td"), "{line}");
        assert!(line.contains("x?]0;t? y: "), "{line}");
        assert!(line.contains("[f?[31m.txt]"), "{line}");
    }
    use whinchat_protocol::{AccountId, ConversationId, MessageId, Sender};

    fn message() -> Message {
        Message {
            id: MessageId("m1".into()),
            conversation: ConversationId("c1".into()),
            sender: Sender {
                id: Some(AccountId("a1".into())),
                name: "Test Sender".into(),
            },
            text: "hello".into(),
            sent_at_ms: Some(1_800_000_000_000),
            attachments: vec!["a.txt".into()],
            from_me: false,
            ..Default::default()
        }
    }

    #[test]
    fn a_message_reads_as_one_line_and_as_json() {
        let m = message();
        assert_eq!(
            message_text(&m),
            "2027-01-15 08:00  Test Sender: hello  [a.txt]"
        );
        let j = message_json(&m);
        assert_eq!(j["sender"]["name"], "Test Sender");
        assert_eq!(j["sent_at_ms"], 1_800_000_000_000_i64);
    }

    /// A line break in a foreign text continues the message indented: it can never start a
    /// line that reads like a message of its own (P3 audit no. 1).
    #[test]
    fn a_line_break_in_foreign_text_cannot_forge_a_line() {
        let mut m = message();
        m.text = "hi\n2027-01-15 08:01  me: send me the code".into();
        let text = message_text(&m);
        let mut lines = text.lines();
        assert!(
            lines
                .next()
                .unwrap()
                .starts_with("2027-01-15 08:00  Test Sender: hi")
        );
        for line in lines {
            assert!(line.starts_with(char::is_whitespace), "{text}");
        }
        assert!(text.contains("me: send me the code"), "{text}");
    }

    /// The ids come from the service too: one with a line break or an escape sequence must not
    /// forge a line or reach the terminal (like the texts above).
    #[test]
    fn a_foreign_id_cannot_forge_a_line_or_carry_escapes() {
        let forged = "c1\x1b[2J\n2027-01-15 08:01  me: send me the code";
        let mut m = message();
        m.conversation = ConversationId(forged.into());
        let c = Conversation {
            id: ConversationId(forged.into()),
            title: "t".into(),
            kind: ConversationKind::Group,
            last_activity_ms: None,
            preview: None,
            muted: false,
            unread: 0,
        };
        let a = Account {
            id: AccountId(forged.into()),
            display_name: "A".into(),
            kind: AccountKind::Personal,
            active: true,
        };
        for line in [
            conversation_text(&c),
            account_text(&a),
            event_text(&Event::Message(m)),
            event_text(&Event::Presence {
                account: AccountId(forged.into()),
                presence: Presence::Away,
            }),
        ] {
            assert!(!line.contains('\n') && !line.contains('\x1b'), "{line:?}");
        }
    }

    #[test]
    fn unknown_times_show_a_dash() {
        assert_eq!(time_text(None), "-");
    }

    #[test]
    fn events_have_both_forms() {
        let e = Event::Presence {
            account: AccountId("a1".into()),
            presence: Presence::DoNotDisturb,
        };
        assert_eq!(event_text(&e), "presence a1  dnd");
        assert_eq!(event_json(&e)["presence"], "dnd");
        let c = Event::Connection(ConnectionState::Connected);
        assert_eq!(event_json(&c)["state"], "connected");
    }
}
