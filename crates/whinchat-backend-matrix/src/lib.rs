// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Backend for Matrix (backend id `matrix`) on matrix-rust-sdk.

// (The SDK's client types nest deeply; the compiler's auto-trait check needs room.)
#![recursion_limit = "256"]

mod backend;
mod client;
mod convo;
mod decode;
mod observe;
mod ops;
mod poll;
mod profile;
mod rich;
mod secret;
mod server;
mod spaces;
mod sso;
mod sync;
mod verify;

#[cfg(feature = "test-support")]
pub mod test_support;

pub use backend::{ID, MatrixBackend, MatrixFactory};

/// The port of the homeserver a profile was signed in on, read from its
/// profile file. The host's sandbox allows TCP to this port (Landlock filters
/// ports, not hosts) when the interface did not pass the server as an option.
#[must_use]
pub fn stored_server_port(profile: &str) -> Option<u16> {
    profile::check_name(profile).ok()?;
    let dir = profile::default_dir()?;
    profile::read_server(&dir, profile).map(|s| s.port())
}

/// The decoders of what a homeserver sends and of the files that name it, for
/// the fuzzers in `fuzz/` only (`cfg(fuzzing)`, set by cargo-fuzz; never in a
/// normal build).
#[cfg(fuzzing)]
#[doc(hidden)]
pub mod fuzzing {
    use std::collections::HashMap;

    use serde_json::Value;
    use whinchat_protocol::SecurityPolicy;

    use crate::decode::{
        Ctx, Timeline, decode, edit_content, find_mentions, local_part, preview_of,
        strip_reply_fallback,
    };

    /// Events as the homeserver sends them: one event, a list of events, or a
    /// sync-like object. Every event is decoded and applied twice to one
    /// timeline; the second time changes no stored message.
    pub fn events(data: &[u8]) {
        let Ok(v) = serde_json::from_slice::<Value>(data) else {
            return;
        };
        let mut names = HashMap::new();
        names.insert("@a:example.invalid".to_string(), "Demo A".to_string());
        let ctx = Ctx {
            own: "@a:example.invalid",
            room: "!r:example.invalid",
            names: &names,
        };
        let mut list = Vec::new();
        collect(&v, &mut list, 0);
        let mut tl = Timeline::new();
        for ev in list {
            let _ = decode(ev, &ctx);
            // The pins of a room, a thread relation and the poll parts read the same text.
            let _ = crate::convo::pins_of_event(ev);
            if let Some(content) = ev.get("content") {
                let _ = crate::convo::thread_root_of(content);
                let _ = crate::poll::parse_start(content);
                let _ = crate::poll::parse_response(content);
            }
            let _ = tl.apply(ev, &ctx);
            assert!(
                tl.apply(ev, &ctx).iter().all(|c| matches!(
                    c,
                    crate::decode::Change::NeedsTarget(_) | crate::decode::Change::Deleted { .. }
                )),
                "an event applied twice changed the timeline"
            );
        }
    }

