// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The sign-in's store in the Flatpak: the desktop's Secret portal
//! (`org.freedesktop.portal.Secret`, which GNOME Keyring and `KWallet`
//! serve) hands the app a secret of its own, kept in the desktop keyring;
//! the tokens are sealed with keys made from it (AES-256-CTR, then
//! HMAC-SHA-256 over the profile, the IV and the ciphertext) in a file in
//! the sandbox's own config folder, as libsecret does for sandboxed apps.
//! The sandbox needs no access to the session's Secret Service
//! (`org.freedesktop.secrets`), which would show it every other app's
//! secrets too.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::instance::Scoped;
use std::time::{Duration, Instant};

use aes::cipher::{KeyIvInit, StreamCipher};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use super::SecretStore;

type Aes256Ctr = ctr::Ctr128BE<aes::Aes256>;
type HmacSha256 = Hmac<Sha256>;

/// The sealed tokens, next to the profile's config.toml.
const FILE_NAME: &str = "tokens.sealed";
/// What the MAC covers first (the format's version).
const DOMAIN: &[u8] = b"ost-sealed-tokens-v1\0";
/// How long the portal may take (it may ask to unlock the keyring first).
const PORTAL_WAIT: Duration = Duration::from_secs(120);

/// Whether this is the app's Flatpak (the sandbox's own info file is there).
pub(super) fn in_flatpak() -> bool {
    std::env::var_os("FLATPAK_ID").is_some_and(|v| !v.is_empty())
        && Path::new("/.flatpak-info").exists()
}

/// What to tell someone whose sign-in is in the desktop keyring from an
/// Flatpak build up to 0.4.0, which kept it in the Secret Service: this
/// sandbox can't read or remove that entry any more, so they sign in again
/// and remove it on the host.
pub(super) fn earlier_sign_in_note(service: &str, account: &str) -> String {
    format!(
        "Sign in again: this sign-in was kept in the desktop keyring by an earlier Flatpak build, which the sandbox no longer reaches (it now uses the Secret portal). Remove that copy with: secret-tool clear service {service} username {account}"
    )
}

/// The wait after the first failed portal call; it doubles with each
/// failure in a row, up to [`RETRY_MAX`].
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(300);

/// When the portal may be asked again after failures in a row.
#[derive(Debug, Default)]
struct Retry {
    failures: u32,
    not_before: Option<Instant>,
}

impl Retry {
    /// Whether the portal may be asked at `now`.
    fn due(&self, now: Instant) -> bool {
        self.not_before.is_none_or(|t| now >= t)
    }

    /// The portal gave nothing at `now`: wait longer before the next try.
    fn failed(&mut self, now: Instant) {
        let wait = RETRY_FIRST
            .saturating_mul(1 << self.failures.min(16))
            .min(RETRY_MAX);
        self.failures = self.failures.saturating_add(1);
        self.not_before = Some(now + wait);
    }
}

/// What one backend instance knows of the portal's secret: the secret once
/// it has it, and when it may ask again after failures.
struct Portal {
    secret: OnceLock<Vec<u8>>,
    retry: Mutex<Retry>,
}

/// One for each backend instance: a secret is never shared through the
/// process (the sealing key is made from it for this instance's profile).
static PORTAL: Scoped<Portal> = Scoped::new(|| Portal {
    secret: OnceLock::new(),
    retry: Mutex::new(Retry {
        failures: 0,
        not_before: None,
    }),
});

/// The app's secret from the portal. Only a secret is kept for the
/// instance: a failed call (a timeout, a dismissed keyring unlock) is tried
/// again later, after a wait that grows with each failure.
fn app_secret() -> Option<Vec<u8>> {
    let portal = &*PORTAL;
    if let Some(s) = portal.secret.get() {
        return Some(s.clone());
    }
    // One caller asks at a time; the others wait for its answer.
    let mut retry = portal
        .retry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(s) = portal.secret.get() {
        return Some(s.clone());
    }
    if !retry.due(Instant::now()) {
        return None;
    }
    if let Some(s) = retrieve() {
        Some(portal.secret.get_or_init(|| s).clone())
    } else {
        retry.failed(Instant::now());
        None
    }
}

