// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The decoders of the server's answers and frames, and the writers of what goes out, as one
//! entry each for the fuzz target `mm_events` (`fuzz/`; built with `cfg(fuzzing)`) and for the
//! hostile-input test of this crate (built with `cfg(test)`, it runs the seeds of the target and
//! some inputs of its own through the same functions). Never in a normal build.

use std::collections::HashMap;

use whinchat_protocol::{OutgoingMessage, SecurityPolicy};

use crate::api::{self, Channel, Ctx, FileInfo, Member, Post, PostList, PostReaction, Team, User};
use crate::client::Resp;
use crate::secret::Stored;
use crate::ws::{self, Item};

fn ctx_for<'a>(
    names: &'a dyn Fn(&str) -> Option<String>,
    usernames: &'a HashMap<String, String>,
) -> Ctx<'a> {
    Ctx {
        own: "me",
        names,
        usernames,
    }
}

/// A frame of the WebSocket, and the answers of the REST API as JSON.
pub fn events(data: &[u8]) {
    let names = |id: &str| (!id.is_empty()).then(|| format!("user {id}"));
    let usernames: HashMap<String, String> = [("bob".to_string(), "u2".to_string())]
        .into_iter()
        .collect();
    let ctx = ctx_for(&names, &usernames);
    if let Ok(text) = std::str::from_utf8(data)
        && let Some(frame) = ws::parse_frame(text)
    {
        for item in ws::items(&frame, "me") {
            match item {
                Item::Posted { post, mentions_me } => {
                    let m = api::message_from(&post, &ctx, mentions_me);
                    // A deleted post shows no text.
                    assert!(post.delete_at == 0 || (m.deleted && m.text.is_empty()));
                }
                Item::Edited(post) => {
                    let _ = api::message_from(&post, &ctx, false);
                    let _ = post.touched_at();
                }
                _ => {}
            }
        }
    }
    if let Ok(p) = serde_json::from_slice::<Post>(data) {
        let _ = api::message_from(&p, &ctx, false);
    }
    if let Ok(list) = serde_json::from_slice::<PostList>(data) {
        let ordered = list.oldest_first();
        assert!(ordered.windows(2).all(|w| w[0].create_at <= w[1].create_at));
        for p in list.listed() {
            let _ = api::message_from(p, &ctx, false);
        }
    }
    if let Ok(channels) = serde_json::from_slice::<Vec<Channel>>(data) {
        let members: Vec<Member> = serde_json::from_slice(data).unwrap_or_default();
        for c in &channels {
            let member = members.iter().find(|m| m.channel_id == c.id);
            let _ = api::conversation_from(c, member, "me", &names, Some("team"));
            let _ = api::other_of_direct(&c.name, "me");
        }
    }
    let _ = serde_json::from_slice::<Vec<Team>>(data);
    if let Ok(users) = serde_json::from_slice::<Vec<User>>(data) {
        for u in &users {
            let _ = u.display();
        }
    }
    if let Ok(f) = serde_json::from_slice::<FileInfo>(data) {
        let _ = api::attachment_from(&f);
    }
    if let Ok(r) = serde_json::from_slice::<Vec<PostReaction>>(data) {
        let _ = api::reactions_from(&r, "me");
    }
    // The answer of a login or a call, as the error handling reads it.
    let resp = Resp {
        status: 400,
        body: data.to_vec(),
        token: None,
        wait_secs: None,
        remaining: None,
    };
    let _ = resp.error_id();
}

/// Text that goes into the writers and finders: mentions, emoji names, ids, the second factor.
pub fn text(s: &str) {
    let names: HashMap<String, String> = s
        .split_whitespace()
        .filter_map(|w| w.strip_prefix('@'))
        .map(|n| (n.to_ascii_lowercase(), "u1".to_string()))
        .collect();
    let found = api::find_mentions(s, &names);
    let chars = s.chars().count();
    for m in &found {
        assert!(m.start + m.len <= chars);
    }
    let _ = crate::emoji::glyph(s);
    let _ = crate::emoji::name_of(s);
    let _ = crate::emoji::valid_name(s);
    let _ = api::valid_id(s);
    let _ = crate::login::split_code(s);
    let msg = OutgoingMessage {
        text: s.to_string(),
        mentions: found,
        ..OutgoingMessage::default()
    };
    let ids: HashMap<String, String> = [("u1".to_string(), "someone".to_string())]
        .into_iter()
        .collect();
    if let Ok(wire) = crate::rich::wire_message(&msg, &ids) {
        assert!(wire.chars().count() <= crate::rich::MAX_POST_CHARS);
    }
    let _ = crate::rich::mentioned(&msg);
}

/// A server address as the person typed it, under both policies.
pub fn server(input: &str) {
    for allow_unprotected in [false, true] {
        let policy = SecurityPolicy {
            allow_unprotected,
            ..Default::default()
        };
        if let Ok(s) = crate::server::Server::parse(input, policy) {
            let _ = (
                s.host(),
                s.port(),
                s.is_https(),
                s.endpoint("/x"),
                s.api("/users/me"),
            );
            let ws = s.websocket_url();
            assert!(ws.starts_with("ws://") || ws.starts_with("wss://"));
            // What a good address prints parses again to the same server.
            assert_eq!(
                crate::server::Server::parse(s.as_str(), policy).ok(),
                Some(s)
            );
        }
    }
}

/// The stored sign-in: whatever reads is never printed with its token.
pub fn stored(input: &str) {
    if let Ok(s) = serde_json::from_str::<Stored>(input) {
        let shown = format!("{s:?}");
        let token = s.token.expose();
        assert!(token.len() < 8 || !shown.contains(token));
    }
}
