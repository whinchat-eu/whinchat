// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Authenticated HTTP client for Teams APIs
//!
//! Wraps `reqwest::Client` with automatic token injection and refresh.

use crate::net::Capped as _;
use anyhow::{Context, Result, bail};

use crate::auth::TokenStore;
use crate::auth::token_hosts::{self, Audience};
use crate::config::Config;
use crate::net::TimedSend;

/// The error when the stored sign-in needs renewing and has no refresh
/// token. A fresh profile ("never signed in") is told apart from an
/// expired sign-in.
fn no_refresh_token_message(has_access_token: bool) -> &'static str {
    if has_access_token {
        "The sign-in has expired and can't be renewed. Sign in again."
    } else {
        "Not signed in."
    }
}

/// The end of a sign-in error: how to sign in again.
pub(crate) fn sign_in_again() -> &'static str {
    "Sign in again."
}

/// The end of a "no token" error: how to sign in.
pub(crate) fn sign_in_first() -> &'static str {
    "Sign in first."
}

const GRAPH_BASE: &str = "https://graph.microsoft.com/v1.0";
/// Teams web's User-Agent on Linux. AMS reads the platform from its
/// `Teams/{version}/{platform}` part; `SharePoint` words friendly dates only
/// for browsers.
pub const TEAMS_WEB_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/157.0.0.0 Safari/537.36 Teams/26276.513.5241.9675/1415";
const DEFAULT_CHAT_SERVICE: &str = "https://amer.ng.msg.teams.microsoft.com";
const CHATSVCAGG: &str = "https://chatsvcagg.teams.microsoft.com";

/// Authenticated client that handles both Graph (AAD) and Teams (Skype) APIs.
pub struct TeamsClient {
    http: reqwest::Client,
    config: std::sync::Arc<Config>,
}

impl TeamsClient {
    /// The signed-in user's display name, for message `imdisplayname`.
    pub fn display_name(&self) -> Option<String> {
        self.config.display_name()
    }

    /// The signed-in tenant.
    pub fn tenant_id(&self) -> Option<String> {
        self.config.tenant_id()
    }

    /// Teams' authz `licenseDetails` for the signed-in user.
    pub fn license_details(&self) -> Option<serde_json::Value> {
        self.config.get_license_details()
    }

    /// The signed-in user's sign-in name (user@domain).
    pub fn user_principal_name(&self) -> Option<String> {
        self.config.user_principal_name()
    }

    /// The signed-in user's object id (a work account's Entra `oid`).
    pub fn object_id(&self) -> Option<String> {
        self.config.object_id()
    }

    /// The signed-in account's identity.
    pub fn identity(&self) -> Option<&crate::identity::AccountIdentity> {
        self.config.identity()
    }

    /// The signed-in user's own MRI, to recognise their own messages and
    /// name them in requests.
    pub fn self_mri(&self) -> Option<String> {
        self.config.self_mri()
    }

    /// Whether a personal Microsoft account (Teams free) is signed in.
    pub fn is_personal(&self) -> bool {
        self.identity()
            .is_some_and(super::super::identity::AccountIdentity::is_personal)
    }

    /// Teams free's product headers on a chat-service request, as its web
    /// worker sends them (`ms-ic3-product: tfl`, `ms-ic3-additional-product:
    /// Sfl`, captured 2026-11-27); a work account's requests are unchanged.
    fn chat_product(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.is_personal() {
            req.header("ms-ic3-product", "tfl")
                .header("ms-ic3-additional-product", "Sfl")
        } else {
            req
        }
    }

    /// A middle-tier request's credentials: the bearer `token`, and for a
    /// personal account its Skype token too (Teams free's middle tier
    /// refuses either alone with 401; live check 2026-11-27).
    pub fn middle_tier_auth(
        &self,
        req: reqwest::RequestBuilder,
        token: &str,
    ) -> reqwest::RequestBuilder {
        let req = req.bearer_auth(token);
        match self
            .is_personal()
            .then(|| self.skype_token().ok())
            .flatten()
        {
            Some(skype) => req.header("x-skypetoken", skype),
            None => req,
        }
    }

    /// Load config and build client. Renews the tokens that are missing or
    /// about to expire first: the access and Graph tokens, and the Skype
    /// token on its own expiry (a personal account's lasts 8 hours, less
    /// than its other tokens; see [`crate::auth::oauth::refresh_expired`]).
    pub async fn new() -> Result<Self> {
        let started = std::time::Instant::now();
        let mut config = Config::shared()?;

        if crate::auth::oauth::needs_refresh(&config) {
            if config.get_refresh_token().is_some() {
                tracing::info!("Tokens missing or expired, refreshing...");
                match crate::auth::oauth::refresh_expired().await {
                    Ok(true) => {
                        config = Config::shared()?;
                        tracing::info!("Token refreshed");
                    }
                    Ok(false) => {
                        bail!("No refresh token available. {}", sign_in_again());
                    }
                    Err(e) => {
                        bail!("Token refresh failed: {:#}. {}", e, sign_in_again());
                    }
                }
            } else {
                bail!(
                    "{}",
                    no_refresh_token_message(config.get_access_token().is_some())
                );
            }
        }

        let http = token_hosts::http_client();
        tracing::debug!(
            target: crate::net::TARGET,
            ms = started.elapsed().as_millis() as u64,
            "TeamsClient::new"
        );
        Ok(Self { http, config })
    }

    /// A client over the stored sign-in as it is: no token is renewed and
    /// nothing is sent, so it serves what is read from the stored
    /// configuration only (the regional hosts).
    pub(crate) fn from_stored() -> Result<Self> {
        Ok(Self {
            http: token_hosts::http_client(),
            config: Config::shared()?,
        })
    }

