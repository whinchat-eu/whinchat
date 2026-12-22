// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sign-in and sign-out.
//!
//! Two ways in, both through the one password form of the interface (server, user, password):
//!
//! * **Password** (`POST /api/v4/users/login`): user name or e-mail address and password. The
//!   password goes to the server once and is not kept; what the server hands back is a session
//!   token (header `Token`). For an account with multi-factor authentication the password field
//!   takes the password, a space and the current code (`correct-horse 123456`): the first try
//!   goes without a code, and when the server asks for one the text is split at its last space.
//! * **Personal access token**: the user field `[token]` (not a possible user name) and the token
//!   as the password. The token is checked with `GET /api/v4/users/me` and kept like a session
//!   token. It is never revoked by Whinchat: signing out only forgets it.
//!
//! The token lives in the system keyring only; without a keyring it stays in memory until the
//! process ends. It is never part of an error, a log line or a `Debug` output.

use whinchat_protocol::{Account, AccountId, AccountKind, DataCategory, Error, ErrorKind, Result};

use crate::api::User;
use crate::client::{Auth, Inner, Req, Session, lock};
use crate::secret::{Secret, Stored};

/// The user field that means "the password field holds a personal access token".
pub const TOKEN_USER: &str = "[token]";
/// The server's error id when an account has multi-factor authentication and no code came.
const MFA_ID: &str = "mfa.validate_token.authenticate.app_error";

/// The password and the code of `text` (`password 123456`): the last word is a code when it is
/// six to eight digits and something stands before it.
pub fn split_code(text: &str) -> Option<(&str, &str)> {
    let (pw, code) = text.trim_end().rsplit_once(' ')?;
    let digits = (6..=8).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_digit());
    (digits && !pw.trim().is_empty()).then_some((pw, code))
}

fn denied(why: &str) -> Error {
    Error::new(ErrorKind::PermissionDenied, why.to_string())
}

impl Inner {
    /// Signs in as described in the module text.
    pub async fn sign_in(&self, user: &str, secret: &str, kind: AccountKind) -> Result<Account> {
        let user = user.trim();
        if user.is_empty() || secret.is_empty() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "A user name and a password are needed",
            ));
        }
        let server = self.server()?;
        let (token, me, personal) = if user == TOKEN_USER {
            let token = Secret::new(secret.trim());
            let me = self.user_of(&token).await?;
            (token, me, true)
        } else {
            let (token, me) = self.login(user, secret).await?;
            (token, me, false)
        };
        // The id goes into paths later (`/users/{id}/...`): only what the server makes is taken.
        if !crate::api::valid_id(&me.id) {
            return Err(crate::client::unexpected());
        }
        let display = me.display();
        let session = Session {
            user_id: me.id.clone(),
            display_name: display.clone(),
            token: token.clone(),
            personal,
        };
        let stored = Stored {
            server: server.as_str().to_string(),
            user_id: me.id.clone(),
            username: me.username,
            display_name: display.clone(),
            token,
            personal_token: personal,
        };
        let json = serde_json::to_string(&stored)
            .map_err(|_| Error::new(ErrorKind::Service, "The sign-in could not be stored"))?;
        let store = self.env.secrets.clone();
        let kept = tokio::task::spawn_blocking(move || store.set(&json)).await;
        {
            let mut st = lock(&self.state);
            st.loaded = true;
            st.session = Some(session);
            // A keyring that refuses: the sign-in lives in memory until the process ends.
            st.memory_only = !matches!(kept, Ok(Ok(()))) || !self.env.secrets.is_keyring();
        }
        self.write_profile();
        Ok(Account {
            id: AccountId(me.id),
            display_name: display,
            kind,
            active: true,
        })
    }

    async fn user_of(&self, token: &Secret) -> Result<User> {
        let resp = self
            .send(
                Req::get("/users/me", "sign-in", DataCategory::Account)
                    .auth(Auth::Explicit(token.clone())),
            )
            .await?;
        match resp.status {
            200..=299 => resp.parse(),
            401 => Err(denied("The token is not accepted")),
            _ => Err(resp.ok().err().unwrap_or_else(crate::client::unexpected)),
        }
    }

    async fn try_login(
        &self,
        user: &str,
        password: &str,
        code: Option<&str>,
    ) -> Result<crate::client::Resp> {
        let mut body = serde_json::json!({"login_id": user, "password": password});
        if let Some(c) = code {
            body["token"] = serde_json::Value::String(c.to_string());
        }
        self.send(
            Req::post("/users/login", "sign-in", DataCategory::Account)
                .auth(Auth::None)
                .json(body),
        )
        .await
    }

    async fn login(&self, user: &str, secret: &str) -> Result<(Secret, User)> {
        let mut resp = self.try_login(user, secret, None).await?;
        if resp.status != 200 && resp.error_id().as_deref() == Some(MFA_ID) {
            let Some((password, code)) = split_code(secret) else {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "This account needs a code: type the password, a space and the current code",
                ));
            };
            resp = self.try_login(user, password, Some(code)).await?;
        }
        let id = resp.error_id().unwrap_or_default();
        match resp.status {
            200..=299 => {
                let token = resp.token.clone().ok_or_else(crate::client::unexpected)?;
                Ok((token, resp.parse()?))
            }
            // Too many wrong tries, or an account the administrator has not released.
            _ if id.contains("too_many")
                || id.contains("not_verified")
                || id.contains("deactivated") =>
            {
                Err(Error::new(
                    ErrorKind::SignInBlocked,
                    "The server does not let this account sign in now",
                ))
            }
            _ if id == MFA_ID => Err(denied("The code is not right")),
            400 | 401 | 403 => Err(denied("The user name, password or code is not right")),
            _ => Err(resp.ok().err().unwrap_or_else(crate::client::unexpected)),
        }
    }

    /// Signs out: a session token is ended on the server (best effort), then the stored
    /// sign-in, the profile file and what was read from the server are gone.
    pub async fn sign_out(&self) -> Result<()> {
        let s = self.session().await?;
        self.stop_stream();
        if !s.personal {
            let _ = self
                .send(Req::post("/users/logout", "sign-in", DataCategory::Account))
                .await;
        }
        let store = self.env.secrets.clone();
        let deleted = tokio::task::spawn_blocking(move || store.delete()).await;
        {
            let mut st = lock(&self.state);
            st.session = None;
            st.loaded = true;
            st.cache = crate::client::Cache::default();
            st.pause_until = None;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_follows_the_password_after_a_space() {
        assert_eq!(split_code("hunter2 123456"), Some(("hunter2", "123456")));
        assert_eq!(split_code("a b c 12345678"), Some(("a b c", "12345678")));
        assert_eq!(split_code("hunter2"), None);
        assert_eq!(split_code("hunter2 12345"), None);
        assert_eq!(split_code("hunter2 1234567890"), None);
        assert_eq!(split_code("hunter2 12345a"), None);
        assert_eq!(split_code(" 123456"), None);
    }
}
