//! The HTTPS GET behind a plugin's `http_get`, run by the interface process (never by the
//! sandboxed plugin process). See `docs/plugins.md`.
//!
//! What a request must pass, in this order:
//!
//! 1. The URL: https, port 443, no credentials, no IP literal, and a host that is exactly one
//!    of the hosts the user granted (`whinchat_plugins::host::check_url`).
//! 2. A limit per plugin: requests per minute and requests under way.
//! 3. (With a proxy configured the order changes: the name is checked, not resolved, and the
//!    proxy resolves it. See [`egress`] and `docs/enterprise.md`, "Proxy and SSRF".)
//!    The name is resolved here ([`Resolve`]). **Every** address of the answer must be a
//!    public one ([`addr::is_public`]); one blocked address in the set refuses the request
//!    (an attacker's name that also lists `127.0.0.1` is not "mostly fine").
//! 4. The connection goes to the checked addresses and nowhere else (pinned: the client is
//!    told those addresses for that name, so no second lookup can return something else).
//!    The original name stays the TLS server name and the `Host` header, and the certificate
//!    is verified for it (TLS 1.2 or newer, the application's trust store).
//! 5. A redirect is followed only to a URL that passes step 1 again, at most
//!    [`MAX_REDIRECTS`] times; steps 3 and 4 run again for the new hop. No cookies, no
//!    credentials and no referrer are ever sent, so there is nothing to forward.
//! 6. The answer: status 200, at most [`MAX_HEADER_BYTES`] of headers, no `Content-Encoding`
//!    other than `identity` (compressed answers are **refused**, not decoded: nothing to
//!    bomb), at most `max_bytes` (never more than [`MAX_BODY`]) of body, and a total time
//!    limit.
//!
//! A second mode, [`open`], serves the link previews (a page the person chose by clicking a
//! link): any public host, every hop checked again, see its documentation.
//!
//! The switch that lets the tests talk to a loopback server exists only in test builds
//! (`cfg(test)`): the proof that a normal build cannot have it is the doctest below.
//!
//! ```
//! # use whinchat_plugin_net::PluginHttp;
//! let _ = PluginHttp::new(); // the normal constructor
//! ```
//!
//! ```compile_fail,E0599
//! # use whinchat_plugin_net::PluginHttp;
//! // A build without `cfg(test)` has no way to reach a test server or to remap a
//! // checked address to another one.
//! let _ = PluginHttp::for_tests();
//! ```

pub mod addr;
pub mod egress;
pub mod limits;
pub mod open;
mod provider;
pub mod redirect;

pub use egress::{Egress, PathStatus, Refusal, Rules, Via};
pub use limits::Limits;
pub use open::{Fetched, Kind, MAX_PAGE_BYTES, MAX_PICTURE_BYTES};
pub use provider::{
    Contact, Fail, LogFn, MAX_BODY, MAX_HEADER_BYTES, PluginHttp, Request, Resolve, SystemResolver,
};
pub use redirect::MAX_REDIRECTS;

#[cfg(test)]
mod tests;