    /// A client over `config` as it is (no refresh), through this thread's
    /// test server ([`crate::test_support::MockServer`]).
    #[cfg(any(test, feature = "test-support"))]
    #[cfg_attr(ost_coverage, coverage(off))]
    pub(crate) fn for_tests(config: Config) -> Self {
        Self {
            http: token_hosts::http_client(),
            config: std::sync::Arc::new(config),
        }
    }

    fn graph_token(&self) -> Result<String> {
        let token = self
            .config
            .get_graph_token()
            .with_context(|| format!("No Graph token. {}", sign_in_first()))?;
        if token.is_expired() {
            bail!("Graph token expired. {}", sign_in_again());
        }
        Ok(token.token)
    }

    /// The permissions (`scp` claim, space separated) the stored Graph token
    /// names; None without a token or when it is not a JWT. Read only to decide
    /// what to offer, never to authorize.
    pub fn graph_scopes(&self) -> Option<String> {
        let token = self.config.get_graph_token()?;
        crate::identity::jwt_claim(&token.token, "scp")
    }

    /// The primary access token (a work account's Teams token, a personal
    /// account's middle tier token), for services that take it as a
    /// bearer next to the Skype token.
    pub fn access_token_value(&self) -> Result<String> {
        let token = self
            .config
            .get_access_token()
            .with_context(|| format!("Not signed in. {}", sign_in_first()))?;
        if token.is_expired() {
            bail!("Access token expired. {}", sign_in_again());
        }
        Ok(token.token)
    }

    /// The Skype token, for services that want it as `x-skypetoken`.
    pub fn skype_token_value(&self) -> Result<String> {
        self.skype_token()
    }

    fn skype_token(&self) -> Result<String> {
        let token = self
            .config
            .get_skype_token()
            .with_context(|| format!("No Skype token. {}", sign_in_first()))?;
        if token.is_expired() {
            bail!("Skype token expired. {}", sign_in_again());
        }
        Ok(token.token)
    }

    /// GET request to Microsoft Graph API (bearer auth with Graph token).
    pub async fn graph_get(&self, path: &str) -> Result<reqwest::Response> {
        let token = self.graph_token()?;
        let url = format!("{GRAPH_BASE}{path}");
        token_hosts::ensure(&url, Audience::Graph)?;
        tracing::debug!("Graph GET {}", url);

        let resp = self
            .http
            .get(&url)
            .bearer_auth(&token)
            .send_timed()
            .await
            .with_context(|| format!("Graph GET {url} failed"))?;

        check_response(resp, &url).await
    }

    /// POST request to Microsoft Graph API (bearer auth with Graph token).
    /// GET with extra request headers (e.g. `ConsistencyLevel` for $search).
    pub async fn graph_get_with(
        &self,
        path: &str,
        headers: &[(&str, &str)],
    ) -> Result<reqwest::Response> {
        let token = self.graph_token()?;
        let url = format!("{GRAPH_BASE}{path}");
        token_hosts::ensure(&url, Audience::Graph)?;
        tracing::debug!("Graph GET {}", url);
        let mut req = self.http.get(&url).bearer_auth(token);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let resp = req
            .send_timed()
            .await
            .with_context(|| format!("Graph GET {url} failed"))?;
        check_response(resp, &url).await
    }

    /// GET a Graph resource that may not exist: `Ok(None)` for 404.
    pub async fn graph_get_opt(&self, path: &str) -> Result<Option<reqwest::Response>> {
        let token = self.graph_token()?;
        let url = format!("{GRAPH_BASE}{path}");
        token_hosts::ensure(&url, Audience::Graph)?;
        let resp = self
            .http
            .get(&url)
            .bearer_auth(&token)
            .send_timed()
            .await
            .with_context(|| format!("Graph GET {url} failed"))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Ok(Some(check_response(resp, &url).await?))
    }

