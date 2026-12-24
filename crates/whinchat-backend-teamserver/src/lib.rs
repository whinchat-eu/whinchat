// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Backend for Mattermost (backend id `teamserver`).
//!
//! Only the official interfaces are used: the REST API v4 (`/api/v4/...`) and its WebSocket
//! (`/api/v4/websocket`). Nothing is scraped and no unofficial endpoint is called.
//!
//! # The server address
//!
//! The interface passes the address the person typed to [`TeamserverFactory::create_for_server`]
//! (or through the `server` option of `create_with`) together with the security policy. It is
//! validated and normalised like the Talk backend's: https unless the policy allows unprotected
//! connections, no credentials, query or fragment, no odd hosts. A sub-path (a server behind
//! `/chat`) is kept. The address is stored in the profile file
//! (`<config dir>/whinchat/teamserver/<profile>/profile.json`), nothing else is.
//!
//! # Sign-in
//!
//! The sign-in form is the common one (server, user, password):
//!
//! * a user name and a password: `POST /users/login`, the session token comes back in the
//!   `Token` header;
//! * a personal access token: user name `[token]` (not a valid Mattermost user name), the
//!   token as the password;
//! * a second factor: the password, a space and the 6 to 8 digit code. The code is asked for
//!   only when the server asks for it: the first try is made without.
//!
//! The token is kept in the system keyring only (service `whinchat`, account
//! `teamserver:<profile>`) and is never part of an error, a log line or a `Debug` output.
//! Without a working keyring it stays in memory until the process ends. Single sign-on (a
//! browser flow that ends in a cookie, not in a token the app can take) is not offered.
//!
//! # Events
//!
//! One WebSocket per account. A drop is followed by a reconnect with backoff and a resync:
//! the channel list is fetched again (unread counts), and the posts since the last post seen
//! are fetched for the channels that changed. Posts are de-duplicated by id, so nothing is
//! lost and nothing is reported twice.
//!
//! # Limits of the server
//!
//! HTTP 429 is answered with a wait (`Retry-After` or `X-Ratelimit-Reset`) and a bounded
//! number of retries; the remaining budget (`X-Ratelimit-Remaining`) is respected before the
//! next request. A message is sent with a client-generated `pending_post_id`: a retry after a
//! lost answer returns the same post instead of making a second one (the server remembers the
//! id for 30 seconds, so there is no retry later than 25 seconds after the first try).

mod api;
mod backend;
mod client;
mod emoji;
mod events;
mod files;
mod login;
mod observe;
mod ops;
mod profile;
mod rich;
mod secret;
mod server;
mod ws;

#[cfg(feature = "test-support")]
pub mod test_support;

/// The decoders of the server's answers, for the fuzzers in `fuzz/` (`cfg(fuzzing)`, set by
/// cargo-fuzz) and this crate's own hostile-input test; never in a normal build.
#[cfg(any(fuzzing, test))]
#[doc(hidden)]
pub mod fuzzing;

#[cfg(test)]
mod contract_tests;
#[cfg(test)]
mod events_tests;
#[cfg(test)]
mod fault_tests;
#[cfg(test)]
mod fuzz_tests;
#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

pub use backend::{ID, TeamserverBackend, TeamserverFactory};

/// The port of the server that `profile` was signed in on, read from its profile file. The
/// host's sandbox allows TCP to this port (Landlock filters ports, not hosts) when the
/// interface did not pass the server as an option.
#[must_use]
pub fn stored_server_port(profile: &str) -> Option<u16> {
    profile::check_name(profile).ok()?;
    let dir = profile::default_dir()?;
    profile::read_server(&dir, profile).map(|s| s.port())
}
