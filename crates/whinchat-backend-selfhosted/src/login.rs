// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Login Flow v2: the person opens a login page of the server, the client
//! polls until the server hands out an app password.
//!
//! `POST {server}/index.php/login/v2` answers with the page to open and a
//! poll endpoint with a token; `POST {endpoint}` (form `token=...`) answers
//! 404 until the person has agreed, then `loginName` and `appPassword`.
//! The page and the endpoint must lie on the server's own origin: the token
//! and the password go nowhere else.

use std::fmt;
use std::time::Instant;

use serde::Deserialize;
use whinchat_protocol::{
    Account, AccountId, AccountKind, DataCategory, Error, ErrorKind, Result, SignInMethod,
    SignInPrompt,
};

use crate::client::{Auth, Inner, Req, Session, lock, status_error};
use crate::secret::{Secret, Stored};
use crate::talk::ocs_data;

/// A sign-in that was started and awaits the person.
pub struct Pending {
    endpoint: String,
    token: Secret,
    kind: AccountKind,
    created: Instant,
}

impl fmt::Debug for Pending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pending").finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Init {
    poll: PollInfo,
    login: String,
}

#[derive(Deserialize)]
struct PollInfo {
    token: String,
    endpoint: String,
}

#[derive(Deserialize)]
struct Done {
    #[serde(rename = "loginName")]
    login_name: String,
    #[serde(rename = "appPassword")]
    app_password: String,
}

#[derive(Deserialize)]
struct UserData {
    id: String,
    #[serde(default)]
    displayname: String,
}

const SIGN_IN: &str = "sign-in";
/// Poll failures in a row (network glitches, 429, 5xx, a proxy's 403) before
/// the sign-in gives up; each one doubles the wait before the next poll.
const MAX_POLL_FAILURES: u32 = 5;
/// Sign-ins that were started and not finished, at most (the oldest go).
const MAX_PENDING: usize = 8;

/// Whether a 403 body is an OCS answer saying 403 (the server's own
/// refusal), as opposed to a proxy's or firewall's page. Nextcloud's login
/// flow poll answers 404 until the person agreed and gives no documented
/// refusal, so this is deliberately narrow.
fn ocs_refusal(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body).is_ok_and(|v| {
        v.pointer("/ocs/meta/statuscode")
            .and_then(serde_json::Value::as_i64)
            == Some(403)
    })
}

/// The login flow's answers, for the fuzzers in `fuzz/` only.
#[cfg(fuzzing)]
pub(crate) fn fuzz_bodies(body: &[u8]) {
    let _ = ocs_refusal(body);
    let _ = serde_json::from_slice::<Init>(body);
    let _ = serde_json::from_slice::<Done>(body);
    let _ = ocs_data::<UserData>(body);
    let _ = serde_json::from_slice::<PollInfo>(body);
}

fn same_origin_url(inner: &Inner, raw: &str) -> Result<()> {
    let bad = || {
        Error::new(
            ErrorKind::Service,
            "The server pointed to another address; not followed",
        )
    };
    let url = url::Url::parse(raw).map_err(|_| bad())?;
    if inner.server()?.same_origin(&url) {
        Ok(())
    } else {
        Err(bad())
    }
}