    pub async fn graph_post(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<reqwest::Response> {
        let token = self.graph_token()?;
        let url = format!("{GRAPH_BASE}{path}");
        token_hosts::ensure(&url, Audience::Graph)?;
        tracing::debug!("Graph POST {}", url);

        let resp = self
            .http
            .post(&url)
            .bearer_auth(&token)
            .json(body)
            .send_timed()
            .await
            .with_context(|| format!("Graph POST {url} failed"))?;

        check_response(resp, &url).await
    }

    /// GET or POST on Graph's beta endpoint (features v1.0 lacks, such as
    /// a site's recycle bin). `body` None is a GET.
    pub async fn graph_beta(
        &self,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<reqwest::Response> {
        let token = self.graph_token()?;
        let url = format!("https://graph.microsoft.com/beta{path}");
        token_hosts::ensure(&url, Audience::Graph)?;
        let req = match body {
            Some(b) => self.http.post(&url).json(b),
            None => self.http.get(&url),
        }
        .bearer_auth(&token);
        let resp = req
            .send_timed()
            .await
            .with_context(|| format!("Graph beta {url} failed"))?;
        check_response(resp, &url).await
    }

    /// POST a raw body with its content type (`OneNote` takes XHTML).
    pub async fn graph_post_raw(
        &self,
        path: &str,
        content_type: &str,
        body: String,
    ) -> Result<reqwest::Response> {
        let token = self.graph_token()?;
        let url = format!("{GRAPH_BASE}{path}");
        token_hosts::ensure(&url, Audience::Graph)?;
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&token)
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(body)
            .send_timed()
            .await
            .with_context(|| format!("Graph {url} failed"))?;
        check_response(resp, &url).await
    }

    /// PATCH on Graph's beta endpoint.
    pub async fn graph_beta_patch(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<reqwest::Response> {
        let token = self.graph_token()?;
        let url = format!("https://graph.microsoft.com/beta{path}");
        token_hosts::ensure(&url, Audience::Graph)?;
        let resp = self
            .http
            .patch(&url)
            .bearer_auth(&token)
            .json(body)
            .send_timed()
            .await
            .with_context(|| format!("Graph beta {url} failed"))?;
        check_response(resp, &url).await
    }

    /// PATCH a Graph path with a JSON body.
    pub async fn graph_patch(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<reqwest::Response> {
        let token = self.graph_token()?;
        let url = format!("{GRAPH_BASE}{path}");
        token_hosts::ensure(&url, Audience::Graph)?;
        let resp = self
            .http
            .patch(&url)
            .bearer_auth(&token)
            .json(body)
            .send_timed()
            .await
            .with_context(|| format!("Graph PATCH {url} failed"))?;
        check_response(resp, &url).await
    }

    /// PATCH or DELETE a Graph path with extra headers (Planner needs
    /// `If-Match: <etag>`); `body` is None for DELETE.
    pub async fn graph_change_with(
        &self,
        path: &str,
        body: Option<&serde_json::Value>,
        headers: &[(&str, &str)],
    ) -> Result<reqwest::Response> {
        let token = self.graph_token()?;
        let url = format!("{GRAPH_BASE}{path}");
        token_hosts::ensure(&url, Audience::Graph)?;
        let mut req = match body {
            Some(b) => self.http.patch(&url).json(b),
            None => self.http.delete(&url),
        }
        .bearer_auth(&token);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let resp = req
            .send_timed()
            .await
            .with_context(|| format!("Graph change {url} failed"))?;
        check_response(resp, &url).await
    }

    /// DELETE a Graph path.
    pub async fn graph_delete(&self, path: &str) -> Result<reqwest::Response> {
        let token = self.graph_token()?;
        let url = format!("{GRAPH_BASE}{path}");
        token_hosts::ensure(&url, Audience::Graph)?;
        let resp = self
            .http
            .delete(&url)
            .bearer_auth(&token)
            .send_timed()
            .await
            .with_context(|| format!("Graph DELETE {url} failed"))?;
        check_response(resp, &url).await
    }

    /// PUT raw bytes to a Graph path (small file uploads).
    pub async fn graph_put_bytes(
        &self,
        path: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> Result<reqwest::Response> {
        let token = self.graph_token()?;
        let url = format!("{GRAPH_BASE}{path}");
        token_hosts::ensure(&url, Audience::Graph)?;
        let resp = token_hosts::transfer_client()
            .put(&url)
            .bearer_auth(&token)
            .header("Content-Type", content_type)
            .body(bytes)
            .send_timed()
            .await
            .with_context(|| format!("Graph PUT {url} failed"))?;
        check_response(resp, &url).await
    }

    /// GET request to Teams/Skype API (X-SkypeToken header).
    pub async fn teams_get(&self, url: &str) -> Result<reqwest::Response> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        tracing::debug!("Teams GET {}", url);

        let resp = self
            .http
            .get(url)
            .header("X-SkypeToken", &token)
            .send_timed()
            .await
            .with_context(|| format!("Teams GET {url} failed"))?;

        check_response(resp, url).await
    }

    /// POST request to Teams/Skype API (X-SkypeToken header).
    pub async fn teams_post(
        &self,
        url: &str,
        body: &serde_json::Value,
    ) -> Result<reqwest::Response> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        tracing::debug!("Teams POST {}", url);

        let resp = self
            .http
            .post(url)
            .header("X-SkypeToken", &token)
            .json(body)
            .send_timed()
            .await
            .with_context(|| format!("Teams POST {url} failed"))?;

        check_response(resp, url).await
    }

    /// Chat service base URL from `region_gtms`, falling back to default. A
    /// personal account's is Teams free's front door (`chatServiceAfd`,
    /// `https://teams.live.com/api/chatsvc/consumer`), which its web client
    /// uses.
    pub fn chat_service_url(&self) -> String {
        if self.is_personal()
            && let Some(afd) = self.region_endpoint("chatServiceAfd")
        {
            return afd;
        }
        self.config
            .get_region_gtms()
            .and_then(|v| {
                v.get("chatService")
                    .and_then(|s| s.as_str())
                    .map(String::from)
            })
            .unwrap_or_else(|| DEFAULT_CHAT_SERVICE.to_string())
    }

    /// Teams' CSA (chat service aggregator) base for this account,
    /// `https://teams.microsoft.com/api/csa/{region}`: the profile's
    /// `chatSvcAggAfd` when it has one, else the region named by the chat
    /// service host's first label (`amer.ng.msg…` → `amer`). The two can
    /// differ: issue #400's tenant has its chat service on `se.…` and its
    /// CSA on `/api/csa/emea`, and `/api/csa/se` answered 401.
    pub fn csa_base(&self) -> String {
        if let Some(afd) = self.region_endpoint("chatSvcAggAfd")
            && afd.contains("/api/csa/")
        {
            return afd;
        }
        let region = self
            .chat_service_url()
            .split("//")
            .nth(1)
            .and_then(|h| h.split('.').next())
            .unwrap_or("amer")
            .to_string();
        format!("https://teams.microsoft.com/api/csa/{region}")
    }

    /// The Teams middle-tier base URL (e.g. …/api/mt/part/amer-03) from
    /// `region_gtms`, which serves pictures among other things.
    pub fn middle_tier_url(&self) -> Option<String> {
        self.config
            .get_region_gtms()?
            .get("middleTier")?
            .as_str()
            .filter(|u| token_hosts::allowed(u, Audience::Teams))
            .map(|u| u.trim_end_matches('/').to_string())
    }

    /// Any endpoint from `region_gtms` by its key (such as
    /// "appsSuggestionService"). These and the ones above carry Teams'
    /// tokens, so each must be on Teams' services
    /// ([`token_hosts::allowed`]), where every regional endpoint authsvc
    /// hands out is; anything else is as good as none.
    pub fn region_endpoint(&self, key: &str) -> Option<String> {
        self.config
            .get_region_gtms()?
            .get(key)?
            .as_str()
            .filter(|u| token_hosts::allowed(u, Audience::Teams))
            .map(|u| u.trim_end_matches('/').to_string())
    }

    /// Teams' media store (AMS) base URL from `region_gtms` ("ams").
    pub fn ams_url(&self) -> Option<String> {
        self.config
            .get_region_gtms()?
            .get("ams")?
            .as_str()
            .filter(|u| token_hosts::allowed(u, Audience::Teams))
            .map(|u| u.trim_end_matches('/').to_string())
    }

    /// The AMS v2 gateway (asyncgw) base URL from `region_gtms` ("amsV2"),
    /// where custom emoji pictures are served.
    pub fn ams_v2_url(&self) -> Option<String> {
        self.config
            .get_region_gtms()?
            .get("amsV2")?
            .as_str()
            .filter(|u| token_hosts::allowed(u, Audience::Teams))
            .map(|u| u.trim_end_matches('/').to_string())
    }

    /// The shared HTTP client ([`token_hosts::http_client`]): a server that
    /// goes quiet for a minute fails the request. Uploads use
    /// [`Self::transfer`].
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// The shared client for uploads and slow answers
    /// ([`token_hosts::transfer_client`]): no read timeout.
    pub fn transfer(&self) -> reqwest::Client {
        token_hosts::transfer_client()
    }

    /// Chat service aggregator URL from `region_gtms`, falling back to default
    /// (also when the value isn't on Teams' services: it carries tokens,
    /// [`token_hosts::allowed`]).
    pub fn chatsvcagg_url(&self) -> String {
        self.config
            .get_region_gtms()
            .and_then(|v| {
                v.get("chatServiceAggregator")
                    .and_then(|s| s.as_str())
                    .filter(|u| token_hosts::allowed(u, Audience::Teams))
                    .map(String::from)
            })
            .unwrap_or_else(|| CHATSVCAGG.to_string())
    }

    /// GET using `Authorization: Bearer {skype_token}` with client version header (CSA/AFD endpoint).
    pub async fn csa_get(&self, url: &str) -> Result<reqwest::Response> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        tracing::debug!("CSA GET {}", url);

        let resp = self
            .http
            .get(url)
            .bearer_auth(&token)
            .header("x-ms-client-version", "1416/1.0.0.2024050301")
            .send_timed()
            .await
            .with_context(|| format!("CSA GET {url} failed"))?;

        check_response(resp, url).await
    }

    /// POST to CSA (the chat service aggregator) with the same auth as
    /// `csa_get`; the reply is returned whatever its status.
    pub async fn csa_post(
        &self,
        url: &str,
        body: &serde_json::Value,
        headers: &[(&str, &str)],
    ) -> Result<reqwest::Response> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        tracing::debug!("CSA POST {}", url);
        let mut req = self
            .http
            .post(url)
            .bearer_auth(&token)
            .header("x-ms-client-version", "1416/1.0.0.2024050301")
            .json(body);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        req.send_timed()
            .await
            .with_context(|| format!("CSA POST {url} failed"))
    }

