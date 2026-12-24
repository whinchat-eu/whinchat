// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Single sign-on in the browser (`m.login.sso`, finished with `m.login.token`).
//!
//! 1. `GET /_matrix/client/v3/login` names the flows the server offers; the
//!    SSO flow lists its identity providers ([`parse_login_flows`]).
//! 2. The interface listens on a loopback address (this backend runs in a
//!    sandbox without listening sockets) and passes it to
//!    [`Inner::begin_sso`], which builds the page to open:
//!    `/_matrix/client/v3/login/sso/redirect[/<provider>]?redirectUrl=<loopback>`.
//! 3. The server sends the browser to the loopback address with a one-time
//!    `loginToken`; the interface hands the address to [`Inner::complete_sso`],
//!    which takes the token ([`login_token`]) and signs in with it.
//!
//! The token is a secret: it is never logged, never part of an error.

use std::sync::Arc;

use serde_json::Value;
use url::Url;
use whinchat_protocol::{
    Account, AccountId, AccountKind, DataCategory, Error, ErrorKind, IdentityProvider, Result,
    SignInMethod, SignInPrompt, SsoOptions,
};

use crate::client::{Inner, lock, map_err, map_http};
use crate::secret::Secret;
use crate::server::Server;

/// The most providers listed (a hostile server could send thousands).
pub const MAX_PROVIDERS: usize = 32;
/// The longest answer of `/login` that is read.
const MAX_LOGIN_BODY: usize = 256 * 1024;
/// The longest provider id and display name taken.
const MAX_ID: usize = 255;
const MAX_NAME_CHARS: usize = 100;
/// The longest login token taken.
const MAX_TOKEN: usize = 4096;
/// How long a started sign-in is valid for the interface.
const PROMPT_SECS: u64 = 300;

fn invalid(text: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, text)
}

/// A provider id that is safe as a path segment: letters, digits and `._:~-`.
fn good_id(id: &str) -> bool {
    !id.is_empty()
        // (`.` and `..` are path steps, not names.)
        && !id.bytes().all(|b| b == b'.')
        && id.len() <= MAX_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:~-".contains(&b))
}

/// A character that changes how text is laid out or hides itself: control characters, the
/// bidirectional marks and overrides (a name could be shown reversed or look like another),
/// zero-width characters and the byte order mark.
pub(crate) fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2069}'
                | '\u{feff}'
        )
}

/// A display name the interface can show: no control or bidirectional characters, trimmed
/// and shortened.
pub(crate) fn clean_name(name: &str) -> String {
    let flat: String = name.chars().filter(|c| !hidden(*c)).collect();
    flat.trim().chars().take(MAX_NAME_CHARS).collect()
}