/// Sets (or only asks, with `None`) the instance's secret (tests).
#[cfg(test)]
pub(super) fn held(set: Option<&[u8]>) -> bool {
    if let Some(s) = set {
        let _ = PORTAL.secret.set(s.to_vec());
    }
    PORTAL.secret.get().is_some()
}

/// Ask the portal on a thread of its own (callers may be on a Tokio
/// runtime, or not on one at all).
fn retrieve() -> Option<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("secret-portal".into())
        .spawn(move || {
            let got = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())
                .and_then(|rt| {
                    rt.block_on(ashpd::desktop::secret::retrieve())
                        .map_err(|e| e.to_string())
                });
            let _ = tx.send(got);
        })
        .ok()?;
    match rx.recv_timeout(PORTAL_WAIT) {
        Ok(Ok(s)) if s.len() >= 16 => {
            tracing::info!("the sign-in is sealed with the desktop's Secret portal");
            Some(s)
        }
        Ok(Ok(_)) => {
            tracing::warn!("the Secret portal gave no usable secret");
            None
        }
        Ok(Err(e)) => {
            tracing::warn!("the Secret portal isn't available ({e})");
            None
        }
        Err(_) => {
            tracing::warn!("the Secret portal didn't answer");
            None
        }
    }
}

/// One key made from the app's secret.
fn derive(secret: &[u8], label: &[u8]) -> [u8; 32] {
    let mut m = HmacSha256::new_from_slice(secret).expect("HMAC takes any key length");
    m.update(label);
    m.finalize()
        .into_bytes()
        .as_slice()
        .try_into()
        .expect("SHA-256 gives 32 bytes")
}

/// A profile's tokens, sealed with the portal's secret.
pub(super) struct PortalStore {
    path: PathBuf,
    account: String,
    enc: [u8; 32],
    mac: [u8; 32],
}

impl PortalStore {
    /// The store for the profile whose config folder is `dir`, when the
    /// portal gives a secret.
    pub(super) fn open(dir: &Path, account: &str) -> Option<Self> {
        Some(Self::with_secret(dir, account, &app_secret()?))
    }

    fn with_secret(dir: &Path, account: &str, secret: &[u8]) -> Self {
        Self {
            path: dir.join(FILE_NAME),
            account: account.to_string(),
            enc: derive(secret, b"ost sealed tokens: encryption"),
            mac: derive(secret, b"ost sealed tokens: authentication"),
        }
    }

    fn tag(&self, iv: &[u8], ct: &[u8]) -> HmacSha256 {
        let mut m = HmacSha256::new_from_slice(&self.mac).expect("HMAC key");
        m.update(DOMAIN);
        m.update(self.account.as_bytes());
        m.update(b"\0");
        m.update(iv);
        m.update(ct);
        m
    }

    fn seal(&self, plain: &str) -> Result<String, String> {
        let random = || getrandom::u64().map_err(|e| format!("no random numbers: {e}"));
        let iv: Vec<u8> = [random()?, random()?]
            .into_iter()
            .flat_map(u64::to_le_bytes)
            .collect();
        let mut ct = plain.as_bytes().to_vec();
        Aes256Ctr::new_from_slices(&self.enc, &iv)
            .map_err(|e| e.to_string())?
            .apply_keystream(&mut ct);
        let tag = self.tag(&iv, &ct).finalize().into_bytes();
        Ok(serde_json::json!({
            "v": 1,
            "iv": STANDARD.encode(iv),
            "ct": STANDARD.encode(&ct),
            "mac": STANDARD.encode(tag),
        })
        .to_string())
    }

    fn unseal(&self, sealed: &str) -> Result<String, String> {
        let v: serde_json::Value = serde_json::from_str(sealed)
            .map_err(|_| "the sealed sign-in isn't valid".to_string())?;
        if v["v"] != 1 {
            return Err("the sealed sign-in has an unknown format".into());
        }
        let field = |k: &str| {
            v[k].as_str()
                .and_then(|s| STANDARD.decode(s).ok())
                .ok_or_else(|| "the sealed sign-in isn't valid".to_string())
        };
        let (iv, mut ct, tag) = (field("iv")?, field("ct")?, field("mac")?);
        self.tag(&iv, &ct)
            .verify_slice(&tag)
            .map_err(|_| "the sealed sign-in doesn't match this app's secret".to_string())?;
        Aes256Ctr::new_from_slices(&self.enc, &iv)
            .map_err(|e| e.to_string())?
            .apply_keystream(&mut ct);
        String::from_utf8(ct).map_err(|_| "the sealed sign-in isn't valid".to_string())
    }
}