    /// GET using `Authentication: skypetoken=...` header (native chat API).
    pub async fn chat_get(&self, url: &str) -> Result<reqwest::Response> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        tracing::debug!("Chat GET {}", url);

        let resp = self
            .http
            .get(url)
            .header("Authentication", format!("skypetoken={token}"));
        let resp = self
            .chat_send(url, self.chat_product(resp))
            .await
            .with_context(|| format!("Chat GET {url} failed"))?;

        check_response(resp, url).await
    }

    /// [`Self::chat_get`] with more request headers.
    pub async fn chat_get_with(
        &self,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<reqwest::Response> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        tracing::debug!("Chat GET {}", url);
        let req = self
            .http
            .get(url)
            .header("Authentication", format!("skypetoken={token}"));
        let req = headers
            .iter()
            .fold(self.chat_product(req), |r, (k, v)| r.header(*k, *v));
        let resp = self
            .chat_send(url, req)
            .await
            .with_context(|| format!("Chat GET {url} failed"))?;
        check_response(resp, url).await
    }

    /// POST using `Authentication: skypetoken=...` header (native chat API).
    pub async fn chat_post(
        &self,
        url: &str,
        body: &serde_json::Value,
    ) -> Result<reqwest::Response> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        tracing::debug!("Chat POST {}", url);

        let resp = self
            .http
            .post(url)
            .header("Authentication", format!("skypetoken={token}"))
            .json(body);
        let resp = self
            .chat_send(url, self.chat_product(resp))
            .await
            .with_context(|| format!("Chat POST {url} failed"))?;

        check_response(resp, url).await
    }

    /// POST a JSON body given as text (its keys in the order the client
    /// sends them) to the chat service.
    pub async fn chat_post_text(&self, url: &str, body: &str) -> Result<reqwest::Response> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        tracing::debug!("Chat POST {}", url);
        let resp = self
            .http
            .post(url)
            .header("Authentication", format!("skypetoken={token}"))
            .header("Content-Type", "application/json")
            .body(body.to_string());
        let resp = self
            .chat_send(url, self.chat_product(resp))
            .await
            .with_context(|| format!("Chat POST {url} failed"))?;
        check_response(resp, url).await
    }

    /// POST to the chat service and hand back the reply whatever its status
    /// (the send pipeline classifies failures itself). Err only when no reply
    /// came at all.
    pub async fn chat_post_unchecked(
        &self,
        url: &str,
        body: &serde_json::Value,
        headers: &[(&str, &str)],
    ) -> Result<reqwest::Response> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        tracing::debug!("Chat POST {}", url);
        let mut req = self
            .http
            .post(url)
            .header("Authentication", format!("skypetoken={token}"))
            .json(body);
        req = self.chat_product(req);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        // (Not through the shared throttle: the send pipeline keeps Teams'
        // own per-message retry, Retry-After included.)
        req.send_timed()
            .await
            .with_context(|| format!("Chat POST {url} failed"))
    }

    /// GET from Teams' media store (AMS), which wants `skype_token`.
    pub async fn ams_get(&self, url: &str) -> Result<Vec<u8>> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        let resp = self
            .http
            .get(url)
            .header("Authorization", format!("skype_token {token}"))
            .send_timed()
            .await
            .context("Media GET failed")?;
        let resp = check_response(resp, url).await?;
        resp.bytes_capped().await.context("Media body")
    }

    /// [`Self::ams_get`], giving up once the body passes `max` bytes
    /// (pictures that come through Teams' URL proxy are third-party).
    pub async fn ams_get_capped(&self, url: &str, max: usize) -> Result<Vec<u8>> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        let resp = self
            .http
            .get(url)
            .header("Authorization", format!("skype_token {token}"))
            .send_timed()
            .await
            .context("Media GET failed")?;
        let resp = check_response(resp, url).await?;
        crate::net::read_capped(resp, max)
            .await
            .context("Media body")
    }

    /// Upload a picture to AMS for the members of `conv`, as Teams does for
    /// inline pictures: `POST {ams}/v1/objects/` with type `pish/image` and
    /// read permission for the conversation, then `PUT …/content/imgpsh`
    /// with the bytes. Returns the object id.
    pub async fn ams_upload_image(
        &self,
        conv: &str,
        bytes: Vec<u8>,
        filename: &str,
    ) -> Result<String> {
        self.ams_upload_image_for(conv, bytes, filename).await
    }

    /// As `ams_upload_image`, readable by `conv`: a conversation id, or
    /// `*:tid:{tenant}` for the whole organisation (custom emoji).
    pub async fn ams_upload_image_for(
        &self,
        conv: &str,
        bytes: Vec<u8>,
        filename: &str,
    ) -> Result<String> {
        self.ams_upload_image_mode(conv, bytes, filename, None)
            .await
    }

    /// As `ams_upload_image`, as Teams free stores a picture file's preview
    /// (captured 2026-11-28): `sharingMode: Attached`, also in the
    /// `x-ams-post-sharing-mode` header.
    pub async fn ams_upload_image_attached(
        &self,
        conv: &str,
        bytes: Vec<u8>,
        filename: &str,
    ) -> Result<String> {
        self.ams_upload_image_mode(conv, bytes, filename, Some("Attached"))
            .await
    }

    async fn ams_upload_image_mode(
        &self,
        conv: &str,
        bytes: Vec<u8>,
        filename: &str,
        sharing_mode: Option<&str>,
    ) -> Result<String> {
        let token = self.skype_token()?;
        let base = self
            .ams_url()
            .context("No media store address for this account")?;
        token_hosts::ensure(&base, Audience::Teams)?;
        let auth = format!("skype_token {token}");
        // AMS reads the caller's platform from the User-Agent's
        // `Teams/{version}/{platform}` part (Teams desktop sends …/49) and
        // refuses a request without it; the app is platform 1415 elsewhere.
        const UA: &str = TEAMS_WEB_UA;
        let mut body = serde_json::json!({
            "type": "pish/image",
            "permissions": { conv: ["read"] },
            "filename": filename,
        });
        let mut req = self
            .http
            .post(format!("{base}/v1/objects/"))
            .header("Authorization", &auth)
            .header(reqwest::header::USER_AGENT, UA);
        if let Some(mode) = sharing_mode {
            body["sharingMode"] = serde_json::Value::String(mode.to_string());
            req = req.header("x-ams-post-sharing-mode", mode);
        }
        let created = req
            .json(&body)
            .send_timed()
            .await
            .context("Media create failed")?;
        let created = check_response(created, &base).await?;
        let v: serde_json::Value = created.json_capped().await.context("Media create reply")?;
        let id = v
            .get("id")
            .and_then(|i| i.as_str())
            .context("No media object id")?
            .to_string();
        anyhow::ensure!(
            id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "Unexpected media object id"
        );
        let put = token_hosts::transfer_client()
            .put(format!("{base}/v1/objects/{id}/content/imgpsh"))
            .header("Authorization", &auth)
            .header(reqwest::header::USER_AGENT, UA)
            .header("Content-Type", "application/octet-stream")
            .body(bytes)
            .send_timed()
            .await
            .context("Media upload failed")?;
        check_response(put, &base).await?;
        Ok(id)
    }

    /// Store a recorded video clip in AMS for the members of `conv`, as
    /// Teams does after its recorder (captured on winpc, 2026-11-14):
    /// `POST {ams}/v1/objects/` with type `sharing/videototranscode`, then
    /// `PUT …/content/thumbnail` (the poster), `…/content/original` (the
    /// recording) and `…/content/transcript_info`. AMS then transcodes it
    /// (`…/views/video`). Returns the object id.
    pub async fn ams_upload_video(
        &self,
        conv: &str,
        original: Vec<u8>,
        thumbnail: Vec<u8>,
    ) -> Result<String> {
        let token = self.skype_token()?;
        let base = self
            .ams_url()
            .context("No media store address for this account")?;
        token_hosts::ensure(&base, Audience::Teams)?;
        let auth = format!("skype_token {token}");
        const UA: &str = TEAMS_WEB_UA;
        let created = self
            .http
            .post(format!("{base}/v1/objects/"))
            .header("Authorization", &auth)
            .header(reqwest::header::USER_AGENT, UA)
            .json(&serde_json::json!({
                "type": "sharing/videototranscode",
                "permissions": { conv: ["read"] },
                "sharingMode": "Unknown",
            }))
            .send_timed()
            .await
            .context("Media create failed")?;
        let created = check_response(created, &base).await?;
        let v: serde_json::Value = created.json_capped().await.context("Media create reply")?;
        let id = v
            .get("id")
            .and_then(|i| i.as_str())
            .context("No media object id")?
            .to_string();
        anyhow::ensure!(
            id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "Unexpected media object id"
        );
        for (content, bytes) in [
            ("thumbnail", thumbnail),
            ("original", original),
            ("transcript_info", b"transcript_info".to_vec()),
        ] {
            let put = token_hosts::transfer_client()
                .put(format!("{base}/v1/objects/{id}/content/{content}"))
                .header("Authorization", &auth)
                .header(reqwest::header::USER_AGENT, UA)
                .header("Content-Type", "application/octet-stream")
                .body(bytes)
                .send_timed()
                .await
                .context("Media upload failed")?;
            check_response(put, &base).await?;
        }
        Ok(id)
    }

    /// `chat_request` with extra headers.
    pub async fn chat_request_with(
        &self,
        method: reqwest::Method,
        url: &str,
        body: &serde_json::Value,
        headers: &[(&str, &str)],
    ) -> Result<reqwest::Response> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        tracing::debug!("Chat {} {}", method, url);
        let req = self
            .http
            .request(method.clone(), url)
            .header("Authentication", format!("skypetoken={token}"));
        let req = self.chat_product(req);
        let req = headers
            .iter()
            .fold(req, |r, (k, v)| r.header(*k, *v))
            .json(body);
        let resp = self
            .chat_send(url, req)
            .await
            .with_context(|| format!("Chat {method} {url} failed"))?;
        check_response(resp, url).await
    }

    /// Any method with `Authentication: skypetoken=...` (native chat API).
    pub async fn chat_request(
        &self,
        method: reqwest::Method,
        url: &str,
        body: &serde_json::Value,
    ) -> Result<reqwest::Response> {
        let token = self.skype_token()?;
        token_hosts::ensure(url, Audience::Teams)?;
        tracing::debug!("Chat {} {}", method, url);
        let resp = self
            .http
            .request(method.clone(), url)
            .header("Authentication", format!("skypetoken={token}"))
            .json(body);
        let resp = self
            .chat_send(url, self.chat_product(resp))
            .await
            .with_context(|| format!("Chat {method} {url} failed"))?;
        check_response(resp, url).await
    }

    /// Send a chat-service request through the service's shared throttle
    /// ([`chat_gate`]): while the service has asked for a wait (a 429), a
    /// call waits out the last two seconds of it or is refused at once as
    /// throttled (an [`HttpError`] 429 with the time left), without
    /// reaching the service; a reply's status opens or closes it again.
    async fn chat_send(
        &self,
        url: &str,
        req: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response> {
        chat_gate::admit(url).await?;
        let resp = req.send_timed().await?;
        chat_gate::note(url, resp.status().as_u16(), retry_after(resp.headers()));
        Ok(resp)
    }
}

