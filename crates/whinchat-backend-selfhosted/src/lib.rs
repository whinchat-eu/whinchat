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
//! Not offered: typing indicator, reactions, link previews, calls (Talk
//! carries typing over signaling, which this backend does not speak), so
//! those capabilities are false. Standard Talk rooms are not end-to-end
//! encrypted: `SecurityInfo` says so.

mod backend;
mod client;
mod events;
mod login;
mod observe;
mod ops;
mod profile;
mod secret;
mod server;
mod talk;

#[cfg(feature = "test-support")]
pub mod test_support;

#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

pub use backend::{ID, TalkBackend, TalkFactory};
