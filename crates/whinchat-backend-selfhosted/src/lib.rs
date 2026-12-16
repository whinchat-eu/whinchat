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
//! the server from the profile file (`<config dir>/whinchat/talk/<profile>.json`,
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
//! sent. `require_quantum_safe` is checked against a TLS probe: a handshake
//! of its own with the server (the system's OpenSSL, TLS 1.2 at least,
//! X25519MLKEM768 offered first with OpenSSL 3.5), kept for five minutes; a
//! failed probe is retried after 30 seconds and refuses the requests until
//! then. reqwest's own connections are not inspected (its connector hands
//! out no TLS session), so a server that changes its key exchange within the
//! five minutes is only noticed afterwards. The probe is only made when the
//! policy requires post-quantum or `security()` is asked, and never when
//! the proxy settings of the environment (`HTTPS_PROXY`, `ALL_PROXY`, minus
//! `NO_PROXY`) apply to the server: then `require_quantum_safe` refuses
//! (fail closed) and `security()` leaves version and group unknown. Proxy
//! settings of the platform (macOS, Windows) are not read.
//!
//! Not offered: typing indicator, reactions, link previews, calls (Talk
//! carries typing over signaling, which this backend does not speak), so
//! those capabilities are false. Standard Talk rooms are not end-to-end
//! encrypted: `SecurityInfo` says so.

mod backend;
mod client;
mod events;
mod login;
mod ops;
mod profile;
mod secret;
mod server;
mod talk;
mod tls;

#[cfg(feature = "test-support")]
pub mod test_support;

#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

pub use backend::{ID, TalkBackend, TalkFactory};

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
            }
        }
    }

    /// Login flow, user data and refusal answers.
    pub fn login(body: &[u8]) {
        crate::login::fuzz_bodies(body);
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

    /// A profile file's text.
    pub fn profile(text: &[u8]) {
        let dir = std::env::temp_dir().join(format!("whinchat-fuzz-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(crate::profile::path(&dir, "p"), text);
        let _ = crate::profile::read_server(&dir, "p");
    }
}