/// The chat service's throttle as Teams honours it (TASK-0728): its
/// retry policy waits after a 429 for the reply's `Retry-After`, or for
/// its own backoff when there is none (`0.5 × 4^n` s plus up to `2^n`
/// s, at most 144 s; 26304's `nextDelay`), before the next call. Teams'
/// calls share one service, so one 429 holds back every caller here:
/// a host's gate stays closed until then, and each further 429 in a row
/// lengthens it. Any other reply opens it.
pub mod chat_gate {
    use crate::instance::Scoped;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    struct Gate {
        until: Instant,
        refusals: u32,
    }

    static GATES: Scoped<Mutex<Option<HashMap<String, Gate>>>> = Scoped::new(|| Mutex::new(None));

    /// A wait this short is waited out rather than refused.
    const WAIT_OUT: Duration = Duration::from_secs(2);
    const MAX_BACKOFF: Duration = Duration::from_secs(144);

    /// The gate a URL goes through: its scheme, host and port (in a test,
    /// with the test's own server, so tests running side by side don't
    /// share one).
    fn key(url: &str) -> String {
        let k = url::Url::parse(url).map_or_default(|u| {
            format!(
                "{}://{}:{}",
                u.scheme(),
                u.host_str().unwrap_or_default(),
                u.port_or_known_default().unwrap_or(0)
            )
        });
        #[cfg(any(test, feature = "test-support"))]
        if let Some(addr) = crate::auth::token_hosts::test_route::addr() {
            return format!("{k}@{addr}");
        }
        k
    }