impl SecretStore for PortalStore {
    fn get(&self) -> Result<Option<String>, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(sealed) => self.unseal(&sealed).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, json: &str) -> Result<(), String> {
        let sealed = self.seal(json)?;
        if let Some(dir) = self.path.parent() {
            super::create_private_dir(dir).map_err(|e| e.to_string())?;
        }
        super::write_private(&self.path, sealed.as_bytes()).map_err(|e| e.to_string())
    }

    fn delete(&self) -> Result<(), String> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    /// A secret as the portal gives one: random, 64 bytes.
    fn secret() -> Vec<u8> {
        (0..8)
            .flat_map(|_| getrandom::u64().unwrap().to_le_bytes())
            .collect()
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ost-sealed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn tokens_round_trip_sealed_in_an_owner_only_file() {
        let d = dir("trip");
        let s = PortalStore::with_secret(&d, "teams-tokens@app", &secret());
        assert_eq!(s.get().unwrap(), None);
        s.set(r#"{"refresh_token":"SECRETrefresh"}"#).unwrap();
        let on_disk = std::fs::read_to_string(d.join(FILE_NAME)).unwrap();
        assert!(!on_disk.contains("SECRET") && !on_disk.contains("refresh_token"));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(d.join(FILE_NAME))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(
            s.get().unwrap().as_deref(),
            Some(r#"{"refresh_token":"SECRETrefresh"}"#)
        );
        // A fresh IV each time.
        s.set("x").unwrap();
        let again = std::fs::read_to_string(d.join(FILE_NAME)).unwrap();
        s.set("x").unwrap();
        assert_ne!(again, std::fs::read_to_string(d.join(FILE_NAME)).unwrap());
        s.delete().unwrap();
        assert_eq!(s.get().unwrap(), None);
        s.delete().unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_failed_portal_call_is_retried_after_a_growing_wait() {
        let t0 = Instant::now();
        let mut r = Retry::default();
        assert!(r.due(t0));
        r.failed(t0);
        assert!(!r.due(t0));
        assert!(!r.due(t0 + RETRY_FIRST - Duration::from_millis(1)));
        assert!(r.due(t0 + RETRY_FIRST));
        let t1 = t0 + RETRY_FIRST;
        r.failed(t1);
        assert!(!r.due(t1 + RETRY_FIRST));
        assert!(r.due(t1 + RETRY_FIRST * 2));
        // The wait stops growing at RETRY_MAX, however many failures.
        for _ in 0..100 {
            r.failed(t1);
        }
        assert!(!r.due(t1 + RETRY_MAX - Duration::from_millis(1)));
        assert!(r.due(t1 + RETRY_MAX));
    }

    #[test]
    fn an_earlier_flatpak_sign_in_is_named_for_removal() {
        let note = earlier_sign_in_note("ost", "teams-tokens@org.whinchat.Whinchat");
        assert!(note.ends_with(
            "secret-tool clear service ost username teams-tokens@org.whinchat.Whinchat"
        ));
    }

    #[test]
    fn another_secret_profile_or_a_changed_byte_is_refused() {
        let d = dir("refuse");
        let mine = secret();
        let s = PortalStore::with_secret(&d, "teams-tokens@app", &mine);
        s.set("tokens").unwrap();
        let other_secret = PortalStore::with_secret(&d, "teams-tokens@app", &secret());
        assert!(other_secret.get().is_err());
        let other_profile = PortalStore::with_secret(&d, "teams-tokens:test2@app", &mine);
        assert!(other_profile.get().is_err());
        // Flip one byte of the ciphertext.
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(d.join(FILE_NAME)).unwrap()).unwrap();
        let mut ct = STANDARD.decode(v["ct"].as_str().unwrap()).unwrap();
        ct[0] ^= 1;
        v["ct"] = STANDARD.encode(&ct).into();
        std::fs::write(d.join(FILE_NAME), v.to_string()).unwrap();
        assert!(s.get().is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
#[path = "portal_secret_edge_tests.rs"]
mod edge_tests;