/// The sign-in options in the body of `GET /_matrix/client/v3/login`. A body
/// that is not the expected object is an error; a flow of another type, a
/// provider without a usable id and anything beyond the caps are left out.
pub fn parse_login_flows(body: &[u8]) -> Result<SsoOptions> {
    let bad = || Error::new(ErrorKind::Service, "The server's answer was not understood");
    let v: Value = serde_json::from_slice(body).map_err(|_| bad())?;
    let flows = v.get("flows").and_then(Value::as_array).ok_or_else(bad)?;
    let mut out = SsoOptions::default();
    for flow in flows {
        match flow.get("type").and_then(Value::as_str) {
            Some("m.login.password") => out.password = true,
            Some("m.login.sso") => {
                out.sso = true;
                let list = flow
                    .get("identity_providers")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice);
                for p in list {
                    let Some(id) = p.get("id").and_then(Value::as_str).filter(|i| good_id(i))
                    else {
                        continue;
                    };
                    if out.providers.len() >= MAX_PROVIDERS
                        || out.providers.iter().any(|q| q.id == id)
                    {
                        continue;
                    }
                    let name = p
                        .get("name")
                        .and_then(Value::as_str)
                        .map(clean_name)
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| id.to_string());
                    out.providers.push(IdentityProvider {
                        id: id.to_string(),
                        name,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// No whitespace and no control character anywhere. The URL parser silently
/// drops tabs and line breaks inside a text (WHATWG), so what it accepts would
/// no longer be the text that was given; such a text is refused before parsing.
fn plain(text: &str) -> bool {
    !text.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// The loopback address the interface listens on, checked: `http`, the IPv4
/// loopback address, a port, a path, nothing else (no user info, no
/// fragment). Anything else could send the token to another place.
pub fn check_redirect(redirect: &str) -> Result<Url> {
    if !plain(redirect) {
        return Err(invalid("The redirect address is not valid"));
    }
    let url = Url::parse(redirect).map_err(|_| invalid("The redirect address is not valid"))?;
    let ok = url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port().is_some_and(|p| p != 0)
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.query().is_none()
        && redirect.len() <= 256;
    if ok {
        Ok(url)
    } else {
        Err(invalid("The redirect address must be on 127.0.0.1"))
    }
}

/// The page that starts the sign-in at the server, for `provider` (or the
/// server's own choice) and the loopback `redirect`.
pub fn sso_page(server: &Server, provider: Option<&str>, redirect: &Url) -> Result<String> {
    let mut url = Url::parse(server.as_str()).map_err(|_| invalid("The server address is odd"))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| invalid("The server address is odd"))?;
        path.pop_if_empty()
            .extend(["_matrix", "client", "v3", "login", "sso", "redirect"]);
        if let Some(id) = provider {
            if !good_id(id) {
                return Err(invalid("The provider is not valid"));
            }
            path.push(id);
        }
    }
    url.query_pairs_mut()
        .append_pair("redirectUrl", redirect.as_str());
    Ok(url.into())
}

/// The login token in `address`, the address the browser arrived at. It must
/// be the loopback address that was given to the server (same port, same
/// path) and carry exactly one `loginToken`.
pub fn login_token(address: &str, redirect: &Url) -> Result<Secret> {
    let bad = || {
        Error::new(
            ErrorKind::SignInDeclined,
            "The sign-in did not return a token",
        )
    };
    // (A line around the address, as pasted, is dropped; inside it nothing may be.)
    let address = address.trim();
    if !plain(address) {
        return Err(bad());
    }
    // The address as written, not as the URL parser reads it: `127.1` or `0x7f.1` name the
    // same host, but only the address that was handed to the server is expected back.
    let literal = address.strip_prefix(redirect.as_str());
    if !literal.is_some_and(|rest| rest.is_empty() || rest.starts_with(['?', '#'])) {
        return Err(bad());
    }
    let url = Url::parse(address).map_err(|_| bad())?;
    if url.scheme() != redirect.scheme()
        || url.host_str() != redirect.host_str()
        || url.port() != redirect.port()
        || url.path() != redirect.path()
        || !url.username().is_empty()
    {
        return Err(bad());
    }
    let mut tokens = url
        .query_pairs()
        .filter(|(k, _)| k == "loginToken")
        .map(|(_, v)| v.into_owned());
    match (tokens.next(), tokens.next()) {
        (Some(t), None)
            if !t.is_empty() && t.len() <= MAX_TOKEN && !t.chars().any(char::is_control) =>
        {
            Ok(Secret::new(t))
        }
        _ => Err(bad()),
    }
}

/// A sign-in started and waiting for the browser.
pub struct PendingSso {
    id: u64,
    redirect: Url,
}

/// The state of single sign-on in one instance.
#[derive(Default)]
pub struct SsoState {
    counter: u64,
    pending: Option<PendingSso>,
}

impl Inner {
    /// What the server offers to sign in with.
    pub async fn sso_options(&self) -> Result<SsoOptions> {
        let server = self.server()?;
        self.check_transport(&server, self.policy()).await?;
        let mut url =
            Url::parse(server.as_str()).map_err(|_| invalid("The server address is odd"))?;
        url.path_segments_mut()
            .map_err(|()| invalid("The server address is odd"))?
            .pop_if_empty()
            .extend(["_matrix", "client", "v3", "login"]);
        self.record("sign-in", DataCategory::Account, 0, 0);
        let mut resp = self
            .http
            .get(url)
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| map_http(&matrix_sdk::HttpError::Reqwest(e)))?;
        if !resp.status().is_success() {
            return Err(Error::new(
                ErrorKind::Service,
                "The server did not list its sign-in methods",
            ));
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| map_http(&matrix_sdk::HttpError::Reqwest(e)))?
        {
            if body.len() + chunk.len() > MAX_LOGIN_BODY {
                return Err(Error::new(
                    ErrorKind::Service,
                    "The server's answer is too long",
                ));
            }
            body.extend_from_slice(&chunk);
        }
        parse_login_flows(&body)
    }

    /// Starts a sign-in through the browser; see the module text.
    pub fn begin_sso(&self, provider: Option<&str>, redirect: &str) -> Result<SignInPrompt> {
        if self.client.get().is_some() {
            return Err(Error::new(
                ErrorKind::Conflict,
                "An account is signed in on this instance; sign out first",
            ));
        }
        let server = self.server()?;
        let redirect = check_redirect(redirect)?;
        let url = sso_page(&server, provider, &redirect)?;
        let mut st = lock(&self.sso);
        st.counter += 1;
        let id = st.counter;
        // A new start replaces an older one: one sign-in at a time.
        st.pending = Some(PendingSso { id, redirect });
        Ok(SignInPrompt {
            id,
            method: SignInMethod::Browser,
            url,
            user_code: None,
            expires_in_secs: Some(PROMPT_SECS),
            needs_response: true,
            hint: String::new(),
        })
    }

    /// Finishes the sign-in `prompt` started with the address the browser
    /// arrived at.
    pub async fn complete_sso(
        self: &Arc<Self>,
        prompt: &SignInPrompt,
        address: &str,
    ) -> Result<Account> {
        // Taken at once: a second address (a repeated redirect) finds nothing.
        let pending = {
            let mut st = lock(&self.sso);
            match st.pending.take() {
                Some(p) if p.id == prompt.id => p,
                other => {
                    st.pending = other;
                    return Err(invalid("This sign-in was not started here"));
                }
            }
        };
        let token = login_token(address, &pending.redirect)?;
        let server = self.server()?;
        self.check_transport(&server, self.policy()).await?;
        // As for the password: only a keyring sign-in replaces the store on disk.
        if self.env.secrets.is_keyring()
            && let Some(data) = &self.env.data_dir
        {
            crate::profile::remove_store(data, &self.profile);
        }
        let passphrase = crate::ops::new_store_passphrase()?;
        let client = self.build_client(&server, Some(&passphrase)).await?;
        self.record("sign-in", DataCategory::Account, 0, 0);
        client
            .matrix_auth()
            .login_token(token.expose())
            .initial_device_display_name(crate::client::DEVICE_NAME)
            .send()
            .await
            .map_err(|e| {
                let e = map_err(&e);
                if e.kind() == ErrorKind::PermissionDenied {
                    Error::new(
                        ErrorKind::SignInDeclined,
                        "The server did not accept the sign-in",
                    )
                } else {
                    e
                }
            })?;
        let session = client
            .matrix_auth()
            .session()
            .ok_or_else(|| Error::new(ErrorKind::Service, "The server sent no session"))?;
        let me = session.meta.user_id.to_string();
        let display_name = client
            .account()
            .get_display_name()
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| crate::decode::local_part(&me));
        let kind = AccountKind::Personal;
        self.store_sign_in(&server, &me, &display_name, kind, &session, &passphrase)
            .await?;
        // Without a password there is no way to answer the server's one-time
        // authentication: the keys of cross-signing are set up only when the
        // server asks for nothing. Otherwise this device stays unverified
        // until another device verifies it.
        let _ = client
            .encryption()
            .bootstrap_cross_signing_if_needed(None)
            .await;
        let _ = self.client.set(client);
        Ok(Account {
            id: AccountId(me),
            display_name,
            kind,
            active: true,
        })
    }
}

#[cfg(test)]
mod tests;
