// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hooks for the integration tests (feature `test-support`, never in a
//! release): a backend that trusts one extra root certificate, keeps its
//! sign-in in memory instead of the keyring and writes no profile file.

use std::sync::Arc;
use std::time::Duration;

use openssl::x509::X509;
use whinchat_protocol::{Error, ErrorKind, Result, SecurityPolicy};

use crate::backend::TalkBackend;
use crate::client::{Env, Timing};
use crate::secret::{MemoryStore, Secret, SecretStore, Stored};
use crate::server::Server;

/// A backend for `server`, trusting the system's roots plus the PEM
/// certificate `ca_pem` (if any), ignoring proxy settings. `login` is the
/// signed-in user and app password, or `None` for a backend that has not
/// signed in. The refresh and long-poll times are short so tests finish
/// quickly.
pub fn backend(
    profile: &str,
    server: &str,
    policy: SecurityPolicy,
    ca_pem: Option<&[u8]>,
    login: Option<(&str, &str)>,
) -> Result<TalkBackend> {
    let roots = ca_pem
        .map(|pem| {
            X509::from_pem(pem).and_then(|c| c.to_der()).map_err(|_| {
                Error::new(
                    ErrorKind::InvalidInput,
                    "The test root is not a PEM certificate",
                )
            })
        })
        .transpose()?
        .into_iter()
        .collect();
    let secrets = Arc::new(MemoryStore::default());
    if let Some((user, app_password)) = login {
        let stored = Stored {
            server: Server::parse(
                server,
                SecurityPolicy {
                    allow_unprotected: true,
                    ..policy
                },
            )?
            .as_str()
            .to_string(),
            user: user.to_string(),
            display_name: user.to_string(),
            work: false,
            app_password: Secret::new(app_password),
        };
        let json = serde_json::to_string(&stored)
            .map_err(|_| Error::new(ErrorKind::Service, "The test sign-in could not be stored"))?;
        secrets
            .set(&json)
            .map_err(|_| Error::new(ErrorKind::Service, "The test sign-in could not be stored"))?;
    }
    TalkBackend::build(
        profile,
        Env {
            secrets,
            state_dir: None,
            extra_roots: roots,
            direct: true,
            timing: Timing {
                refresh: Duration::from_secs(2),
                long_poll_secs: 10,
                ..Timing::default()
            },
        },
        Some(server),
        policy,
    )
}
