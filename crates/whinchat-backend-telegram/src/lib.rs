// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Backend for Telegram (backend id `telegram`), over TDLib's JSON interface.
//!
//! # TDLib
//!
//! Telegram's protocol is not reimplemented: the official client library
//! TDLib (Boost Software License 1.0) does it. This crate loads `libtdjson`
//! with `dlopen` at run time ([`tdjson`]) and speaks JSON to it through the
//! small [`TdClient`] trait, so the workspace builds and tests without TDLib
//! and a machine without it only fails when a Telegram account is used. The
//! tests run against a scripted fake client; the `dlopen` layer has **not**
//! been run against a real library yet. See `docs/telegram.md`.
//!
//! # Not configured without your own API key
//!
//! Telegram asks every application for an API id and hash that the developer
//! gets for free at <https://my.telegram.org>. They are never part of this
//! repository: they come from `WHINCHAT_TELEGRAM_API_ID` and
//! `WHINCHAT_TELEGRAM_API_HASH`, or from the keyring entry `telegram-api`.
//! Without them every sign-in fails with `ErrorKind::SignInBlocked` and a text
//! that points to `docs/telegram.md`.
//!
//! # Sign-in
//!
//! Stepwise (`Capabilities::stepwise_sign_in`, `Backend::continue_sign_in`):
//! phone number, then the code Telegram sends, then (if the account has one)
//! the two-step password. `SignInPrompt::user_code` names what is asked for
//! (`phone`, `code`, `password`); `needs_response` is always true.
//!
//! # Data at rest
//!
//! TDLib's database (`<data>/whinchat/telegram/<profile>/db`, mode
//! 0700) is encrypted with a random key in the system keyring
//! (`telegram:<profile>`). Without a keyring the key is in memory only and the
//! database is removed at the next start.
//!
//! # Files (EXPERIMENTAL)
//!
//! `send_attachment`, `fetch_attachment` and `fetch_thumbnail` work through
//! TDLib's `sendMessage` (`inputMessageDocument`) and `downloadFile`; see
//! `core/attachments.rs` for the rules (size before any read, staging folder,
//! safe names, download only on a click). Only run against the fake so far.
//!
//! # Protection
//!
//! Cloud chats are encrypted between the app and Telegram's servers (MTProto
//! 2.0) and readable by Telegram: [`SecurityInfo`](whinchat_protocol::SecurityInfo)
//! says `Encrypted`. Secret chats that already exist are end-to-end encrypted
//! and shown as such (unverified); this backend does not start new ones.
//! MTProto is not post-quantum, so `require_quantum_safe` refuses every call.

// TDLib, MTProto and the like are names, not code.
#![allow(clippy::doc_markdown)]

mod backend;
mod core;
mod decode;
mod profile;
mod proxy;
mod rich;
mod secret;
mod td;
mod tdjson;

#[cfg(test)]
mod fake;
#[cfg(test)]
mod lib_tests;
#[cfg(test)]
mod tests;

pub use backend::{CONFIG_FALLBACK_HOSTS, DATA_CENTERS, ID, TelegramBackend, TelegramFactory};
pub use proxy::{ProxyPolicy, apply_proxy};
pub use secret::{ENV_API_HASH, ENV_API_ID, Secret};
pub use td::{TdClient, TdFactory};
pub use tdjson::ENV_LIBRARY;

/// The decoders for the fuzz target (`cfg(fuzzing)` only).
#[cfg(fuzzing)]
#[doc(hidden)]
pub mod fuzzing {
    use crate::decode;
    use serde_json::Value;

    /// One JSON object as TDLib sends it: every decoder runs on it.
    pub fn update(data: &[u8]) {
        let Ok(v) = serde_json::from_slice::<Value>(data) else {
            return;
        };
        let names = |u: Option<i64>, c: Option<i64>| format!("{u:?}{c:?}");
        let _ = decode::kind(&v);
        let _ = decode::auth_state(&v);
        let _ = decode::auth_state(&v["authorization_state"]);
        let _ = decode::connection_state(&v["state"]);
        let _ = decode::td_error(&v);
        let _ = (
            decode::poll(&v),
            decode::poll(&v["poll"]),
            decode::poll_id(&v),
        );
        let _ = decode::td_error(&v["error"]);
        for m in [&v, &v["message"], &v["last_message"]] {
            if let Some(msg) = decode::message(m, Some(1), &names) {
                // Mention ranges lie inside the text.
                let n = msg.text.chars().count();
                for mn in &msg.mentions {
                    assert!(mn.len > 0 && mn.start.checked_add(mn.len).is_some_and(|e| e <= n));
                }
            }
        }
        for c in [&v, &v["chat"]] {
            let _ = decode::conversation(c, Some(1));
            let _ = decode::is_secret(c);
        }
        let _ = decode::reactions(&v["interaction_info"]);
        let _ = decode::reactions(&v);
        let _ = decode::presence(&v["status"]);
        let _ = decode::user_name(&v);
        let _ = decode::user_name(&v["user"]);
        let _ = decode::content(&v["content"]);
        let (text, mentions) = decode::formatted(&v);
        // What was read can be sent back.
        if !mentions.is_empty() {
            assert!(
                decode::to_formatted(&text, &mentions).is_some()
                    || mentions.iter().any(|m| m
                        .account_or_user_id
                        .0
                        .parse::<i64>()
                        .map_or(true, |u| u <= 0))
            );
        }
    }

    /// Text typed by a person: the cleaners and the UTF-16 mapping.
    pub fn typed(data: &[u8]) {
        let text = String::from_utf8_lossy(data);
        let _ = decode::clean_phone(&text);
        let _ = decode::clean_code(&text);
        let hint = decode::clean_hint(&text);
        assert!(hint.chars().count() <= 128 && !hint.chars().any(char::is_control));
        // A proxy request is made only for an address TDLib can read unambiguously.
        let port = u16::try_from(data.len() % 70_000).unwrap_or(0);
        let policy = crate::ProxyPolicy::Http {
            host: text.to_string(),
            port,
            credentials: Some((text.to_string(), crate::Secret::new(text.to_string()))),
        };
        if let Ok(request) = crate::apply_proxy(&policy) {
            assert!(port != 0 && request["server"].as_str() == Some(&*text));
        }
        let _ = crate::core::parse_version(&text);
        let n = text.chars().count();
        for i in 0..=n {
            let u = decode::utf16_of_scalar(&text, i).expect("inside the text");
            assert_eq!(decode::scalar_of_utf16(&text, u), Some(i));
        }
        assert!(decode::utf16_of_scalar(&text, n + 1).is_none());
    }
}