impl Inner {
    pub async fn begin_sign_in(
        &self,
        method: SignInMethod,
        kind: AccountKind,
    ) -> Result<SignInPrompt> {
        if method != SignInMethod::Browser {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "Talk signs in through the browser only",
            ));
        }
        let resp = self
            .send(Req::post("/index.php/login/v2", SIGN_IN, DataCategory::Account).auth(Auth::None))
            .await?
            .ok()?;
        let init: Init = serde_json::from_slice(&resp.body).map_err(|_| {
            Error::new(ErrorKind::Service, "The server's answer was not understood")
        })?;
        same_origin_url(self, &init.login)?;
        same_origin_url(self, &init.poll.endpoint)?;
        let id = self
            .next_prompt
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        {
            let mut pending = lock(&self.pending);
            let ttl = self.env.timing.login_ttl;
            pending.retain(|_, p| p.created.elapsed() < ttl);
            while pending.len() >= MAX_PENDING {
                let Some(oldest) = pending
                    .iter()
                    .min_by_key(|(_, p)| p.created)
                    .map(|(k, _)| *k)
                else {
                    break;
                };
                pending.remove(&oldest);
            }
            pending.insert(
                id,
                Pending {
                    endpoint: init.poll.endpoint,
                    token: Secret::new(init.poll.token),
                    kind,
                    created: Instant::now(),
                },
            );
        }
        Ok(SignInPrompt {
            id,
            method: SignInMethod::Browser,
            url: init.login,
            user_code: None,
            expires_in_secs: Some(self.env.timing.login_ttl.as_secs()),
            needs_response: false,
            hint: String::new(),
        })
    }

    pub async fn complete_sign_in(&self, prompt: &SignInPrompt) -> Result<Account> {
        let pending = lock(&self.pending).remove(&prompt.id).ok_or_else(|| {
            Error::new(ErrorKind::InvalidInput, "This sign-in was not started here")
        })?;
        let deadline = pending.created + self.env.timing.login_ttl;
        let mut failures = 0u32;
        let done: Done = loop {
            if Instant::now() >= deadline {
                return Err(Error::new(
                    ErrorKind::SignInExpired,
                    "The sign-in ran out; start again",
                ));
            }
            let req = Req::post("", SIGN_IN, DataCategory::Account)
                .at_url(&pending.endpoint)
                .form("token", pending.token.expose())
                .auth(Auth::None);
            match self.send(req).await {
                Ok(r) if r.status == 200 => {
                    break serde_json::from_slice(&r.body).map_err(|_| {
                        Error::new(ErrorKind::Service, "The server's answer was not understood")
                    })?;
                }
                // Not agreed yet.
                Ok(r) if r.status == 404 => failures = 0,
                // The server's own refusal.
                Ok(r) if r.status == 403 && ocs_refusal(&r.body) => {
                    return Err(Error::new(
                        ErrorKind::SignInDeclined,
                        "The sign-in was declined",
                    ));
                }
                // A proxy's 403, rate limits, server trouble: wait and try again.
                Ok(r) if matches!(r.status, 403 | 429 | 500..=599) => {
                    failures += 1;
                    if failures > MAX_POLL_FAILURES {
                        return Err(status_error(r.status));
                    }
                }
                Ok(r) => return Err(status_error(r.status)),
                Err(e) if e.kind() == ErrorKind::Network && failures < MAX_POLL_FAILURES => {
                    failures += 1;
                }
                Err(e) => return Err(e),
            }
            tokio::time::sleep(self.env.timing.login_poll * (1 << failures.min(4))).await;
        };
        let password = Secret::new(done.app_password);
        let display_name = self
            .send(
                Req::get("/ocs/v2.php/cloud/user", SIGN_IN, DataCategory::Account)
                    .auth(Auth::Explicit(done.login_name.clone(), password.clone())),
            )
            .await
            .and_then(crate::client::Resp::ok)
            .and_then(|r| ocs_data::<UserData>(&r.body))
            .ok();
        let user = display_name
            .as_ref()
            .map_or_else(|| done.login_name.clone(), |u| u.id.clone());
        let display = display_name
            .map(|u| u.displayname)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| user.clone());
        let stored = Stored {
            server: self.server()?.as_str().to_string(),
            user: user.clone(),
            display_name: display.clone(),
            work: matches!(pending.kind, AccountKind::Work),
            app_password: password.clone(),
        };
        if let Err(e) = self.store_sign_in(&stored).await {
            // Never leave an app password on the server that nobody holds.
            let revoke = Req::delete(
                "/ocs/v2.php/core/apppassword",
                SIGN_IN,
                DataCategory::Account,
            )
            .auth(Auth::Explicit(user, password));
            let _ = self.send(revoke).await;
            return Err(e);
        }
        let kind = pending.kind;
        {
            let mut st = lock(&self.state);
            st.session = Some(Session {
                user: user.clone(),
                display_name: display.clone(),
                kind,
                password,
            });
            st.loaded = true;
        }
        Ok(Account {
            id: AccountId(user),
            display_name: display,
            kind,
            active: true,
        })
    }

    /// Puts the app password in the keyring and the server in the profile.
    /// When the keyring refuses it, the sign-in stays in memory for this
    /// process (and no profile is written): the person is signed in, and
    /// signs in again at the next start. Only a sign-in that cannot be
    /// kept at all is an error.
    async fn store_sign_in(&self, stored: &Stored) -> Result<()> {
        let json = serde_json::to_string(stored)
            .map_err(|_| Error::new(ErrorKind::Service, "The sign-in could not be stored"))?;
        let store = self.env.secrets.clone();
        let stored_in_keyring = matches!(
            tokio::task::spawn_blocking(move || store.set(&json)).await,
            Ok(Ok(()))
        );
        lock(&self.state).memory_only = !stored_in_keyring;
        if stored_in_keyring {
            self.write_profile();
        }
        Ok(())
    }

    /// Signs out: revokes the app password on the server (best effort) and
    /// removes it from the keyring, then the profile. When the keyring
    /// does not give the secret up, the error is returned and the profile
    /// and the sign-in stay, so signing out can be tried again; the
    /// password is revoked on the server by then.
    pub async fn sign_out(&self) -> Result<()> {
        self.stop_stream();
        let revoke = Req::delete(
            "/ocs/v2.php/core/apppassword",
            SIGN_IN,
            DataCategory::Account,
        );
        let _ = self.send(revoke).await;
        let store = self.env.secrets.clone();
        let deleted = matches!(
            tokio::task::spawn_blocking(move || store.delete()).await,
            Ok(Ok(()))
        );
        // A sign-in that only lives in memory has no entry to wait for.
        if !deleted && !lock(&self.state).memory_only {
            return Err(Error::new(
                ErrorKind::Service,
                "The stored sign-in could not be removed from the keyring",
            ));
        }
        {
            let mut st = lock(&self.state);
            st.session = None;
            st.loaded = true;
            st.memory_only = false;
        }
        self.remove_profile();
        Ok(())
    }
}
