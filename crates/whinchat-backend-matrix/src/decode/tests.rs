use std::collections::HashMap;

use serde_json::{Value, json};

use super::*;

const ME: &str = "@alice:example.invalid";
const BOB: &str = "@bob:example.invalid";
const ROOM: &str = "!room:example.invalid";

fn names() -> HashMap<String, String> {
    HashMap::from([
        (ME.to_string(), "Alice Demo".to_string()),
        (BOB.to_string(), "Bob".to_string()),
    ])
}

fn msg(id: &str, sender: &str, body: &str, ts: i64) -> Value {
    json!({"type": "m.room.message", "event_id": id, "sender": sender,
        "origin_server_ts": ts, "content": {"msgtype": "m.text", "body": body}})
}

fn edit(id: &str, sender: &str, target: &str, text: &str) -> Value {
    json!({"type": "m.room.message", "event_id": id, "sender": sender, "origin_server_ts": 9,
        "content": {"msgtype": "m.text", "body": format!("* {text}"),
            "m.new_content": {"msgtype": "m.text", "body": text},
            "m.relates_to": {"rel_type": "m.replace", "event_id": target}}})
}

fn react(id: &str, sender: &str, target: &str, key: &str) -> Value {
    json!({"type": "m.reaction", "event_id": id, "sender": sender, "origin_server_ts": 5,
        "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": target, "key": key}}})
}

fn redact(id: &str, target: &str) -> Value {
    json!({"type": "m.room.redaction", "event_id": id, "sender": ME, "redacts": target,
        "content": {}})
}

macro_rules! ctx {
    ($n:ident) => {
        let $n = names();
        let $n = Ctx {
            own: ME,
            room: ROOM,
            names: &$n,
            plain: false,
        };
    };
}

fn message(d: Decoded) -> Message {
    match d {
        Decoded::Message(m) => m,
        other => panic!("not a message: {other:?}"),
    }
}

#[test]
fn a_text_message_has_sender_time_and_ownership() {
    ctx!(c);
    let m = message(decode(&msg("$1", BOB, "hello", 1234), &c));
    assert_eq!(m.id.0, "$1");
    assert_eq!(m.conversation.0, ROOM);
    assert_eq!(m.sender.name, "Bob");
    assert_eq!(m.sender.id.unwrap().0, BOB);
    assert_eq!(
        (m.text.as_str(), m.sent_at_ms, m.from_me),
        ("hello", Some(1234), false)
    );
    assert!(message(decode(&msg("$2", ME, "x", 1), &c)).from_me);
}

#[test]
fn an_unknown_sender_shows_the_local_part() {
    ctx!(c);
    let m = message(decode(&msg("$1", "@carol:other.invalid", "hi", 1), &c));
    assert_eq!(m.sender.name, "carol");
    assert_eq!(local_part("@carol:other.invalid"), "carol");
    assert_eq!(local_part("carol"), "carol");
}

#[test]
fn notices_and_emotes_are_texts_and_state_events_are_ignored() {
    ctx!(c);
    let notice = json!({"type": "m.room.message", "event_id": "$n", "sender": BOB,
        "content": {"msgtype": "m.notice", "body": "robot says"}});
    assert_eq!(message(decode(&notice, &c)).text, "robot says");
    let state = json!({"type": "m.room.topic", "event_id": "$s", "sender": BOB,
        "state_key": "", "content": {"topic": "t"}});
    assert_eq!(decode(&state, &c), Decoded::Other);
    assert_eq!(decode(&json!({}), &c), Decoded::Other);
    let verify = json!({"type": "m.room.message", "event_id": "$v", "sender": BOB,
        "content": {"msgtype": "m.key.verification.request", "body": "x", "to": ME}});
    assert_eq!(decode(&verify, &c), Decoded::Other);
}

#[test]
fn an_image_is_an_attachment_without_text() {
    ctx!(c);
    let ev = json!({"type": "m.room.message", "event_id": "$i", "sender": BOB,
        "content": {"msgtype": "m.image", "body": "cat.png", "url": "mxc://example.invalid/abc",
            "info": {"mimetype": "image/png", "size": 2048, "thumbnail_url": "mxc://example.invalid/t"}}});
    let m = message(decode(&ev, &c));
    assert_eq!(m.text, "");
    assert_eq!(m.attachments, ["cat.png"]);
    let a = &m.attachment_info[0];
    assert_eq!(a.id.0, "$i");
    assert_eq!(
        (a.kind, a.size, a.thumbnail_available),
        (AttachmentKind::Image, Some(2048), true)
    );
    assert_eq!(a.mime, "image/png");
}

#[test]
fn a_file_with_a_caption_keeps_the_caption() {
    ctx!(c);
    let ev = json!({"type": "m.room.message", "event_id": "$f", "sender": BOB,
        "content": {"msgtype": "m.file", "body": "see the report", "filename": "report.pdf",
            "url": "mxc://example.invalid/r", "info": {"mimetype": "application/pdf", "size": 10}}});
    let m = message(decode(&ev, &c));
    assert_eq!(m.text, "see the report");
    assert_eq!(m.attachments, ["report.pdf"]);
    assert_eq!(m.attachment_info[0].kind, AttachmentKind::Document);
    assert!(!m.attachment_info[0].thumbnail_available);
}

