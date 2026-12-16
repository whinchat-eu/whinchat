// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hooks for the integration tests (feature `test-support`, never in a
//! release): a backend that trusts one extra root certificate, keeps its
//! sign-in in memory instead of the keyring and writes no profile file.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use openssl::x509::X509;
use whinchat_protocol::{
    Backend, BackendFactory, Error, ErrorKind, Result, SecurityPolicy, option,
};

use crate::backend::TalkBackend;
use crate::client::{Env, Timing};
use crate::secret::{MemoryStore, Secret, SecretStore, Stored};
use crate::server::Server;

fn timing() -> Timing {
    Timing {
        login_poll: Duration::from_millis(500),
        refresh: Duration::from_secs(2),
        long_poll_secs: 10,
        ..Timing::default()
    }
}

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
            timing: timing(),
        },
        Some(server),
        policy,
    )
}

/// A [`BackendFactory`] like [`crate::TalkFactory`] for an interface test: the
/// profile files are in `state_dir`, the sign-ins in memory (one store per
/// profile, see [`Self::has_sign_in`]), and the one extra root certificate is
/// trusted by the instances of this factory only. Proxy settings are ignored.
pub struct TestFactory {
    state_dir: PathBuf,
    roots: Vec<Vec<u8>>,
    vault: Mutex<HashMap<String, Arc<MemoryStore>>>,
}

impl TestFactory {
    /// `ca_pem` is the PEM certificate to trust besides the system's roots.
    pub fn new(state_dir: PathBuf, ca_pem: Option<&[u8]>) -> Result<Self> {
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
        Ok(Self {
            state_dir,
            roots,
            vault: Mutex::default(),
        })
    }

    fn store(&self, profile: &str) -> Arc<MemoryStore> {
        self.vault
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(profile.to_string())
            .or_default()
            .clone()
    }

    fn env(&self, profile: &str) -> Env {
        Env {
            secrets: self.store(profile),
            state_dir: Some(self.state_dir.clone()),
            extra_roots: self.roots.clone(),
            direct: true,
            timing: timing(),
        }
    }

    /// Whether a sign-in (the app password) is stored for `profile`.
    pub fn has_sign_in(&self, profile: &str) -> bool {
        self.store(profile).get().ok().flatten().is_some()
    }

    /// The profile file of `profile`; it need not exist.
    pub fn profile_file(&self, profile: &str) -> PathBuf {
        crate::profile::path(&self.state_dir, profile)
    }

    /// What an earlier run left behind: a stored sign-in and the profile file
    /// of `profile` for `server` (any scheme).
    pub fn seed(&self, profile: &str, server: &str, user: &str, app_password: &str) -> Result<()> {
        let fail = || Error::new(ErrorKind::Service, "The test sign-in could not be stored");
        let url = Server::parse(
            server,
            SecurityPolicy {
                allow_unprotected: true,
                ..SecurityPolicy::default()
            },
        )?
        .as_str()
        .to_string();
        let stored = Stored {
            server: url.clone(),
            user: user.to_string(),
            display_name: user.to_string(),
            work: false,
            app_password: Secret::new(app_password),
        };
        let json = serde_json::to_string(&stored).map_err(|_| fail())?;
        self.store(profile).set(&json).map_err(|_| fail())?;
        std::fs::create_dir_all(&self.state_dir).map_err(|_| fail())?;
        let file = serde_json::json!({ "server": url }).to_string();
        std::fs::write(self.profile_file(profile), file).map_err(|_| fail())
    }
}

impl BackendFactory for TestFactory {
    fn id(&self) -> &'static str {
        crate::backend::ID
    }

    fn create(&self, profile: &str) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(TalkBackend::build(
            profile,
            self.env(profile),
            None,
            SecurityPolicy::default(),
        )?))
    }

    fn create_with(
        &self,
        profile: &str,
        options: &BTreeMap<String, String>,
    ) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(TalkBackend::build(
            profile,
            self.env(profile),
            options.get(option::SERVER).map(String::as_str),
            option::policy(options),
        )?))
    }

    fn remove_profile(&self, profile: &str) -> Result<()> {
        crate::profile::check_name(profile)?;
        crate::profile::remove_file(&self.state_dir, profile);
        self.store(profile)
            .delete()
            .map_err(|_| Error::new(ErrorKind::Service, "The test sign-in could not be removed"))
    }

    fn profiles(&self) -> Vec<String> {
        crate::profile::list(&self.state_dir)
    }
}