    /// A test's server starts with open gates: its address (an ephemeral
    /// port) may be one an earlier test's server had, whose 429 is still
    /// held here.
    #[cfg(any(test, feature = "test-support"))]
    pub fn forget_test_server(addr: std::net::SocketAddr) {
        let mut gates = GATES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(m) = gates.as_mut() {
            m.retain(|k, _| !k.ends_with(&format!("@{addr}")));
        }
    }

    /// Teams' backoff after the `n`th 429 in a row that named no wait
    /// (without its random part: the low end of each step).
    pub fn backoff(n: u32) -> Duration {
        let e = n.saturating_sub(1).min(8) as i32;
        let secs = 0.5 * 4f64.powi(e) + 0.5 * 2f64.powi(e);
        Duration::from_secs_f64(secs).min(MAX_BACKOFF)
    }

    /// How long the gate for `url` stays closed from now (zero: open).
    pub fn remaining(url: &str) -> Duration {
        let now = Instant::now();
        GATES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .and_then(|m| m.get(&key(url)))
            .map_or(Duration::ZERO, |g| g.until.saturating_duration_since(now))
    }

    /// Before a call: wait out a short rest, or refuse it as throttled.
    /// (After a wait the gate is looked at again: another call's 429 may
    /// have lengthened it meanwhile.)
    pub async fn admit(url: &str) -> anyhow::Result<()> {
        let mut left = remaining(url);
        while !left.is_zero() && left <= WAIT_OUT {
            tokio::time::sleep(left).await;
            left = remaining(url);
        }
        if left.is_zero() {
            return Ok(());
        }
        Err(super::HttpError {
            status: 429,
            url: url.to_string(),
            body: format!(
                "throttled: the chat service asked to wait {} s more",
                left.as_secs()
            ),
            retry_after: Some(left),
        }
        .into())
    }

