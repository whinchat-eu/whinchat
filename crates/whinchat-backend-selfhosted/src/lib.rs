// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Backend for Nextcloud Talk on a self-hosted server (backend id `talk`).
//!
//! # The server address
//!
//! The person has to say which server to use, and the interface asks for it
//! before the sign-in: it passes the text on to
//! [`TalkFactory::create_for_server`] (or [`TalkBackend::with_server`]),
//! together with the person's security policy. The address is validated and
//! normalised there: https only unless the policy allows unprotected
//! connections, no credentials, query or fragment in it, no odd hosts. A
//! profile that signed in before is found again with
//! [`whinchat_protocol::BackendFactory::profiles`] and `create`, which reads
//! the server from the profile file (`<config dir>/whinchat/talk/<profile>/profile.json`,
//! the address only).
//!
//! # Sign-in
//!
//! Login Flow v2. `begin_sign_in(SignInMethod::Browser, ..)` returns the
//! login page of the server in `SignInPrompt::url` (to be shown in the
//! embedded window, `needs_response` is false); `complete_sign_in` polls the
//! server until the person agreed, the flow ran out (`SignInExpired`) or was
//! refused (`SignInDeclined`). The result is an app password: it is kept in
//! the system keyring only (the service `whinchat`, the account
//! `talk:<profile>`), never on disk, and is never part of an error, a log
//! line or a `Debug` output. Without a working keyring it stays in memory
//! until the process ends ([`TalkBackend::uses_keyring`] tells).
//!
//! # Talk endpoints
//!
//! OCS v2 with `OCS-APIRequest: true`, answers as JSON: Login Flow v2
//! (`/index.php/login/v2`), `cloud/user`, `core/apppassword` (sign-out),
//! Talk rooms v4 and chat v1 (`/ocs/v2.php/apps/spreed/api/...`), user
//! status v1. See the `ops` and `events` modules.
//!
//! # Security policy and its limit
//!
//! `allow_unprotected = false` refuses `http://` servers before anything is
//! sent. TLS is rustls (aws-lc-rs, TLS 1.2 at least, X25519MLKEM768 offered
//! first, the system's trust store; see `whinchat-tls`).
//! `require_quantum_safe` is checked on the real connection: a connector
//! layer reads what its TLS handshake negotiated and refuses the connection
//! before any request is written to it, also when the handshake was not seen
//! (fail closed). The latest result is what `security()` reports; with no
//! connection yet it makes one that ends after its handshake, through the
//! same connector (so also through a proxy: the tunnel carries the origin's
//! session; a proxy that ends TLS itself is seen as the server), and retries
//! a failure after 30 seconds. With `allow_unprotected` and an `http://`
//! server `require_quantum_safe` refuses everything: no TLS, no such key
//! exchange.
//!
//! # Message actions
//!
//! Quotes (`replyTo`), mentions, edit, delete, reactions and people search
//! for mention completion (see the `actions` module). What the server's Talk
//! can do is read from its capabilities (`/ocs/v2.php/cloud/capabilities`,
//! asked once and kept for an hour, when the room list or an action first
//! needs it): until then, and for a Talk without the feature, the matching
//! `Capabilities` flags are false and the action fails with `Unsupported`.
//! Edit, delete and reactions can also be switched off by the person
//! (`edit`, `reactions` in `PrivacySettings`): then they are hidden and fail
//! with `PermissionDenied` before any request.
//!
//! Not offered: typing indicator, link previews, calls (Talk
//! carries typing over signaling, which this backend does not speak), so
//! those capabilities are false. Standard Talk rooms are not end-to-end
//! encrypted: `SecurityInfo` says so.

mod actions;
mod attachments;
mod backend;
mod calendar_caldav;
mod calls;
mod callwire;
mod client;
mod dav_xml;
mod events;
mod hpb;
mod hpbwire;
mod ical;
mod login;
mod observe;
mod ops;
mod polls;
mod profile;
mod rich;
mod secret;
mod server;
mod talk;

#[cfg(feature = "test-support")]
pub mod test_support;

#[cfg(test)]
mod actions_tests;
#[cfg(test)]
mod calls_tests;
#[cfg(test)]
mod fault_tests;
#[cfg(test)]
mod hpb_tests;
#[cfg(test)]
mod mock;
#[cfg(test)]
mod paging_tests;
#[cfg(test)]
mod polls_tests;
#[cfg(test)]
mod tests;

pub use backend::{ID, TalkBackend, TalkFactory};

/// The port of the server that `profile` was signed in on, read from its
/// profile file. The host's sandbox allows TCP to this port (Landlock filters
/// ports, not hosts) when the interface did not pass the server as an option.
#[must_use]
pub fn stored_server_port(profile: &str) -> Option<u16> {
    profile::check_name(profile).ok()?;
    let dir = profile::default_dir()?;
    profile::read_server(&dir, profile).map(|s| s.port())
}

/// The decoders of the server's answers and addresses, for the fuzzers in
/// `fuzz/` only (`cfg(fuzzing)`, set by cargo-fuzz; never in a normal build).
#[cfg(fuzzing)]
#[doc(hidden)]
pub mod fuzzing {
    use crate::talk::{ChatMessage, Room, conversation_from, message_from, ocs_data, render};
    use whinchat_protocol::SecurityPolicy;

    /// A room list answer.
    pub fn rooms(body: &[u8]) {
        if let Ok(rooms) = ocs_data::<Vec<Room>>(body) {
            for r in &rooms {
                let _ = crate::ops::valid_token(&r.token);
                let _ = conversation_from(r);
            }
        }
    }

