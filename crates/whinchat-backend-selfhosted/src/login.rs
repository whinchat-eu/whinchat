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
/// Poll failures in a row (network glitches) before the sign-in gives up.
const MAX_POLL_FAILURES: u32 = 5;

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
        lock(&self.pending).insert(
            id,
            Pending {
                endpoint: init.poll.endpoint,
                token: Secret::new(init.poll.token),
                kind,
            },
        );
        Ok(SignInPrompt {
            id,
            method: SignInMethod::Browser,
            url: init.login,
            user_code: None,
            expires_in_secs: Some(self.env.timing.login_ttl.as_secs()),
            needs_response: false,
        })
    }

    pub async fn complete_sign_in(&self, prompt: &SignInPrompt) -> Result<Account> {
        let pending = lock(&self.pending).remove(&prompt.id).ok_or_else(|| {
            Error::new(ErrorKind::InvalidInput, "This sign-in was not started here")
        })?;
        let deadline = Instant::now() + self.env.timing.login_ttl;
        let mut failures = 0;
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
                // The server refuses the flow (the person turned it down).
                Ok(r) if r.status == 403 => {
                    return Err(Error::new(
                        ErrorKind::SignInDeclined,
                        "The sign-in was declined",
                    ));
                }
                Ok(r) => return Err(status_error(r.status)),
                Err(e) if e.kind() == ErrorKind::Network && failures < MAX_POLL_FAILURES => {
                    failures += 1;
                }
                Err(e) => return Err(e),
            }
            tokio::time::sleep(self.env.timing.login_poll).await;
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
        self.store_sign_in(Stored {
            server: self.server()?.as_str().to_string(),
            user: user.clone(),
            display_name: display.clone(),
            work: matches!(pending.kind, AccountKind::Work),
            app_password: password.clone(),
        })
        .await?;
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
    async fn store_sign_in(&self, stored: Stored) -> Result<()> {
        let json = serde_json::to_string(&stored)
            .map_err(|_| Error::new(ErrorKind::Service, "The sign-in could not be stored"))?;
        let store = self.env.secrets.clone();
        tokio::task::spawn_blocking(move || store.set(&json))
            .await
            .map_err(|_| Error::new(ErrorKind::Service, "The sign-in could not be stored"))?
            .map_err(|_| {
                Error::new(
                    ErrorKind::Service,
                    "The sign-in could not be stored in the keyring",
                )
            })?;
        self.write_profile();
        Ok(())
    }

    /// Signs out: revokes the app password on the server (best effort) and
    /// removes it from the keyring and the profile.
    pub async fn sign_out(&self) -> Result<()> {
        self.stop_stream();
        let revoke = Req::delete(
            "/ocs/v2.php/core/apppassword",
            SIGN_IN,
            DataCategory::Account,
        );
        let _ = self.send(revoke).await;
        let store = self.env.secrets.clone();
        let deleted = tokio::task::spawn_blocking(move || store.delete()).await;
        {
            let mut st = lock(&self.state);
            st.session = None;
            st.loaded = true;
        }
        self.remove_profile();
        match deleted {
            Ok(Ok(())) => Ok(()),
            _ => Err(Error::new(
                ErrorKind::Service,
                "The stored sign-in could not be removed from the keyring",
            )),
        }
    }
}
