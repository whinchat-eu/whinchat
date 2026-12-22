// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hooks for the integration tests (feature `test-support`, never in a release): a backend that
//! trusts one extra root certificate, keeps its sign-in in memory instead of the keyring and
//! writes no profile file.

use std::sync::Arc;
use std::time::Duration;

use whinchat_protocol::{Error, ErrorKind, Result, SecurityPolicy};
use whinchat_tls::netconf::NetConf;

use crate::backend::TeamserverBackend;
use crate::client::{Env, Timing};
use crate::secret::{MemoryStore, Secret, SecretStore, Stored};
use crate::server::Server;

fn timing() -> Timing {
    Timing {
        backoff_min: Duration::from_millis(100),
        backoff_max: Duration::from_secs(2),
        ..Timing::default()
    }
}

/// A backend for `server`, trusting the system's roots plus the PEM certificate `ca_pem` (if
/// any), ignoring proxy settings. `login` is the account id, the user name and a token of an
/// already signed-in account, or `None` for a backend that has not signed in.
pub fn backend(
    profile: &str,
    server: &str,
    policy: SecurityPolicy,
    ca_pem: Option<&[u8]>,
    login: Option<(&str, &str, &str)>,
) -> Result<TeamserverBackend> {
    let roots = ca_pem
        .map(|pem| {
            whinchat_tls::pem_to_der(pem).ok_or_else(|| {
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
    if let Some((user_id, username, token)) = login {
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
            user_id: user_id.to_string(),
            username: username.to_string(),
            display_name: username.to_string(),
            token: Secret::new(token),
            personal_token: false,
        };
        let json = serde_json::to_string(&stored)
            .map_err(|_| Error::new(ErrorKind::Service, "The test sign-in could not be stored"))?;
        secrets
            .set(&json)
            .map_err(|_| Error::new(ErrorKind::Service, "The test sign-in could not be stored"))?;
    }
    TeamserverBackend::build(
        profile,
        Env {
            secrets,
            state_dir: None,
            extra_roots: roots,
            direct: true,
            net: NetConf::default(),
            timing: timing(),
        },
        Some(server),
        policy,
    )
}
