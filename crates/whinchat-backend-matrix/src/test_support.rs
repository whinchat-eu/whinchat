// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hooks for the integration tests (feature `test-support`, never in a
//! release): a backend that trusts one extra root certificate, keeps its
//! sign-in in memory instead of the keyring, and short waits.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rustls_pki_types::{CertificateDer, pem::PemObject};
use whinchat_protocol::{
    Backend, BackendFactory, Error, ErrorKind, Result, SecurityPolicy, option,
};

use crate::backend::MatrixBackend;
use crate::client::{Env, Timing};
use crate::secret::{MemoryStore, SecretStore};

fn timing() -> Timing {
    Timing {
        sync_timeout: Duration::from_secs(5),
        backoff_min: Duration::from_millis(200),
        backoff_max: Duration::from_secs(2),
        ..Timing::default()
    }
}

/// A memory store that says it is the keyring, so the SDK's sqlite store is
/// used with it (the passphrase then lives in memory for the test).
#[derive(Default)]
struct KeyringStandIn(MemoryStore);

impl SecretStore for KeyringStandIn {
    fn get(&self) -> std::result::Result<Option<String>, String> {
        self.0.get()
    }
    fn set(&self, json: &str) -> std::result::Result<(), String> {
        self.0.set(json)
    }
    fn delete(&self) -> std::result::Result<(), String> {
        self.0.delete()
    }
    fn is_keyring(&self) -> bool {
        true
    }
}

fn roots(ca_pem: Option<&[u8]>) -> Result<Vec<Vec<u8>>> {
    ca_pem
        .map(|pem| {
            CertificateDer::from_pem_slice(pem)
                .map(|c| c.to_vec())
                .map_err(|_| {
                    Error::new(
                        ErrorKind::InvalidInput,
                        "The test root is not a PEM certificate",
                    )
                })
        })
        .transpose()
        .map(|r| r.into_iter().collect())
}

/// A backend for `server`, trusting the system's roots plus the PEM
/// certificate `ca_pem` (if any), ignoring proxy settings. The sign-in is
/// kept in memory; with `data_dir` the SDK's encrypted store and the staging
/// folder (`<data_dir>/staging/<profile>`) are on disk there, else in memory.
pub fn backend(
    profile: &str,
    server: &str,
    policy: SecurityPolicy,
    ca_pem: Option<&[u8]>,
    data_dir: Option<PathBuf>,
) -> Result<MatrixBackend> {
    MatrixBackend::build(
        profile,
        Env {
            secrets: Arc::new(KeyringStandIn::default()),
            state_dir: None,
            data_dir,
            extra_roots: roots(ca_pem)?,
            direct: true,
            timing: timing(),
        },
        Some(server),
        policy,
    )
}

/// A [`BackendFactory`] like [`crate::MatrixFactory`] for an interface test:
/// the profile files and stores are below `dir`, the sign-ins in memory (one
/// store per profile), and the one extra root certificate is trusted by the
/// instances of this factory only.
pub struct TestFactory {
    dir: PathBuf,
    roots: Vec<Vec<u8>>,
    vault: Mutex<HashMap<String, Arc<KeyringStandIn>>>,
}

impl TestFactory {
    pub fn new(dir: PathBuf, ca_pem: Option<&[u8]>) -> Result<Self> {
        Ok(Self {
            dir,
            roots: roots(ca_pem)?,
            vault: Mutex::default(),
        })
    }

    fn store(&self, profile: &str) -> Arc<KeyringStandIn> {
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
            state_dir: Some(self.dir.join("config")),
            data_dir: Some(self.dir.join("data")),
            extra_roots: self.roots.clone(),
            direct: true,
            timing: timing(),
        }
    }

    /// Whether a sign-in is stored for `profile`.
    pub fn has_sign_in(&self, profile: &str) -> bool {
        self.store(profile).get().ok().flatten().is_some()
    }

    /// The profile file of `profile`; it need not exist.
    pub fn profile_file(&self, profile: &str) -> PathBuf {
        crate::profile::path(&self.dir.join("config"), profile)
    }

    /// The SDK's store directory of `profile`; it need not exist.
    pub fn store_dir(&self, profile: &str) -> PathBuf {
        crate::profile::store_dir(&self.dir.join("data"), profile)
    }
}

impl BackendFactory for TestFactory {
    fn id(&self) -> &'static str {
        crate::backend::ID
    }

    fn create(&self, profile: &str) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(MatrixBackend::build(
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
        Ok(Arc::new(MatrixBackend::build(
            profile,
            self.env(profile),
            options.get(option::SERVER).map(String::as_str),
            option::policy(options),
        )?))
    }

    fn remove_profile(&self, profile: &str) -> Result<()> {
        crate::profile::check_name(profile)?;
        crate::profile::remove_file(&self.dir.join("config"), profile);
        crate::profile::remove_store(&self.dir.join("data"), profile);
        self.store(profile)
            .delete()
            .map_err(|_| Error::new(ErrorKind::Service, "The test sign-in could not be removed"))
    }

    fn profiles(&self) -> Vec<String> {
        crate::profile::list(&self.dir.join("config"))
    }
}