    /// After a reply: a 429 closes the gate (for its Retry-After, else the
    /// backoff); anything else opens it once its wait is over.
    pub fn note(url: &str, status: u16, retry_after: Option<Duration>) {
        let mut gates = GATES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let gates = gates.get_or_insert_with(HashMap::new);
        let k = key(url);
        if status != 429 {
            // (Only a gate whose wait is over opens: an answer to a call
            // sent before another call's 429 doesn't end that wait.)
            if gates.get(&k).is_some_and(|g| Instant::now() >= g.until) {
                gates.remove(&k);
            }
            return;
        }
        let refusals = gates.get(&k).map_or(0, |g| g.refusals) + 1;
        let wait = retry_after
            .unwrap_or_else(|| backoff(refusals))
            .min(super::RETRY_AFTER_CAP);
        tracing::warn!(
            "chat service throttled ({k}): holding calls for {} ms",
            wait.as_millis()
        );
        // (Never shorter than a wait already running: an earlier 429 may
        // have asked for longer.)
        let until = gates.get(&k).map_or(Instant::now() + wait, |g| {
            g.until.max(Instant::now() + wait)
        });
        gates.insert(k, Gate { until, refusals });
    }
}

/// Check HTTP response status code and return a clear error on failure.
async fn check_response(resp: reqwest::Response, url: &str) -> Result<reqwest::Response> {
    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        // An HttpError under the familiar text, so callers can tell an
        // expired sign-in (401) from other failures.
        return Err(anyhow::Error::new(HttpError {
            status: 401,
            url: url.to_string(),
            body: String::new(),
            retry_after: None,
        })
        .context(format!(
            "401 Unauthorized for {url}. The sign-in may be invalid: sign in again."
        )));
    }
    if !status.is_success() {
        let retry_after = retry_after(resp.headers());
        tracing::debug!(
            status = status.as_u16(),
            url = url.split('?').next().unwrap_or_default(),
            "HTTP error answer"
        );
        let body = resp.text_capped().await.unwrap_or_default();
        return Err(HttpError {
            status: status.as_u16(),
            url: url.to_string(),
            body,
            retry_after,
        }
        .into());
    }
    Ok(resp)
}

/// A service's error answer, worded "HTTP {status} for {url}: {body}",
/// with the wait it asked for (`Retry-After`) when it throttled the
/// request.
#[derive(Debug)]
pub struct HttpError {
    pub status: u16,
    pub url: String,
    pub body: String,
    pub retry_after: Option<std::time::Duration>,
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP {} for {}: {}", self.status, self.url, self.body)
    }
}

impl std::error::Error for HttpError {}

/// A `Retry-After` in seconds, as the Teams services send it. Zero (the
/// chat service's throttle sends `Retry-After: 0`) says nothing, as for
/// Teams' retry policy, which waits only for a positive one.
pub(crate) fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<std::time::Duration> {
    let secs: f64 = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    // A value too large for a Duration (`1e20`, `inf`) panicked in
    // `from_secs_f64`, and one that fits but runs past what an `Instant`
    // can hold panicked where the wait is added to now (chat_sync): any
    // wait is read as at most a day (TASK-0456).
    (secs > 0.0).then(|| {
        std::time::Duration::try_from_secs_f64(secs)
            .map_or(RETRY_AFTER_CAP, |d| d.min(RETRY_AFTER_CAP))
    })
}

/// The longest wait a `Retry-After` is read as.
const RETRY_AFTER_CAP: std::time::Duration = std::time::Duration::from_hours(24);

/// The longest `Retry-After` waited for before asking again; a longer one
/// fails the request.
const MAX_RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

/// Whether `e` is a throttle (HTTP 429) under whatever context wraps it:
/// a service's answer, or the shared chat-service gate refusing at once
/// (whose error a caller such as `chat_get` wraps, so its outer text
/// doesn't say 429).
pub fn is_throttled(e: &anyhow::Error) -> bool {
    match e.chain().find_map(|c| c.downcast_ref::<HttpError>()) {
        Some(h) => h.status == 429,
        None => format!("{e:#}").contains("HTTP 429"),
    }
}

/// How long to wait before asking again after the error `e`: for a
/// throttled request (HTTP 429), the `Retry-After` it gave, else
/// `fallback`. `None` for any other error, or for a wait longer than
/// [`MAX_RETRY_AFTER`].
pub fn throttle_wait(
    e: &anyhow::Error,
    fallback: std::time::Duration,
) -> Option<std::time::Duration> {
    match e.chain().find_map(|c| c.downcast_ref::<HttpError>()) {
        Some(h) if h.status == 429 => Some(h.retry_after.unwrap_or(fallback)),
        Some(_) => None,
        // An error that only quotes one in its text.
        None => format!("{e:#}").contains("HTTP 429").then_some(fallback),
    }
    .filter(|w| *w <= MAX_RETRY_AFTER)
}

