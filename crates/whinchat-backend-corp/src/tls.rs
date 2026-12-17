// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! What the app's TLS offers and what it negotiates (TASK-0520,
//! docs/security/cryptography.md).
//!
//! Every HTTPS and WebSocket connection the app makes goes through rustls
//! with the aws-lc-rs provider ([`whinchat_tls`]): TLS 1.3 preferred, TLS 1.2
//! the lowest version, the post-quantum hybrid X25519MLKEM768 offered first
//! (as a key share in the first flight, so a server that has it picks it
//! without a retry), the system's trust store for certificates (corporate
//! CAs installed by the administrator apply). What each connection really
//! negotiated is read from the connection itself and handed to the
//! [`Guard`](crate::security::Guard); there is no handshake of its own to
//! find out.

use std::sync::Arc;

pub use whinchat_tls::{HYBRID_GROUP, Handshake};

/// The rustls configuration of the WebSocket connections: the system's
/// trust store (plus `extra_roots`, DER, for tests), TLS 1.2 at least.
pub(crate) fn client_config(
    extra_roots: &[Vec<u8>],
) -> anyhow::Result<Arc<tokio_rustls::rustls::ClientConfig>> {
    whinchat_tls::client_config(extra_roots)
        .map_err(|e| anyhow::anyhow!("WebSocket TLS setup: {e}"))
}

/// The Microsoft services whose TLS the TLS check measures: sign-in,
/// Teams (both domains), chat, the Skype-era APIs, push (Trouter), Graph,
/// Substrate, `SharePoint` / `OneDrive` and the Teams CDN.
pub const MICROSOFT_HOSTS: &[&str] = &[
    "login.microsoftonline.com",
    "teams.microsoft.com",
    "teams.cloud.microsoft",
    "amer.ng.msg.teams.microsoft.com",
    "us-api.asm.skype.com",
    "us-prod.asyncgw.teams.microsoft.com",
    "go.trouter.teams.microsoft.com",
    "graph.microsoft.com",
    "substrate.office.com",
    "microsoft.sharepoint.com",
    "microsoft-my.sharepoint.com",
    "api.flightproxy.teams.microsoft.com",
    "statics.teams.cdn.office.net",
];

#[cfg(test)]
#[path = "tls_more_tests.rs"]
mod more_tests;