    /// A chat history answer.
    pub fn messages(body: &[u8]) {
        if let Ok(list) = ocs_data::<Vec<ChatMessage>>(body) {
            for m in &list {
                let _ = (m.is_noise(), render(m));
                let _ = message_from(m, "token", "me");
                let _ = (
                    crate::polls::poll_id_of(m),
                    crate::polls::poll_id_of_change(m),
                );
            }
        }
        let _ = crate::polls::parse_poll(body);
    }

    /// Login flow, user data and refusal answers.
    pub fn login(body: &[u8]) {
        crate::login::fuzz_bodies(body);
    }

    /// The call signaling of Talk: the settings, the call list, the pull answer of the internal
    /// signaling and the frames of the signaling server's WebSocket. What the decoders accept
    /// must be bounded, and what they hand on must be sane.
    pub fn talk_signaling(data: &[u8]) {
        use whinchat_protocol::calls::{MAX_SIGNAL_BYTES, ice_servers_are_sane};
        if let Ok(s) = crate::callwire::parse_settings(data) {
            assert!(ice_servers_are_sane(&s.ice));
            if let Some(server) = &s.server {
                let _ = crate::hpbwire::websocket_url(server);
            }
        }
        let _ = crate::callwire::parse_call_list(data);
        let _ = crate::callwire::parse_joined_room(data);
        if let Ok(items) = crate::callwire::parse_pull(data) {
            for item in items {
                if let crate::callwire::Pulled::Message(m) = item {
                    let len = match &m.kind {
                        crate::callwire::MsgKind::Offer(s)
                        | crate::callwire::MsgKind::Answer(s)
                        | crate::callwire::MsgKind::Candidate(s) => s.len(),
                        _ => 0,
                    };
                    assert!(len <= MAX_SIGNAL_BYTES);
                    assert!(crate::callwire::valid_session_id(&m.from));
                }
            }
        }
        if let Ok(text) = std::str::from_utf8(data)
            && let Some(frame) = crate::hpbwire::parse(text)
            && let crate::hpbwire::In::Message { from, data } = frame
        {
            let _ = crate::callwire::parse_message(&data, Some(&from));
        }
    }

    /// A server address as the person typed it, under both policies.
    pub fn server(input: &str) {
        for allow_unprotected in [false, true] {
            let policy = SecurityPolicy {
                allow_unprotected,
                ..Default::default()
            };
            if let Ok(s) = crate::server::Server::parse(input, policy) {
                let _ = (s.host(), s.port(), s.is_https(), s.endpoint("/x"));
                // What a good address prints parses again to the same server.
                assert_eq!(
                    crate::server::Server::parse(s.as_str(), policy).ok(),
                    Some(s)
                );
            }
        }
    }

    /// An iCalendar resource: parsed, expanded for two ranges, patched.
    pub fn ical_parse(data: &[u8]) {
        let Ok(text) = std::str::from_utf8(data) else {
            return;
        };
        let Ok(root) = crate::ical::parse(text) else {
            return;
        };
        for range in [
            whinchat_protocol::TimeRange {
                start_ms: 0,
                end_ms: 4_102_444_800_000,
            },
            whinchat_protocol::TimeRange {
                start_ms: 1_700_000_000_000,
                end_ms: 1_700_000_000_000 + 40 * 86_400_000,
            },
        ] {
            let _ = crate::ical::events_in_range(&root, range);
        }
        // Writing what was read parses again.
        let written = crate::ical::write(&root);
        assert!(crate::ical::parse(&written).is_ok() || written.is_empty());
        let _ = crate::ical::patch_object(text, &whinchat_protocol::CalendarEvent::default(), 0);
    }

    /// The writer of the calendar objects: an event made from the bytes is written and read
    /// back (`parse(generate(e)) == e`, one event, nothing added by the text).
    pub fn ical_generate(data: &[u8]) {
        const DAY: i64 = 86_400_000;
        if data.len() < 18 {
            return;
        }
        let num = |b: &[u8]| i64::from_le_bytes(b.try_into().unwrap_or([0; 8]));
        let flags = data[16];
        let all_day = flags & 1 != 0;
        let mut start = num(&data[0..8]).rem_euclid(253_402_300_800_000);
        let mut end = start + num(&data[8..16]).rem_euclid(40 * DAY);
        if all_day {
            start = start / DAY * DAY;
            end = (end / DAY).max(start / DAY + 1) * DAY;
        }
        let mut parts = data[18..]
            .split(|b| *b == 0xff)
            .map(|p| String::from_utf8_lossy(p).into_owned());
        let mut text = |present: bool| {
            let t = parts.next().unwrap_or_default();
            present.then_some(t)
        };
        let event = whinchat_protocol::CalendarEvent {
            title: text(flags & 2 != 0),
            location: text(flags & 4 != 0),
            origin_marker: text(flags & 8 != 0),
            start_ms: start,
            end_ms: end,
            all_day,
            busy_status: match data[17] % 4 {
                0 => whinchat_protocol::BusyStatus::Free,
                1 => whinchat_protocol::BusyStatus::Tentative,
                2 => whinchat_protocol::BusyStatus::OutOfOffice,
                _ => whinchat_protocol::BusyStatus::Busy,
            },
            ..whinchat_protocol::CalendarEvent::default()
        };
        if let Err(e) = crate::ical::roundtrip(&event) {
            panic!("{e}");
        }
    }

    /// A WebDAV `multistatus` answer.
    pub fn caldav_multistatus(data: &[u8]) {
        if let Ok(list) = crate::dav_xml::multistatus(data) {
            for r in &list {
                let _ = (r.text("getetag"), r.text_raw("calendar-data"));
            }
        }
    }

    /// A profile file's text.
    pub fn profile(text: &[u8]) {
        let dir = std::env::temp_dir().join(format!("whinchat-fuzz-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(crate::profile::path(&dir, "p"), text);
        let _ = crate::profile::read_server(&dir, "p");
    }
}