/// Teams' HTTP layer waits and asks again when a service throttles a
/// request (HTTP 429): as long as its `Retry-After` says (Teams'
/// `HttpThrottleHandler`), or 2, 4 and 8 s apart when it says nothing; up
/// to three more times.
pub async fn retry_throttled<T, F, Fut>(mut f: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let mut fallback = std::time::Duration::from_secs(2);
    for _ in 0..3 {
        match f().await {
            Err(e) => match throttle_wait(&e, fallback) {
                Some(wait) => {
                    tracing::info!(
                        wait_ms = wait.as_millis() as u64,
                        "throttled (429): asking again"
                    );
                    tokio::time::sleep(wait).await;
                    fallback *= 2;
                }
                None => return Err(e),
            },
            r => return r,
        }
    }
    f().await
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_missing_sign_in_is_worded_without_a_front_end() {
        // A fresh profile isn't "expired".
        assert_eq!(no_refresh_token_message(false), "Not signed in.");
        let expired = no_refresh_token_message(true);
        assert!(
            expired.contains("expired")
                && !expired.contains("teams-cli")
                && !expired.contains("OST"),
            "{expired}"
        );
    }

    fn throttled(retry_after: Option<Duration>) -> anyhow::Error {
        anyhow::Error::new(HttpError {
            status: 429,
            url: "https://chat/v1/threads/19:x@thread.v2".into(),
            body: "API calls quota exceeded! 20Per10Secs".into(),
            retry_after,
        })
        .context("Group members unavailable")
    }

    /// TASK-0728 (Codex on #457): a throttle is one under any context, as
    /// a gate refusal wrapped by `chat_get`; other errors aren't.
    #[test]
    fn a_wrapped_throttle_is_still_a_throttle() {
        let e = throttled(None).context("Chat GET https://chat/x failed");
        assert!(!e.to_string().contains("HTTP 429"));
        assert!(is_throttled(&e));
        assert!(is_throttled(&anyhow::anyhow!("HTTP 429 Too Many Requests")));
        let other = anyhow::Error::new(HttpError {
            status: 503,
            url: "https://chat/x".into(),
            body: String::new(),
            retry_after: None,
        })
        .context("Chat GET https://chat/x failed");
        assert!(!is_throttled(&other));
        assert!(!is_throttled(&anyhow::anyhow!("connection reset")));
    }

    #[test]
    fn throttled_requests_wait_as_the_service_says() {
        let fallback = Duration::from_secs(2);
        let e = throttled(Some(Duration::from_secs(7)));
        assert_eq!(throttle_wait(&e, fallback), Some(Duration::from_secs(7)));
        // The error reads as it always has.
        assert!(format!("{e:#}").contains("HTTP 429 for https://chat/"));
        assert_eq!(throttle_wait(&throttled(None), fallback), Some(fallback));
        // Longer than Teams would wait: fails now.
        assert_eq!(
            throttle_wait(&throttled(Some(Duration::from_secs(600))), fallback),
            None
        );
        let other = anyhow::Error::new(HttpError {
            status: 404,
            url: String::new(),
            body: String::new(),
            retry_after: None,
        });
        assert_eq!(throttle_wait(&other, fallback), None);
        assert_eq!(
            throttle_wait(&anyhow::anyhow!("HTTP 429 for x: busy"), fallback),
            Some(fallback)
        );
    }

    #[test]
    fn retry_after_is_read_in_seconds() {
        let mut h = reqwest::header::HeaderMap::new();
        assert_eq!(retry_after(&h), None);
        h.insert(reqwest::header::RETRY_AFTER, "3".parse().unwrap());
        assert_eq!(retry_after(&h), Some(Duration::from_secs(3)));
        h.insert(reqwest::header::RETRY_AFTER, "0.5".parse().unwrap());
        assert_eq!(retry_after(&h), Some(Duration::from_millis(500)));
        h.insert(reqwest::header::RETRY_AFTER, "soon".parse().unwrap());
        assert_eq!(retry_after(&h), None);
        // The chat service's throttle: no wait given.
        h.insert(reqwest::header::RETRY_AFTER, "0".parse().unwrap());
        assert_eq!(retry_after(&h), None);
    }

    #[test]
    fn a_huge_retry_after_does_not_panic() {
        // `Duration::from_secs_f64(1e20)` panicked (TASK-0456).
        let day = Duration::from_hours(24);
        let mut h = reqwest::header::HeaderMap::new();
        for v in ["1e20", "inf", "18446744073709551615", "1e15"] {
            h.insert(reqwest::header::RETRY_AFTER, v.parse().unwrap());
            let wait = retry_after(&h).unwrap();
            assert_eq!(wait, day, "{v}");
            // A wait is added to now (chat_sync's retry time).
            let _ = std::time::Instant::now() + wait;
        }
        for v in ["NaN", "-1e20", "-inf"] {
            h.insert(reqwest::header::RETRY_AFTER, v.parse().unwrap());
            assert_eq!(retry_after(&h), None, "{v}");
        }
        assert_eq!(
            throttle_wait(&throttled(Some(day)), Duration::from_secs(2)),
            None
        );
    }

    #[tokio::test]
    async fn throttled_reads_are_asked_again() {
        let tries = std::cell::Cell::new(0);
        let r = retry_throttled(|| {
            tries.set(tries.get() + 1);
            let n = tries.get();
            async move {
                if n < 3 {
                    Err(throttled(Some(Duration::ZERO)))
                } else {
                    Ok(n)
                }
            }
        })
        .await;
        assert_eq!(r.unwrap(), 3);
        // Other errors aren't.
        tries.set(0);
        let r: Result<()> = retry_throttled(|| {
            tries.set(tries.get() + 1);
            async { Err(anyhow::anyhow!("HTTP 403 for x: no")) }
        })
        .await;
        assert!(r.is_err());
        assert_eq!(tries.get(), 1);
    }
}

#[cfg(test)]
#[path = "client_net_tests.rs"]
mod net_tests;