    /// The events inside `v`: itself when it has a `type`, the elements of an
    /// array, the `events` lists and the room timelines of a sync object.
    fn collect<'a>(v: &'a Value, out: &mut Vec<&'a Value>, depth: usize) {
        if depth > 6 || out.len() > 512 {
            return;
        }
        match v {
            Value::Array(a) => a.iter().for_each(|e| collect(e, out, depth + 1)),
            Value::Object(o) => {
                if o.contains_key("type") {
                    out.push(v);
                }
                for k in ["events", "chunk", "timeline", "rooms", "join", "unsigned"] {
                    if let Some(x) = o.get(k) {
                        collect(x, out, depth + 1);
                    }
                }
                if depth <= 3 {
                    for x in o.values() {
                        if x.is_object() {
                            collect(x, out, depth + 1);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// The text helpers: reply fallback, mentions, previews, and the content of
    /// an edit, which must decode again as an edit of its target.
    pub fn text(input: &str) {
        let (a, b) = input.split_once('\n').unwrap_or((input, ""));
        let _ = strip_reply_fallback(input);
        let _ = preview_of(input);
        let _ = local_part(a);
        let names = HashMap::from([(a.to_string(), b.to_string())]);
        let ids = [a, b];
        for m in find_mentions(input, &ids, &names) {
            // A range found is a range of the text.
            assert!(m.start + m.len <= input.chars().count());
        }
        let content = edit_content("$t:example.invalid", input, &[a.to_string()], None);
        let ev = serde_json::json!({
            "type": "m.room.message",
            "event_id": "$e:example.invalid",
            "sender": "@a:example.invalid",
            "content": content,
        });
        let names = HashMap::new();
        let ctx = Ctx {
            own: "@a:example.invalid",
            room: "!r:example.invalid",
            names: &names,
        };
        let _ = decode(&ev, &ctx);
    }

    /// A homeserver address as the person typed it, under both policies.
    pub fn server(input: &str) {
        for allow_unprotected in [false, true] {
            let policy = SecurityPolicy {
                allow_unprotected,
                ..Default::default()
            };
            if let Ok(s) = crate::server::Server::parse(input, policy) {
                let _ = (s.host(), s.port(), s.is_https());
                // What a good address prints parses again to the same server.
                assert_eq!(
                    crate::server::Server::parse(s.as_str(), policy)
                        .ok()
                        .map(|x| x.as_str().to_string()),
                    Some(s.as_str().to_string())
                );
            }
        }
    }

    /// The answer of `GET /_matrix/client/v3/login`: the options are bounded,
    /// and every provider id they list is usable as a path segment.
    pub fn login_flows(data: &[u8]) {
        if let Ok(o) = crate::sso::parse_login_flows(data) {
            assert!(o.providers.len() <= crate::sso::MAX_PROVIDERS);
            let redirect = crate::sso::check_redirect("http://127.0.0.1:4000/sso/n").unwrap();
            let server =
                crate::server::Server::parse("https://example.invalid", SecurityPolicy::default())
                    .unwrap();
            for p in &o.providers {
                let page = crate::sso::sso_page(&server, Some(&p.id), &redirect)
                    .expect("a listed provider builds a page");
                assert!(
                    page.starts_with(
                        "https://example.invalid/_matrix/client/v3/login/sso/redirect/"
                    )
                );
            }
        }
    }

    /// The answer of `/hierarchy`, and the state events of a space.
    pub fn hierarchy(data: &[u8]) {
        if let Ok(page) = crate::spaces::parse_hierarchy(data, "!s:example.invalid") {
            assert!(page.rooms.len() <= crate::spaces::MAX_HIERARCHY);
            for r in &page.rooms {
                assert!(crate::spaces::good_room_id(&r.id.0));
                assert!(r.via.len() <= 8);
            }
        }
        if let Ok(v) = serde_json::from_slice::<Value>(data) {
            let list = v.as_array().cloned().unwrap_or_else(|| vec![v]);
            assert!(crate::spaces::parse_children(&list).len() <= crate::spaces::MAX_CHILDREN);
            let _ = crate::spaces::parse_parent_claims(&list);
        }
    }

    /// The address the browser arrived at, against the loopback address given
    /// to the server: a token comes only from exactly that address.
    pub fn sso_address(text: &str) {
        let redirect = crate::sso::check_redirect("http://127.0.0.1:4000/sso/n").unwrap();
        if let Ok(t) = crate::sso::login_token(text, &redirect) {
            assert!(!t.expose().is_empty() && t.expose().len() <= 4096);
            assert!(text.contains("127.0.0.1:4000/sso/n"));
        }
        // An accepted redirect is the text itself: no whitespace or control
        // character the URL parser could have dropped.
        if crate::sso::check_redirect(text).is_ok() {
            assert!(!text.chars().any(|c| c.is_control() || c.is_whitespace()));
        }
    }

    /// A profile file's bytes.
    pub fn profile(bytes: &[u8]) {
        let dir = std::env::temp_dir().join(format!("whinchat-fuzz-matrix-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(crate::profile::path(&dir, "p"), bytes);
        let _ = crate::profile::read_server(&dir, "p");
    }

    /// The stored sign-in as the keyring hands it back.
    pub fn stored(text: &str) {
        let _ = serde_json::from_str::<crate::secret::Stored>(text);
    }
}