/// The sender picks the file name: it is cleaned as in every backend (no reversed
/// extension, no line break, bounded), and is still no caption.
#[test]
fn a_file_name_is_cleaned() {
    ctx!(c);
    for raw in [
        "a\u{202e}gpj.exe".to_string(),
        "two\nlines.txt".to_string(),
        "x".repeat(60_000),
    ] {
        let ev = json!({"type": "m.room.message", "event_id": "$f", "sender": BOB,
            "content": {"msgtype": "m.file", "body": raw, "filename": raw,
                "url": "mxc://example.invalid/r"}});
        let m = message(decode(&ev, &c));
        let name = &m.attachment_info[0].name;
        assert_eq!(name, &whinchat_protocol::sanitize_filename(&raw));
        assert!(name.len() <= whinchat_protocol::MAX_FILENAME_BYTES);
        assert!(!name.contains(['\u{202e}', '\n']), "{name}");
        assert_eq!(
            (m.attachments[0].as_str(), m.text.as_str()),
            (name.as_str(), "")
        );
    }
}

#[test]
fn an_encrypted_event_the_sdk_could_not_open_has_a_placeholder() {
    ctx!(c);
    let ev = json!({"type": "m.room.encrypted", "event_id": "$e", "sender": BOB,
        "origin_server_ts": 3, "content": {"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "x"}});
    assert_eq!(message(decode(&ev, &c)).text, UNDECRYPTABLE);
}

#[test]
fn a_redacted_message_is_a_tombstone() {
    ctx!(c);
    let ev = json!({"type": "m.room.message", "event_id": "$r", "sender": BOB, "content": {},
        "unsigned": {"redacted_because": {"type": "m.room.redaction"}}});
    let m = message(decode(&ev, &c));
    assert!(m.deleted && m.text.is_empty());
}

#[test]
fn replies_drop_the_old_quote_fallback_and_keep_the_reference() {
    ctx!(c);
    let ev = json!({"type": "m.room.message", "event_id": "$a", "sender": BOB,
        "content": {"msgtype": "m.text", "body": "> <@alice:example.invalid> first\n> line\n\nthe answer",
            "m.relates_to": {"m.in_reply_to": {"event_id": "$q"}}}});
    let m = message(decode(&ev, &c));
    assert_eq!(m.text, "the answer");
    assert_eq!(m.reply_to.unwrap().id.0, "$q");
    assert_eq!(strip_reply_fallback("plain"), "plain");
    assert_eq!(strip_reply_fallback("> only quote"), "");
}

#[test]
fn mentions_are_found_by_id_name_or_at_local_part() {
    let n = names();
    let ms = find_mentions("hi @Bob and Alice Demo!", &[BOB, ME], &n);
    assert_eq!(ms.len(), 2);
    assert_eq!((ms[0].start, ms[0].len), (3, 4));
    assert_eq!(ms[0].account_or_user_id.0, BOB);
    assert_eq!((ms[1].start, ms[1].len), (12, 10));
    // Characters, not bytes: the umlaut counts once.
    let ms = find_mentions("Grüße @bob", &[BOB], &HashMap::new());
    assert_eq!((ms[0].start, ms[0].len), (6, 4));
    assert!(find_mentions("nobody here", &[BOB], &n).is_empty());
}

#[test]
fn m_mentions_of_the_content_become_mentions() {
    ctx!(c);
    let ev = json!({"type": "m.room.message", "event_id": "$m", "sender": ME,
        "content": {"msgtype": "m.text", "body": "ping @Bob", "m.mentions": {"user_ids": [BOB]}}});
    let m = message(decode(&ev, &c));
    assert_eq!(m.mentions.len(), 1);
    assert_eq!((m.mentions[0].start, m.mentions[0].len), (5, 4));
}

#[test]
fn repeated_and_too_many_mention_ids_are_bounded() {
    ctx!(c);
    // One id thousands of times: one mention.
    let ev = json!({"type": "m.room.message", "event_id": "$m", "sender": ME,
        "content": {"msgtype": "m.text", "body": "ping @bob",
            "m.mentions": {"user_ids": vec![BOB; 9000]}}});
    assert_eq!(message(decode(&ev, &c)).mentions.len(), 1);
    // More people than a message may mention: the first ones.
    let ids: Vec<String> = (0..=MAX_MENTIONS)
        .map(|i| format!("@u{i}:example.invalid"))
        .collect();
    let body = ids.join(" ");
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let ms = find_mentions(&body, &ids, &HashMap::new());
    assert_eq!(ms.len(), MAX_MENTIONS);
    assert_eq!(ms[0].account_or_user_id.0, "@u0:example.invalid");
}

#[test]
fn mentions_me_comes_from_the_mention_ids_only() {
    ctx!(c);
    let with = |body: &str, mentions: Value| {
        json!({"type": "m.room.message", "event_id": "$m", "sender": BOB,
            "content": {"msgtype": "m.text", "body": body, "m.mentions": mentions}})
    };
    assert!(message(decode(&with("hi @alice", json!({"user_ids": [ME]})), &c)).mentions_me);
    assert!(message(decode(&with("hi", json!({"user_ids": [BOB, ME]})), &c)).mentions_me);
    // The text names the account, the mention data does not: no guess.
    assert!(
        !message(decode(
            &with("hi @alice Alice Demo", json!({"user_ids": [BOB]})),
            &c
        ))
        .mentions_me
    );
    assert!(!message(decode(&with("hi @alice", json!({})), &c)).mentions_me);
    // Hostile shapes.
    for bad in [
        json!(null),
        json!("x"),
        json!({"user_ids": "x"}),
        json!({"user_ids": [1, null]}),
    ] {
        assert!(!message(decode(&with("hi", bad), &c)).mentions_me);
    }
    // An unknown own id never matches an empty id.
    let n = names();
    let anon = Ctx {
        own: "",
        room: ROOM,
        names: &n,
        plain: false,
    };
    assert!(!message(decode(&with("hi", json!({"user_ids": [""]})), &anon)).mentions_me);
}

#[test]
fn an_edit_can_add_or_remove_the_mention_of_me() {
    ctx!(c);
    let mut t = Timeline::new();
    t.apply(&msg("$1", BOB, "hello", 1), &c);
    let mut ev = edit("$e", BOB, "$1", "hello @alice");
    ev["content"]["m.new_content"]["m.mentions"] = json!({"user_ids": [ME]});
    t.apply(&ev, &c);
    assert!(t.get("$1").unwrap().mentions_me);
    t.apply(&edit("$e2", BOB, "$1", "never mind"), &c);
    assert!(!t.get("$1").unwrap().mentions_me);
}

#[test]
fn an_edit_is_decoded_with_its_target() {
    ctx!(c);
    match decode(&edit("$e", BOB, "$1", "better"), &c) {
        Decoded::Edit {
            target,
            text,
            sender,
            ..
        } => {
            assert_eq!(
                (target.as_str(), text.as_str(), sender.as_str()),
                ("$1", "better", BOB)
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_edit_bundled_with_the_original_is_applied() {
    ctx!(c);
    let mut ev = msg("$1", BOB, "typo", 1);
    ev["unsigned"] = json!({"m.relations": {"m.replace": edit("$e", BOB, "$1", "fixed")}});
    let m = message(decode(&ev, &c));
    assert_eq!((m.text.as_str(), m.edited), ("fixed", true));
    // A bundled "edit" by someone else is not trusted.
    ev["unsigned"] = json!({"m.relations": {"m.replace": edit("$e", ME, "$1", "evil")}});
    let m = message(decode(&ev, &c));
    assert_eq!((m.text.as_str(), m.edited), ("typo", false));
}

#[test]
fn the_timeline_applies_edits_only_from_the_author() {
    ctx!(c);
    let mut t = Timeline::new();
    assert!(matches!(
        t.apply(&msg("$1", BOB, "one", 1), &c)[..],
        [Change::New(_)]
    ));
    assert!(t.apply(&edit("$e1", ME, "$1", "hijack"), &c).is_empty());
    assert_eq!(t.get("$1").unwrap().text, "one");
    let ch = t.apply(&edit("$e2", BOB, "$1", "two"), &c);
    match &ch[..] {
        [Change::Edited(m)] => assert_eq!((m.text.as_str(), m.edited), ("two", true)),
        other => panic!("{other:?}"),
    }
    // The same edit again changes nothing.
    assert!(t.apply(&edit("$e2", BOB, "$1", "two"), &c).is_empty());
}

#[test]
fn an_edit_of_an_unseen_message_asks_for_its_target() {
    ctx!(c);
    let mut t = Timeline::new();
    assert_eq!(
        t.apply(&edit("$e", BOB, "$old", "x"), &c),
        vec![Change::NeedsTarget("$old".into())]
    );
    assert_eq!(
        t.apply(&react("$r", BOB, "$old", "x"), &c),
        vec![Change::NeedsTarget("$old".into())]
    );
}

#[test]
fn reactions_are_counted_per_emoji_and_remember_mine() {
    ctx!(c);
    let mut t = Timeline::new();
    t.apply(&msg("$1", BOB, "hi", 1), &c);
    t.apply(&react("$r1", BOB, "$1", "👍"), &c);
    t.apply(&react("$r2", ME, "$1", "👍"), &c);
    let ch = t.apply(&react("$r3", BOB, "$1", "🎉"), &c);
    let Change::Reactions { reactions, .. } = &ch[0] else {
        panic!()
    };
    assert_eq!(
        reactions,
        &vec![
            Reaction {
                emoji: "👍".into(),
                count: 2,
                mine: true
            },
            Reaction {
                emoji: "🎉".into(),
                count: 1,
                mine: false
            },
        ]
    );
    // The same reaction event twice counts once.
    assert!(t.apply(&react("$r3", BOB, "$1", "🎉"), &c).is_empty());
    assert_eq!(t.own_reaction(ME, "$1", "👍").as_deref(), Some("$r2"));
    assert_eq!(t.own_reaction(ME, "$1", "🎉"), None);
}

#[test]
fn redacting_a_reaction_takes_it_back() {
    ctx!(c);
    let mut t = Timeline::new();
    t.apply(&msg("$1", BOB, "hi", 1), &c);
    t.apply(&react("$r1", ME, "$1", "👍"), &c);
    let ch = t.apply(&redact("$d", "$r1"), &c);
    match &ch[..] {
        [
            Change::Reactions {
                reactions, message, ..
            },
        ] => {
            assert!(reactions.is_empty());
            assert_eq!(message.0, "$1");
        }
        other => panic!("{other:?}"),
    }
    assert!(t.get("$1").unwrap().reactions.is_empty());
}

#[test]
fn redacting_a_message_leaves_a_tombstone() {
    ctx!(c);
    let mut t = Timeline::new();
    t.apply(&msg("$1", BOB, "secret", 1), &c);
    t.apply(&react("$r1", ME, "$1", "👍"), &c);
    let ch = t.apply(&redact("$d", "$1"), &c);
    assert!(matches!(&ch[..], [Change::Deleted { message, .. }] if message.0 == "$1"));
    let m = t.get("$1").unwrap();
    assert!(m.deleted && m.text.is_empty() && m.reactions.is_empty());
    // Deleting twice is quiet; an edit of a deleted message is ignored.
    assert!(t.apply(&redact("$d2", "$1"), &c).is_empty());
    assert!(t.apply(&edit("$e", BOB, "$1", "back"), &c).is_empty());
    // An unknown target is reported as deleted, so the interface can drop it.
    assert!(matches!(
        &t.apply(&redact("$d3", "$zzz"), &c)[..],
        [Change::Deleted { .. }]
    ));
}

/// The timeline is shared by all rooms: an event of another room that names a message, a
/// reaction or a vote of this one (any room member picks the ids) changes nothing here.
#[test]
fn events_of_another_room_never_touch_this_rooms_messages() {
    ctx!(a);
    let b = Ctx {
        room: "!other:example.invalid",
        ..a
    };
    let mut t = Timeline::new();
    t.apply(&msg("$1", BOB, "secret", 1), &a);
    t.apply(&react("$r1", ME, "$1", "👍"), &a);
    t.apply(&poll_start("$p", BOB, 10), &a);
    t.apply(&poll_vote("$v", ME, "$p", &["a1"], 11), &a);
    let before = (t.get("$1").cloned(), t.get("$p").cloned());
    for ev in [
        redact("$d1", "$1"),
        redact("$d2", "$r1"),
        redact("$d3", "$v"),
        redact("$d4", "$p"),
        react("$r2", BOB, "$1", "👎"),
        edit("$e", BOB, "$1", "forged"),
        poll_vote("$v2", BOB, "$p", &["a2"], 12),
        poll_end("$end", BOB, "$p", 13),
    ] {
        // At most the id is reported deleted in the other room, where nobody knows it.
        let ch = t.apply(&ev, &b);
        assert!(
            ch.iter()
                .all(|c| matches!(c, Change::Deleted { conversation, .. }
                if conversation.0 == b.room)),
            "{ev}: {ch:?}"
        );
    }
    assert_eq!((t.get("$1").cloned(), t.get("$p").cloned()), before);
    // A quote of another room's message gets neither its sender nor its text.
    let ev = json!({"type": "m.room.message", "event_id": "$a", "sender": ME,
        "content": {"msgtype": "m.text", "body": "noon",
            "m.relates_to": {"m.in_reply_to": {"event_id": "$1"}}}});
    let Change::New(m) = t.apply(&ev, &b).remove(0) else {
        panic!()
    };
    assert_eq!(m.reply_to.unwrap().preview, None);
    // In its own room the reaction and the vote are still taken back.
    assert!(matches!(
        &t.apply(&redact("$d5", "$r1"), &a)[..],
        [Change::Reactions { .. }]
    ));
    assert!(matches!(
        &t.apply(&redact("$d6", "$v"), &a)[..],
        [Change::Poll { .. }]
    ));
}

#[test]
fn a_reply_gets_the_name_and_preview_of_the_quoted_message() {
    ctx!(c);
    let mut t = Timeline::new();
    t.apply(&msg("$q", BOB, "what time?\nsecond line", 1), &c);
    let ev = json!({"type": "m.room.message", "event_id": "$a", "sender": ME,
        "content": {"msgtype": "m.text", "body": "noon",
            "m.relates_to": {"m.in_reply_to": {"event_id": "$q"}}}});
    let Change::New(m) = t.apply(&ev, &c).remove(0) else {
        panic!()
    };
    let r = m.reply_to.unwrap();
    assert_eq!(r.sender_name.as_deref(), Some("Bob"));
    assert_eq!(r.preview.as_deref(), Some("what time? second line"));
}

#[test]
fn the_timeline_forgets_the_oldest_beyond_its_bound() {
    ctx!(c);
    let mut t = Timeline::new();
    for i in 0..=MAX_ENTRIES {
        t.apply(&msg(&format!("${i}"), BOB, "x", 1), &c);
    }
    assert!(t.get("$0").is_none());
    assert!(t.get(&format!("${MAX_ENTRIES}")).is_some());
    assert_eq!(t.entries.len(), MAX_ENTRIES);
}

#[test]
fn history_in_one_batch_is_aggregated_in_order() {
    ctx!(c);
    let mut t = Timeline::new();
    let batch = [
        msg("$1", BOB, "one", 1),
        msg("$2", ME, "two", 2),
        react("$r", BOB, "$2", "❤"),
        edit("$e", BOB, "$1", "one!"),
        redact("$d", "$2"),
    ];
    for ev in &batch {
        t.apply(ev, &c);
    }
    let ids = vec!["$1".to_string(), "$2".to_string(), "$unknown".to_string()];
    let ms = t.messages(&ids, ROOM);
    assert_eq!(ms.len(), 2);
    assert_eq!((ms[0].text.as_str(), ms[0].edited), ("one!", true));
    assert!(ms[1].deleted);
}

#[test]
fn an_outgoing_edit_is_a_replacement_with_the_star_fallback() {
    let c = edit_content("$1", "fixed", &[BOB.to_string()], None);
    assert_eq!(c["body"], "* fixed");
    assert_eq!(c["m.new_content"]["body"], "fixed");
    assert_eq!(c["m.relates_to"]["rel_type"], "m.replace");
    assert_eq!(c["m.relates_to"]["event_id"], "$1");
    assert_eq!(c["m.new_content"]["m.mentions"]["user_ids"][0], BOB);
    assert!(
        edit_content("$1", "x", &[], None)
            .get("m.mentions")
            .is_none()
    );
}

#[test]
fn previews_are_one_short_line() {
    assert_eq!(preview_of("a\nb\tc"), "a b c");
    assert_eq!(preview_of(&"x".repeat(200)).chars().count(), PREVIEW_CHARS);
}

#[test]
fn a_reaction_without_a_key_or_with_another_relation_is_ignored() {
    ctx!(c);
    let ev = json!({"type": "m.reaction", "event_id": "$r", "sender": BOB,
        "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": "$1", "key": ""}}});
    assert_eq!(decode(&ev, &c), Decoded::Other);
    let ev = json!({"type": "m.reaction", "event_id": "$r", "sender": BOB,
        "content": {"m.relates_to": {"rel_type": "m.thread", "event_id": "$1", "key": "x"}}});
    assert_eq!(decode(&ev, &c), Decoded::Other);
}

#[test]
fn a_redaction_in_the_content_form_of_room_version_11_is_read() {
    ctx!(c);
    let ev = json!({"type": "m.room.redaction", "event_id": "$d", "sender": ME,
        "content": {"redacts": "$1"}});
    assert_eq!(
        decode(&ev, &c),
        Decoded::Redaction {
            target: "$1".into()
        }
    );
}

#[test]
fn an_event_whose_target_is_unknown_is_asked_for_again_but_changes_no_message() {
    // Found by the fuzzer (matrix_events, crash-691b9f90): an edit of an event that is not
    // in the timeline (here the edit itself) answers NeedsTarget each time it is applied,
    // and a redaction of an unknown id answers Deleted each time; neither stores anything.
    ctx!(c);
    let mut tl = Timeline::new();
    tl.apply(&msg("$1", BOB, "one", 1), &c);
    for ev in [
        edit("$2", BOB, "$2", "two"),
        react("$3", ME, "$nope", "+"),
        redact("$4", "$nope"),
    ] {
        let first = tl.apply(&ev, &c);
        let second = tl.apply(&ev, &c);
        assert!(!first.is_empty() && !second.is_empty(), "{ev}");
        for change in first.iter().chain(&second) {
            assert!(
                matches!(change, Change::NeedsTarget(_) | Change::Deleted { .. }),
                "{change:?}"
            );
        }
    }
    assert_eq!(tl.get("$1").unwrap().text, "one");
}

#[test]
fn a_reply_in_a_thread_names_its_root_and_is_no_quote() {
    ctx!(c);
    let with = |rel: Value| {
        json!({"type": "m.room.message", "event_id": "$r", "sender": BOB,
            "content": {"msgtype": "m.text", "body": "in the thread", "m.relates_to": rel}})
    };
    // What this backend sends: the thread, the root as the fallback quote.
    let m = message(decode(&with(crate::convo::thread_relation("$root")), &c));
    assert_eq!(m.thread_root, Some(MessageId("$root".into())));
    assert!(m.reply_to.is_none(), "the fallback is not a quote");
    // A real quote inside the thread stays a quote.
    let m = message(decode(
        &with(json!({"rel_type": "m.thread", "event_id": "$root",
            "m.in_reply_to": {"event_id": "$other"}})),
        &c,
    ));
    assert_eq!(m.thread_root, Some(MessageId("$root".into())));
    assert_eq!(m.reply_to.unwrap().id.0, "$other");
    // A plain reply is no thread.
    let m = message(decode(
        &with(json!({"m.in_reply_to": {"event_id": "$q"}})),
        &c,
    ));
    assert!(m.thread_root.is_none());
    assert_eq!(m.reply_to.unwrap().id.0, "$q");
    // Hostile shapes: no root, no panic.
    for bad in [
        json!(null),
        json!("x"),
        json!({"rel_type": "m.thread"}),
        json!({"rel_type": "m.thread", "event_id": 7}),
        json!({"rel_type": "m.thread", "event_id": ""}),
        json!({"rel_type": "m.thread", "event_id": "not an id"}),
        json!({"rel_type": ["m.thread"], "event_id": "$x"}),
    ] {
        assert!(message(decode(&with(bad), &c)).thread_root.is_none());
    }
}

// ---- polls ----

fn poll_start(id: &str, sender: &str, ts: i64) -> Value {
    json!({"type": "org.matrix.msc3381.poll.start", "event_id": id, "sender": sender,
    "origin_server_ts": ts,
    "content": crate::poll::start_content(&whinchat_protocol::NewPoll {
        question: "Lunch?".into(),
        options: vec!["Soup".into(), "Salad".into()],
        multiple: false,
    })})
}

fn poll_vote(id: &str, sender: &str, target: &str, answers: &[&str], ts: i64) -> Value {
    json!({"type": "org.matrix.msc3381.poll.response", "event_id": id, "sender": sender,
        "origin_server_ts": ts,
        "content": crate::poll::response_content(
            target, &answers.iter().map(ToString::to_string).collect::<Vec<_>>())})
}

fn poll_end(id: &str, sender: &str, target: &str, ts: i64) -> Value {
    json!({"type": "org.matrix.msc3381.poll.end", "event_id": id, "sender": sender,
        "origin_server_ts": ts, "content": crate::poll::end_content(target, "ended")})
}

fn poll_of(change: &Change) -> &whinchat_protocol::Poll {
    match change {
        Change::Poll { poll, .. } => poll,
        other => panic!("not a poll change: {other:?}"),
    }
}

#[test]
fn a_poll_is_a_message_and_its_votes_change_its_counts() {
    ctx!(c);
    let mut tl = Timeline::new();
    let new = tl.apply(&poll_start("$p", BOB, 10), &c);
    let Change::New(m) = &new[0] else {
        panic!("a message")
    };
    let poll = m.poll.as_ref().unwrap();
    assert_eq!(poll.question, "Lunch?");
    assert_eq!(poll.options.len(), 2);
    assert!(
        m.text.contains("Lunch?"),
        "the fallback text is the message text"
    );
    assert!(poll.options.iter().all(|o| o.votes == 0 && !o.mine));

    let ch = tl.apply(&poll_vote("$v1", ME, "$p", &["a1"], 11), &c);
    let p = poll_of(&ch[0]);
    assert_eq!((p.options[0].votes, p.options[0].mine), (1, true));
    let ch = tl.apply(&poll_vote("$v2", BOB, "$p", &["a2"], 12), &c);
    assert_eq!(poll_of(&ch[0]).options[1].votes, 1);
    assert_eq!(
        tl.get("$p").unwrap().poll.as_ref().unwrap().options[0].votes,
        1
    );
    // Twice is the same: no change the second time.
    assert!(
        tl.apply(&poll_vote("$v2", BOB, "$p", &["a2"], 12), &c)
            .is_empty()
    );
    // The creator ends it; the counts stay and the poll is closed.
    let ch = tl.apply(&poll_end("$e", BOB, "$p", 20), &c);
    assert!(poll_of(&ch[0]).closed);
    assert!(tl.poll_closed("$p"));
    assert!(
        tl.apply(&poll_vote("$v3", ME, "$p", &["a2"], 30), &c)
            .is_empty()
    );
    assert!(tl.apply(&poll_end("$e2", BOB, "$p", 21), &c).is_empty());
}

#[test]
fn someone_else_cannot_end_the_poll_and_a_vote_on_a_plain_message_is_nothing() {
    ctx!(c);
    let mut tl = Timeline::new();
    tl.apply(&poll_start("$p", BOB, 10), &c);
    tl.apply(&msg("$m", BOB, "hello", 11), &c);
    assert!(tl.apply(&poll_end("$e", ME, "$p", 20), &c).is_empty());
    assert!(!tl.poll_closed("$p"));
    assert!(
        tl.apply(&poll_vote("$v", ME, "$m", &["a1"], 21), &c)
            .is_empty()
    );
    assert!(tl.apply(&poll_end("$e", BOB, "$m", 22), &c).is_empty());
    assert!(tl.poll_is_by("$p", BOB) && !tl.poll_is_by("$p", ME));
    assert!(tl.poll_spec("$m").is_none());
}

#[test]
fn a_vote_for_a_poll_that_is_not_seen_asks_for_it() {
    ctx!(c);
    let mut tl = Timeline::new();
    let ch = tl.apply(&poll_vote("$v", ME, "$old", &["a1"], 5), &c);
    assert_eq!(ch, vec![Change::NeedsTarget("$old".into())]);
    let ch = tl.apply(&poll_end("$e", BOB, "$old", 6), &c);
    assert_eq!(ch, vec![Change::NeedsTarget("$old".into())]);
}

#[test]
fn a_redacted_vote_is_not_counted_and_a_redacted_poll_is_a_tombstone() {
    ctx!(c);
    let mut tl = Timeline::new();
    tl.apply(&poll_start("$p", BOB, 10), &c);
    tl.apply(&poll_vote("$v", ME, "$p", &["a1"], 11), &c);
    let ch = tl.apply(&redact("$r", "$v"), &c);
    assert_eq!(poll_of(&ch[0]).options[0].votes, 0);
    let ch = tl.apply(&redact("$r2", "$p"), &c);
    assert!(matches!(ch[0], Change::Deleted { .. }));
    assert!(tl.get("$p").unwrap().poll.is_none());
    assert!(
        tl.apply(&poll_vote("$v9", ME, "$p", &["a1"], 40), &c)
            .is_empty()
    );
}

#[test]
fn a_poll_that_arrives_redacted_or_broken_is_a_tombstone_or_nothing() {
    ctx!(c);
    let mut redacted = poll_start("$p", BOB, 10);
    redacted["content"] = json!({});
    redacted["unsigned"] = json!({"redacted_because": {"event_id": "$r"}});
    assert!(message(decode(&redacted, &c)).deleted);
    let mut broken = poll_start("$q", BOB, 10);
    broken["content"] = json!({"org.matrix.msc3381.poll.start": {"question": {}, "answers": 5}});
    assert!(matches!(decode(&broken, &c), Decoded::Other));
    // A response without a reference is not a vote.
    let mut lone = poll_vote("$v", ME, "$p", &["a1"], 11);
    lone["content"] = json!({"org.matrix.msc3381.poll.response": {"answers": ["a1"]}});
    assert!(matches!(decode(&lone, &c), Decoded::Other));
    // The stable names decode as well.
    let mut stable = poll_start("$s", BOB, 12);
    stable["type"] = json!("m.poll.start");
    stable["content"] = json!({"m.poll": {"kind": "m.disclosed", "max_selections": 1,
        "question": {"m.text": "Stable?"},
        "answers": [{"m.id": "x", "m.text": "Yes"}, {"m.id": "y", "m.text": "No"}]},
        "m.text": "Stable?"});
    let m = message(decode(&stable, &c));
    assert_eq!(m.poll.unwrap().question, "Stable?");
}

#[test]
fn malformed_reactions_change_nothing() {
    ctx!(c);
    let mut t = Timeline::new();
    t.apply(&msg("$1", BOB, "hi", 1), &c);
    for content in [
        json!({}),
        json!({"m.relates_to": "x"}),
        json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": "$1"}}),
        json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": "$1", "key": ""}}),
        json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": "$1", "key": 5}}),
        json!({"m.relates_to": {"rel_type": "m.replace", "event_id": "$1", "key": "x"}}),
        json!({"m.relates_to": {"rel_type": "m.annotation", "key": "x"}}),
    ] {
        let ev = json!({"type": "m.reaction", "event_id": "$bad", "sender": BOB,
            "origin_server_ts": 5, "content": content});
        assert!(t.apply(&ev, &c).is_empty(), "{content}");
    }
}

#[test]
fn a_long_reaction_key_is_kept_as_it_is_and_never_merges_with_another() {
    ctx!(c);
    let mut t = Timeline::new();
    t.apply(&msg("$1", BOB, "hi", 1), &c);
    let long = "x".repeat(300);
    t.apply(&react("$r1", BOB, "$1", &long), &c);
    let ch = t.apply(&react("$r2", ME, "$1", &format!("{long}y")), &c);
    let Change::Reactions { reactions, .. } = &ch[0] else {
        panic!()
    };
    assert_eq!(reactions.len(), 2, "two keys are two reactions");
}

/// Anybody in the room picks the keys: a key longer than the bound is dropped, so the
/// capped number of keys cannot make a message outgrow a frame.
#[test]
fn a_reaction_key_beyond_the_byte_bound_is_ignored() {
    ctx!(c);
    let mut t = Timeline::new();
    t.apply(&msg("$1", BOB, "hi", 1), &c);
    for i in 0..MAX_REACTION_KEYS {
        let key = format!("{i:03}{}", "x".repeat(60_000));
        assert!(
            t.apply(&react(&format!("$r{i}"), BOB, "$1", &key), &c)
                .is_empty()
        );
    }
    let edge = "y".repeat(MAX_REACTION_KEY_BYTES);
    assert_eq!(t.apply(&react("$edge", BOB, "$1", &edge), &c).len(), 1);
    assert!(
        t.apply(&react("$over", BOB, "$1", &format!("{edge}y")), &c)
            .is_empty()
    );
    let bytes: usize = t
        .get("$1")
        .unwrap()
        .reactions
        .iter()
        .map(|r| r.emoji.len())
        .sum();
    assert_eq!(bytes, MAX_REACTION_KEY_BYTES);
}

/// A server can send any number of reactions: one person counts once per key, the
/// reactions of a message are capped, and a replaced vote is forgotten.
#[test]
fn reactions_count_each_person_once_and_are_capped() {
    ctx!(c);
    let mut t = Timeline::new();
    t.apply(&msg("$1", BOB, "hi", 1), &c);
    for i in 0..1000 {
        t.apply(&react(&format!("$b{i}"), BOB, "$1", "👍"), &c);
    }
    assert_eq!(t.get("$1").unwrap().reactions[0].count, 1);
    for i in 0..(MAX_REACTIONS + 50) {
        t.apply(
            &react(&format!("$u{i}"), &format!("@u{i}:x"), "$1", "🎉"),
            &c,
        );
    }
    let total: u32 = t.get("$1").unwrap().reactions.iter().map(|r| r.count).sum();
    // Bob's copies take room but count once.
    assert_eq!(total as usize, MAX_REACTIONS - (MAX_REACTION_COPIES - 1));
    assert_eq!(t.reaction_target.len(), MAX_REACTIONS);
    // The counts kept step by step are the counts of all reactions kept.
    assert_eq!(
        t.get("$1").unwrap().reactions,
        reaction_list(ME, &t.entries["$1"].reactions)
    );
    t.apply(&poll_start("$p", BOB, 10), &c);
    for i in 0..100 {
        t.apply(
            &poll_vote(&format!("$v{i:03}"), ME, "$p", &["a1"], 11 + i),
            &c,
        );
    }
    assert_eq!(t.vote_target.len(), 1);
    // The vote in still counts and is taken back by its redaction.
    let ch = t.apply(&redact("$d", "$v099"), &c);
    assert_eq!(poll_of(&ch[0]).options[0].votes, 0);
}

/// Two events of one person with the same key (two devices, a retry) count once, and
/// taking back one of them leaves the reaction counted until the last is gone.
#[test]
fn a_repeated_reaction_counts_once_until_its_last_copy_is_taken_back() {
    ctx!(c);
    let mut t = Timeline::new();
    t.apply(&msg("$1", BOB, "hi", 1), &c);
    t.apply(&react("$r1", BOB, "$1", "👍"), &c);
    assert!(t.apply(&react("$r2", BOB, "$1", "👍"), &c).is_empty());
    assert_eq!(t.get("$1").unwrap().reactions[0].count, 1);
    match &t.apply(&redact("$d1", "$r1"), &c)[..] {
        [Change::Reactions { reactions, .. }] => assert_eq!(reactions[0].count, 1),
        other => panic!("{other:?}"),
    }
    match &t.apply(&redact("$d2", "$r2"), &c)[..] {
        [Change::Reactions { reactions, .. }] => assert!(reactions.is_empty()),
        other => panic!("{other:?}"),
    }
    // Copies are bounded.
    for i in 0..100 {
        t.apply(&react(&format!("$c{i}"), BOB, "$1", "🎉"), &c);
    }
    assert_eq!(t.entries["$1"].reactions.len(), MAX_REACTION_COPIES);
}

#[test]
fn the_different_reaction_keys_of_a_message_are_capped() {
    ctx!(c);
    let mut t = Timeline::new();
    t.apply(&msg("$1", BOB, "hi", 1), &c);
    for i in 0..MAX_REACTION_KEYS {
        t.apply(&react(&format!("$r{i}"), BOB, "$1", &format!("k{i}")), &c);
    }
    // One more key changes nothing; a key already there still counts.
    assert!(t.apply(&react("$new", BOB, "$1", "new"), &c).is_empty());
    let ch = t.apply(&react("$again", ME, "$1", "k0"), &c);
    let Change::Reactions { reactions, .. } = &ch[0] else {
        panic!()
    };
    assert_eq!(reactions.len(), MAX_REACTION_KEYS);
    assert_eq!((reactions[0].count, reactions[0].mine), (2, true));
}

#[test]
fn an_outgoing_edit_carries_the_html_in_both_copies() {
    let c = edit_content("$1", "fixed", &[], Some("<b>fixed</b>"));
    assert_eq!(c["m.new_content"]["format"], "org.matrix.custom.html");
    assert_eq!(c["m.new_content"]["formatted_body"], "<b>fixed</b>");
    assert_eq!(c["formatted_body"], "* <b>fixed</b>");
    // Read back as an incoming edit it is the source syntax.
    let t = Ctx {
        own: BOB,
        room: "!r:example.invalid",
        names: &HashMap::new(),
        plain: false,
    };
    let ev = json!({ "type": "m.room.message", "event_id": "$e", "sender": BOB, "content": c });
    let Decoded::Edit { text, .. } = decode(&ev, &t) else {
        panic!("not an edit");
    };
    assert_eq!(text, "**fixed**");
}

#[test]
fn a_message_with_html_is_shown_as_source_and_a_reply_fallback_is_dropped() {
    let t = Ctx {
        own: BOB,
        room: "!r:example.invalid",
        names: &HashMap::new(),
        plain: false,
    };
    let ev = json!({ "type": "m.room.message", "event_id": "$m", "sender": BOB, "content": {
        "msgtype": "m.text",
        "body": "> <@a:example.invalid> old\n\nnew",
        "format": "org.matrix.custom.html",
        "formatted_body": "<mx-reply><blockquote>old</blockquote></mx-reply><i>new</i> <script>x</script>",
        "m.relates_to": { "m.in_reply_to": { "event_id": "$q" } },
    }});
    let Decoded::Message(m) = decode(&ev, &t) else {
        panic!("not a message");
    };
    assert_eq!(m.text, "*new*");
}

/// A message first seen as undecryptable (its key came later, or from the key backup) is
/// replaced by its decrypted form once, with the reactions it has; then nothing changes.
#[test]
fn a_placeholder_is_replaced_when_the_message_comes_decrypted() {
    ctx!(c);
    let mut t = Timeline::new();
    let sealed = json!({"type": "m.room.encrypted", "event_id": "$1", "sender": BOB,
        "origin_server_ts": 3, "content": {"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "x"}});
    assert!(matches!(t.apply(&sealed, &c)[..], [Change::New(_)]));
    t.apply(&react("$r", ME, "$1", "👍"), &c);
    assert!(t.apply(&sealed, &c).is_empty());
    let opened = msg("$1", BOB, "hello", 3);
    match &t.apply(&opened, &c)[..] {
        [Change::Edited(m)] => {
            assert_eq!(m.text, "hello");
            assert_eq!(m.reactions.len(), 1);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(t.get("$1").unwrap().text, "hello");
    assert!(t.apply(&opened, &c).is_empty());
    assert!(t.apply(&sealed, &c).is_empty());
    assert_eq!(t.get("$1").unwrap().text, "hello");
    // A message that came readable is never replaced by another event with its id.
    assert!(t.apply(&msg("$1", BOB, "other", 3), &c).is_empty());
    // Another sender cannot fill a placeholder.
    let sealed2 = json!({"type": "m.room.encrypted", "event_id": "$2", "sender": BOB,
        "origin_server_ts": 4, "content": {"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "x"}});
    t.apply(&sealed2, &c);
    assert!(t.apply(&msg("$2", ME, "spoof", 4), &c).is_empty());
    assert_eq!(t.get("$2").unwrap().text, UNDECRYPTABLE);
}

/// The timeline is shared by all rooms: an event of another room with the id and sender of
/// a placeholder never fills it.
#[test]
fn a_placeholder_is_not_filled_from_another_room() {
    ctx!(c);
    let b = Ctx {
        room: "!other:example.invalid",
        ..c
    };
    let mut t = Timeline::new();
    let sealed = json!({"type": "m.room.encrypted", "event_id": "$1", "sender": BOB,
        "origin_server_ts": 3, "content": {"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "x"}});
    t.apply(&sealed, &c);
    assert!(t.apply(&msg("$1", BOB, "forged", 3), &b).is_empty());
    assert_eq!(t.get("$1").unwrap().text, UNDECRYPTABLE);
    assert_eq!(t.get("$1").unwrap().conversation.0, ROOM);
    // In its own room it is still filled.
    assert!(matches!(
        t.apply(&msg("$1", BOB, "hello", 3), &c)[..],
        [Change::Edited(_)]
    ));
}

/// A message, an edit and a poll that came in plain into an encrypted room are marked;
/// a deleted one stays empty.
#[test]
fn a_plain_event_in_an_encrypted_room_is_marked() {
    let n = names();
    let c = Ctx {
        own: ME,
        room: ROOM,
        names: &n,
        plain: true,
    };
    let m = message(decode(&msg("$1", BOB, "hi", 1), &c));
    assert_eq!(m.text, format!("{NOT_ENCRYPTED}hi"));
    match decode(&edit("$2", BOB, "$1", "two"), &c) {
        Decoded::Edit { text, .. } => assert_eq!(text, format!("{NOT_ENCRYPTED}two")),
        other => panic!("{other:?}"),
    }
    let p = message(decode(&poll_start("$p", BOB, 2), &c));
    assert!(p.text.starts_with(NOT_ENCRYPTED), "{}", p.text);
    let gone = json!({"type": "m.room.message", "event_id": "$3", "sender": BOB,
        "content": {}, "unsigned": {"redacted_because": {}}});
    assert_eq!(message(decode(&gone, &c)).text, "");
}

/// A name shown with the id (two members share it) still finds the bare name in the text.
#[test]
fn a_shared_name_shown_with_the_id_is_found_bare_in_the_text() {
    let n: HashMap<String, String> = [(BOB.to_string(), format!("Robert ({BOB})"))].into();
    let ms = find_mentions("thanks Robert!", &[BOB], &n);
    assert_eq!(ms.len(), 1);
    assert_eq!((ms[0].start, ms[0].len), (7, 6));
}

#[test]
fn a_message_of_another_room_never_answers_for_this_one() {
    let n = names();
    let other = Ctx {
        own: ME,
        room: "!other:example.invalid",
        names: &n,
        plain: false,
    };
    let encrypted = Ctx {
        own: ME,
        room: ROOM,
        names: &n,
        plain: true,
    };
    let mut t = Timeline::new();
    // A plain message of an unencrypted room, then the same event id in the history of an
    // encrypted room: the stored message of the other room must not stand in for it.
    t.apply(&msg("$e", BOB, "forged", 1), &other);
    t.apply(&msg("$e", BOB, "forged", 1), &encrypted);
    assert!(t.messages(&["$e".to_string()], ROOM).is_empty());
    assert_eq!(
        t.messages(&["$e".to_string()], "!other:example.invalid")
            .len(),
        1
    );
}
