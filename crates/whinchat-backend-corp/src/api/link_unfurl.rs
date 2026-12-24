// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! App link unfurling: links to sites that have a Teams app get that app's
//! card instead of the plain preview (read from Teams' `AppBasedLinkService`
//! and app-based-link helpers, and captured on winpc 2026-11-16 with
//! Wikipedia Search, "TEST 168a").
//!
//! - **Which app.** An app's message extension declares the links it
//!   unfurls (`messageExtensions[0].messageHandlers[0]` of type `link`, its
//!   `value.domains`). Teams looks among your installed apps first, then
//!   among all message-extension apps; an app you haven't installed is used
//!   only when it supports anonymous access (`supportsAnonymousAccess`, or
//!   ECS `anonymousAppBasedLinkApps`).
//! - **Domains.** A domain without "/" matches `https://{domain}` with `*`
//!   for one label, then the end or a path or query; one with "/" is a
//!   pattern (`*` for anything) found anywhere in the URL. Domains whose
//!   last two labels hold a `*` are ignored.
//! - **Asking the app.** `POST {chat service}/v1/agents/28:{bot}/invoke`
//!   with `{name, appId, value: {url}, imdisplayname, userAadToken,
//!   conversation: {id}}`; the name is `composeExtension/queryLink` for an
//!   installed app and `composeExtension/anonymousQueryLink` otherwise. The
//!   reply is `{composeExtension: {type?, attachments: [{contentType,
//!   content, preview}]}}`: the first attachment is the card, its `preview`
//!   the collapsed preview.
//! - **Sending.** The card goes in `properties.cards` as `{appIcon, appId,
//!   appName, cardClientId: "app-preview-card-ps{32 hex}", contentType,
//!   content}`; the body ends with an `inline-compose-card` span naming it;
//!   `properties.links` carries the preview turned off.

use crate::instance::Scoped;
use crate::net::Capped as _;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::client::TeamsClient;
use super::url_preview::UrlPreview;

/// An app that unfurls a link.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkApp {
    pub app_id: String,
    pub name: String,
    pub icon: String,
    /// The message extension's bot (no `28:`).
    pub bot_id: String,
    /// Installed for you (else used anonymously).
    pub installed: bool,
    pub privacy_url: String,
    pub terms_url: String,
    /// A match you haven't installed that can't unfurl anonymously
    /// (Teams' `MatchButNotInstalled`: the Install permission card).
    #[serde(default)]
    pub needs_install: bool,
    /// The manifest's validDomains: where its sign-in window may talk to
    /// Teams from.
    #[serde(default)]
    pub valid_domains: Vec<String>,
}

/// An app's card for a link.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppCard {
    pub url: String,
    pub app_id: String,
    pub app_name: String,
    pub app_icon: String,
    pub content_type: String,
    pub content: Value,
    /// Unfurled without installing (Teams then shows the app's terms).
    #[serde(default)]
    pub anonymous: bool,
    #[serde(default)]
    pub privacy_url: String,
    #[serde(default)]
    pub terms_url: String,
    /// The collapsed form (the app's `preview` card as a link preview).
    #[serde(default)]
    pub preview: Option<UrlPreview>,
    /// Sent collapsed: the plain preview instead of the card.
    #[serde(default)]
    pub collapsed: bool,
    /// Teams' permission card instead of the app's card (707715,
    /// app-based-link-preview-permission): "install" (Show Preview),
    /// "auth" (Sign in) or "config" (Setup); empty for a card.
    #[serde(default)]
    pub permission: String,
    /// The sign-in / setup address the app gave (auth, config).
    #[serde(default)]
    pub auth_url: String,
    #[serde(default)]
    pub bot_id: String,
    /// The app's validDomains (its sign-in window's allowed origins).
    #[serde(default)]
    pub valid_domains: Vec<String>,
}

/// Teams' `F`: a domain it can use (at least two labels, no `*` in the
/// last two).
pub fn domain_usable(d: &str) -> bool {
    let host = d.split('/').next().unwrap_or("");
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() <= 1 {
        return false;
    }
    !labels[labels.len() - 1].contains('*') && !labels[labels.len() - 2].contains('*')
}

/// Teams' match of a URL against an app's domains (`F6` for host domains,
/// `A` for path patterns).
pub fn domains_match(url: &str, domains: &[String]) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    // Teams' host pattern is `(?i)^https://<labels>((/|\?).*)?$`, each `*`
    // in a label `[^/^.]+`. A parsed https URL always has a path, so that
    // is: the scheme is https and the whole authority (up to the first
    // `/`) matches the labels. Compared label by label rather than with a
    // regex compiled per domain and URL (review H-11).
    let authority = parsed
        .as_str()
        .strip_prefix("https://")
        .map(|rest| rest.split('/').next().unwrap_or(rest));
    let usable: Vec<&String> = domains.iter().filter(|d| domain_usable(d)).collect();
    let (paths, hosts): (Vec<&String>, Vec<&String>) =
        usable.into_iter().partition(|d| d.contains('/'));
    if let Some(authority) = authority
        && hosts.iter().any(|d| host_pattern_matches(d, authority))
    {
        return true;
    }
    // Teams turns `*` into `(.*)`; here the rest is escaped and the match
    // is anchored at the host (compiled once per pattern).
    paths
        .iter()
        .any(|d| path_pattern(d).is_some_and(|re| re.is_match(url)))
}

/// A host domain pattern (`*.wikipedia.org`) against a URL's authority,
/// ignoring case: as many labels, each `*` one or more characters other
/// than `/`, `^` and `.`.
fn host_pattern_matches(pattern: &str, authority: &str) -> bool {
    let pattern = pattern.to_lowercase();
    let authority = authority.to_lowercase();
    let (mut p, mut a) = (pattern.split('.'), authority.split('.'));
    loop {
        match (p.next(), a.next()) {
            (None, None) => return true,
            (Some(pl), Some(al)) if label_matches(pl.as_bytes(), al.as_bytes()) => {}
            _ => return false,
        }
    }
}

/// One label: `*` is one or more bytes other than `/` and `^` (a label
/// has no `.`); the rest is literal. Dynamic programming over (pattern,
/// label) positions, so many wildcards can't make it backtrack for long:
/// at most (pattern + 1) x (label + 1) steps.
fn label_matches(pat: &[u8], s: &[u8]) -> bool {
    let (pn, sn) = (pat.len(), s.len());
    let free = |c: u8| c != b'/' && c != b'^';
    // row[j]: pat[i..] matches s[j..], for the row i being filled; next is
    // row i + 1.
    let mut next = vec![false; sn + 1];
    next[sn] = true;
    let mut row = vec![false; sn + 1];
    for i in (0..pn).rev() {
        row[sn] = false;
        for j in (0..sn).rev() {
            row[j] = if pat[i] == b'*' {
                // The star takes s[j], then ends there or takes more.
                free(s[j]) && (next[j + 1] || row[j + 1])
            } else {
                pat[i] == s[j] && next[j + 1]
            };
        }
        std::mem::swap(&mut row, &mut next);
    }
    next[0]
}

/// The compiled path patterns of each instance (they come from the
/// account's own link apps).
static PATTERNS: Scoped<std::sync::Mutex<std::collections::HashMap<String, Option<regex::Regex>>>> =
    Scoped::new(Default::default);

/// How many patterns the current instance has compiled (tests).
#[cfg(test)]
pub(crate) fn pattern_cache_len() -> usize {
    PATTERNS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .len()
}

/// A path pattern's regex, compiled once (None: Teams' pattern isn't a
/// valid regex, so it never matches).
pub(crate) fn path_pattern(d: &str) -> Option<regex::Regex> {
    let mut cache = PATTERNS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(re) = cache.get(d) {
        return re.clone();
    }
    // The link apps' patterns are a few hundred; a runaway index can't
    // grow the cache for ever.
    if cache.len() >= 4096 {
        cache.clear();
    }
    // (Escaped, so a domain string can't be a regex that matches every link;
    // a `*` in the host stays inside it.)
    let (host, path) = d.split_once('/').unwrap_or((d, ""));
    let stars = |s: &str, any: &str| regex::escape(s).replace("\\*", any);
    let re = regex::Regex::new(&format!(
        "^https://(?i:{})/{}",
        stars(host, "[^/]*"),
        stars(path, ".*")
    ))
    .ok();
    cache.insert(d.to_string(), re.clone());
    re
}

/// An app definition's link handler: (bot, domains, anonymous access).
/// The middle tier's catalog calls message extensions `inputExtensions`
/// (Teams' GraphQL layer renames them `messageExtensions`).
pub fn link_handler(def: &Value) -> Option<(String, Vec<String>, bool)> {
    let me = def
        .get("inputExtensions")
        .or_else(|| def.get("messageExtensions"))?
        .as_array()?
        .first()?;
    let h = me.get("messageHandlers")?.as_array()?.first()?;
    if h.get("type")
        .and_then(|t| t.as_str())
        .is_some_and(|t| !t.eq_ignore_ascii_case("link"))
    {
        return None;
    }
    let v = h.get("value")?;
    let domains = v
        .get("domains")
        .and_then(|d| d.as_array())
        .map_or_default(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        });
    let anon = v
        .get("supportsAnonymousAccess")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let bot = me
        .get("botId")
        .and_then(|b| b.as_str())
        .unwrap_or_default()
        .to_string();
    Some((bot, domains, anon))
}

fn str_at<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or_default()
}

/// Entitlement states Teams counts as installed (`bt`).
pub fn installed_state(state: &str) -> bool {
    matches!(
        state,
        "Installed"
            | "InstalledAndFavorited"
            | "InstalledAndPermanent"
            | "AdminPreInstalled"
            | "installed"
            | "installedAndFavorited"
            | "installedAndPermanent"
            | "adminPreInstalled"
    )
}

/// The app Teams uses for a link: an installed app whose domains match,
/// else an app that may unfurl anonymously (`anonymous_ids` is ECS
/// `anonymousAppBasedLinkApps`). Apps blocked for you (Teams' catalog
/// leaves them out) never match.
pub fn find_app(
    url: &str,
    catalog: &[Value],
    entitlements: &std::collections::HashMap<String, String>,
    anonymous_ids: &[String],
) -> Option<LinkApp> {
    let candidate = |def: &Value| -> Option<(LinkApp, bool)> {
        let (bot, domains, anon) = link_handler(def)?;
        if bot.is_empty() || !domains_match(url, &domains) {
            return None;
        }
        let id = str_at(def, "id").to_string();
        let installed = entitlements
            .get(&id.to_lowercase())
            .is_some_and(|s| installed_state(s));
        let anonymous = anon || anonymous_ids.iter().any(|a| a.eq_ignore_ascii_case(&id));
        Some((
            LinkApp {
                app_id: id,
                name: str_at(def, "name").to_string(),
                icon: super::tabs::https_only(str_at(def, "largeImageUrl")),
                bot_id: bot.strip_prefix("28:").unwrap_or(&bot).to_string(),
                installed,
                privacy_url: str_at(def, "privacyUrl").to_string(),
                terms_url: str_at(def, "termsOfUseUrl").to_string(),
                needs_install: false,
                valid_domains: def
                    .get("validDomains")
                    .and_then(|v| v.as_array())
                    .map_or_default(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    }),
            },
            anonymous,
        ))
    };
    // The first installed match wins (the walk stops there); else Teams'
    // uninstalled match is the first: anonymous ones unfurl, the others
    // are MatchButNotInstalled (the Install permission card).
    let mut first: Option<(LinkApp, bool)> = None;
    for (a, anon) in catalog.iter().filter_map(candidate) {
        if a.installed {
            return Some(a);
        }
        first.get_or_insert((a, anon));
    }
    first.map(|(mut a, anon)| {
        a.needs_install = !anon;
        a
    })
}

/// The invoke's name: installed apps get `queryLink`, others the anonymous
/// one.
pub fn invoke_name(app: &LinkApp) -> &'static str {
    if app.installed {
        "composeExtension/queryLink"
    } else {
        "composeExtension/anonymousQueryLink"
    }
}

/// Teams' queryLink body (as sent on winpc, TEST 168a).
pub fn query_body(
    app: &LinkApp,
    url: &str,
    thread: &str,
    display_name: &str,
    aad_token: &str,
) -> Value {
    json!({
        "name": invoke_name(app),
        "appId": app.app_id,
        "value": { "url": url },
        "imdisplayname": display_name,
        "userAadToken": aad_token,
        "conversation": { "id": thread },
    })
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    super::url_preview::unescape(&out)
}

/// The app's reply as a card (the first attachment), with its preview;
/// None when it gave no usable card (Teams: Hero or Thumbnail previews, or
/// the card's own preview).
pub fn card_from_reply(reply: &Value, app: &LinkApp, url: &str) -> Option<AppCard> {
    let ce = reply.get("composeExtension").unwrap_or(reply);
    let kind = ce.get("type").and_then(|t| t.as_str()).unwrap_or("result");
    if kind == "auth" || kind == "config" {
        return permission_from_reply(ce, kind, app, url);
    }
    if kind != "result" {
        return None;
    }
    let a = ce.get("attachments")?.as_array()?.first()?;
    let content_type = a.get("contentType")?.as_str()?.to_string();
    let content = match a.get("content")? {
        Value::String(s) => serde_json::from_str(s).ok()?,
        v => v.clone(),
    };
    let preview_card = a
        .get("preview")
        .filter(|p| p.is_object())
        .cloned()
        .or_else(|| {
            let t = content_type.to_lowercase();
            (t == "application/vnd.microsoft.card.hero"
                || t == "application/vnd.microsoft.card.thumbnail")
                .then(|| json!({ "contentType": content_type, "content": content }))
        })?;
    let pc = match preview_card.get("content") {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_default(),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    let preview = UrlPreview {
        url: url.to_string(),
        title: strip_tags(str_at(&pc, "title")).trim().to_string(),
        description: strip_tags(str_at(&pc, "text")).trim().to_string(),
        thumbnail: pc
            .pointer("/images/0/url")
            .and_then(|u| u.as_str())
            .unwrap_or_default()
            .to_string(),
        thumbnail_meta: None,
        enabled: false,
    };
    Some(AppCard {
        url: url.to_string(),
        app_id: app.app_id.clone(),
        app_name: app.name.clone(),
        app_icon: app.icon.clone(),
        content_type,
        content: super::messages::bounded_card(content),
        anonymous: !app.installed,
        privacy_url: app.privacy_url.clone(),
        terms_url: app.terms_url.clone(),
        preview: Some(preview),
        collapsed: false,
        permission: String::new(),
        auth_url: String::new(),
        bot_id: app.bot_id.clone(),
        valid_domains: app.valid_domains.clone(),
    })
}

/// An auth / config reply as Teams' permission card: the sign-in or setup
/// address (`suggestedActions.actions[0].value`, kept only within the
/// app's valid domains when Teams knows them) and the pre-auth card
/// (`items[0].card` / the first attachment) shown above the link.
pub fn permission_from_reply(ce: &Value, kind: &str, app: &LinkApp, url: &str) -> Option<AppCard> {
    let auth_url = ce
        .pointer("/suggestedActions/actions/0/value")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if !auth_url.starts_with("https://") && !app.installed {
        // An anonymous app's sign-in has no address (Teams installs first).
    } else if !auth_url.starts_with("https://") {
        return None;
    }
    let pre = ce
        .pointer("/items/0/card")
        .or_else(|| ce.pointer("/attachments/0"))
        .cloned()
        .unwrap_or(Value::Null);
    let (content_type, content) = match (
        pre.get("contentType").and_then(|c| c.as_str()),
        pre.get("content"),
    ) {
        (Some(t), Some(c)) => (
            t.to_string(),
            match c {
                Value::String(s) => serde_json::from_str(s).unwrap_or_default(),
                v => v.clone(),
            },
        ),
        _ => (String::new(), Value::Null),
    };
    Some(AppCard {
        url: url.to_string(),
        app_id: app.app_id.clone(),
        app_name: app.name.clone(),
        app_icon: app.icon.clone(),
        content_type,
        content: super::messages::bounded_card(content),
        anonymous: !app.installed,
        privacy_url: app.privacy_url.clone(),
        terms_url: app.terms_url.clone(),
        preview: None,
        collapsed: false,
        permission: kind.to_string(),
        auth_url,
        bot_id: app.bot_id.clone(),
        valid_domains: app.valid_domains.clone(),
    })
}

/// Teams' Install permission card for an app you haven't installed.
pub fn install_card(app: &LinkApp, url: &str) -> AppCard {
    AppCard {
        url: url.to_string(),
        app_id: app.app_id.clone(),
        app_name: app.name.clone(),
        app_icon: app.icon.clone(),
        anonymous: true,
        privacy_url: app.privacy_url.clone(),
        terms_url: app.terms_url.clone(),
        permission: "install".into(),
        bot_id: app.bot_id.clone(),
        ..Default::default()
    }
}

/// A new card id as Teams sends it.
pub fn new_card_client_id() -> String {
    format!("app-preview-card-ps{}", uuid::Uuid::new_v4().simple())
}

/// The span Teams adds to the message body for the card.
pub fn inline_span(card_client_id: &str) -> String {
    format!(
        "<span class=\"inline-compose-card\" itemid=\"{card_client_id}\" itemscope itemtype=\"http://schema.skype.com/InputExtension\"><span content=\"{card_client_id}\" itemprop=\"cardId\"></span></span>"
    )
}

/// `properties.cards` for the card.
pub fn cards_property(card: &AppCard, card_client_id: &str) -> String {
    json!([{
        "appIcon": card.app_icon,
        "appId": card.app_id,
        "appName": card.app_name,
        "cardClientId": card_client_id,
        "contentType": card.content_type,
        "content": card.content,
    }])
    .to_string()
}

/// Whether a received card is an app link card (Teams' `app-preview-card`
/// ids).
pub fn is_link_card(card_client_id: &str) -> bool {
    card_client_id.starts_with("app-preview-card")
}

/// Whether this account may unfurl anonymously with an app that isn't
/// installed (ECS `enableAnonymousAppBasedLink`, on unless turned off).
fn anonymous_allowed() -> bool {
    super::ecs::setting("extensibility", "enableAnonymousAppBasedLink")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// Teams' commercial default for ECS `anonymousAppBasedLinkApps`
/// (config-prod): Wikipedia Search and `YouTube`.
pub const DEFAULT_ANONYMOUS_APPS: [&str; 2] = [
    "25492237-70ef-4c56-a36e-dd3405edd40e",
    "com.microsoft.teamspace.tab.youtube",
];

fn anonymous_ids() -> Vec<String> {
    super::ecs::setting("extensibility", "anonymousAppBasedLinkApps")
        .and_then(|v| v.as_array().cloned())
        .map_or_else(
            || {
                DEFAULT_ANONYMOUS_APPS
                    .iter()
                    .map(std::string::ToString::to_string)
                    .collect()
            },
            |a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            },
        )
}

/// The app for a link, from the catalog and your apps (None when no app
/// unfurls it).
pub async fn app_for(client: &TeamsClient, url: &str) -> Result<Option<LinkApp>> {
    if super::url_preview::excluded(url) {
        return Ok(None);
    }
    let apps = if let Some(a) = index() {
        a
    } else {
        // Links unfurled at the same time share one build.
        static BUILDING: Scoped<tokio::sync::Mutex<()>> =
            Scoped::new(|| tokio::sync::Mutex::const_new(()));
        let _one = BUILDING.lock().await;
        if index().is_none() {
            build_index(client, INDEX_FILE.get().map(std::path::PathBuf::as_path)).await?;
        }
        index().unwrap_or_default()
    };
    let ents = entitlements(client).await;
    let anon = anonymous_ids();
    let app = find_app(url, &apps, &ents, &anon);
    Ok(app.filter(|a| a.installed || a.needs_install || anonymous_allowed()))
}

/// Forget your apps so the next link asks again (after Show Preview
/// installs one).
pub fn forget_entitlements() {
    // (A fetch in flight is another account's after this: it keeps nothing.)
    ENTITLEMENTS_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    *ENTITLEMENTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// Forget the link-app index, in memory and on disk (signing out or in:
/// the catalog is the account's), so the next link builds it again.
pub fn forget_index() {
    INDEX_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    *INDEX
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    if let Some(f) = INDEX_FILE.get() {
        let _ = std::fs::remove_file(f);
    }
}

/// The catalog's apps that unfurl links, trimmed to what matching needs
/// (Teams keeps its app definitions cached; the whole catalog takes the app
/// minutes to page through, so the index is kept on disk).
static INDEX: Scoped<std::sync::RwLock<Option<std::sync::Arc<Vec<Value>>>>> =
    Scoped::new(|| std::sync::RwLock::new(None));
static INDEX_FILE: Scoped<std::sync::OnceLock<std::path::PathBuf>> =
    Scoped::new(std::sync::OnceLock::new);
static ENTITLEMENTS: Scoped<std::sync::Mutex<Option<std::collections::HashMap<String, String>>>> =
    Scoped::new(|| std::sync::Mutex::new(None));
/// Counts the forgets, so a fetch that began before one doesn't keep its
/// answer after it.
static ENTITLEMENTS_GEN: Scoped<std::sync::atomic::AtomicU64> =
    Scoped::new(|| std::sync::atomic::AtomicU64::new(0));
static INDEX_GEN: Scoped<std::sync::atomic::AtomicU64> =
    Scoped::new(|| std::sync::atomic::AtomicU64::new(0));

fn index() -> Option<std::sync::Arc<Vec<Value>>> {
    INDEX.read().ok()?.clone()
}

/// Your apps, read once a session.
async fn entitlements(client: &TeamsClient) -> std::collections::HashMap<String, String> {
    if let Some(e) = ENTITLEMENTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
    {
        return e;
    }
    let gen_ = ENTITLEMENTS_GEN.load(std::sync::atomic::Ordering::SeqCst);
    let e = match super::app_details::entitlements(client).await {
        Ok(e) => e,
        Err(e) => {
            // Not kept: a failed read would count every app as not installed
            // for the rest of the session.
            tracing::debug!("your apps unavailable: {e:#}");
            return std::collections::HashMap::new();
        }
    };
    let mut kept = ENTITLEMENTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if ENTITLEMENTS_GEN.load(std::sync::atomic::Ordering::SeqCst) != gen_ {
        // Forgotten while the fetch ran: not for the next account.
        return std::collections::HashMap::new();
    }
    *kept = Some(e.clone());
    e
}

/// The link apps of a catalog, each trimmed to its id, name, icon, links
/// and handler.
pub fn index_from(catalog: &[Value]) -> Vec<Value> {
    catalog
        .iter()
        .filter(|d| link_handler(d).is_some())
        .map(|d| {
            let ext = d.get("inputExtensions").or_else(|| d.get("messageExtensions")).and_then(|a| a.as_array()).and_then(|a| a.first()).cloned().unwrap_or_default();
            json!({
                "id": d.get("id"), "name": d.get("name"), "largeImageUrl": d.get("largeImageUrl"),
                "privacyUrl": d.get("privacyUrl"), "termsOfUseUrl": d.get("termsOfUseUrl"),
                "validDomains": d.get("validDomains"),
                "inputExtensions": [{ "botId": ext.get("botId"), "messageHandlers": ext.get("messageHandlers") }],
            })
        })
        .collect()
}

async fn build_index(client: &TeamsClient, file: Option<&std::path::Path>) -> Result<()> {
    // Page by page: the whole catalog isn't kept for this (TASK-0575).
    let gen_ = INDEX_GEN.load(std::sync::atomic::Ordering::SeqCst);
    let mut apps = Vec::new();
    super::app_details::catalog_pages::<Value>(client, |defs| apps.extend(index_from(&defs)))
        .await?;
    if let Some(f) = file.filter(|_| INDEX_GEN.load(std::sync::atomic::Ordering::SeqCst) == gen_) {
        // (Owner-only: the cache folder 0700, the index 0600.)
        if let Some(dir) = f.parent() {
            let _ = crate::private_fs::create_private_dir(dir);
        }
        let _ = crate::private_fs::write_private(f, &serde_json::to_vec(&apps)?);
    }
    tracing::info!("app link index: {} apps", apps.len());
    let mut kept = INDEX
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // (Forgotten while the catalog was read: it isn't the next account's.)
    if INDEX_GEN.load(std::sync::atomic::Ordering::SeqCst) == gen_ {
        *kept = Some(std::sync::Arc::new(apps));
    }
    Ok(())
}

/// Load the link-app index at sign-in: the saved one at once, then a new
/// one from the catalog when it is a day old (or missing).
pub async fn load_index(client: &TeamsClient, cache_dir: &std::path::Path) -> Result<()> {
    let file = cache_dir.join("link-apps-2.json");
    let _ = INDEX_FILE.set(file.clone());
    let saved: Option<Vec<Value>> = std::fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let fresh = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < std::time::Duration::from_hours(24));
    if let Some(apps) = saved {
        tracing::info!("app link index: {} apps saved (fresh {fresh})", apps.len());
        *INDEX
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::sync::Arc::new(apps));
    }
    let _ = entitlements(client).await;
    if !fresh || index().is_none() {
        build_index(client, Some(&file)).await?;
    }
    Ok(())
}

/// Ask the link's app for its card (None when there is no app or it gave
/// no card).
pub async fn unfurl(client: &TeamsClient, url: &str, thread: &str) -> Result<Option<AppCard>> {
    unfurl_with(client, url, thread, None).await
}

/// The invoke's `value.state` for a sign-in result, as Teams' chat-service
/// transport builds it (the worker's botsinvoke body): the window's result
/// is a `BotAuthResult` `{type, value}`; a `JsonAuthResult` goes as its value
/// parsed, a `StringAuthResult` as its text (the whole result when the text
/// is empty). Text that isn't a `BotAuthResult` goes as it is.
pub fn auth_state_value(result: &str) -> Value {
    let r: Value = match serde_json::from_str(result) {
        Ok(v @ Value::Object(_)) if v.get("type").is_some() => v,
        _ => return Value::String(result.to_string()),
    };
    if r["type"] == "JsonAuthResult" {
        return serde_json::from_str(r["value"].as_str().unwrap_or_default())
            .unwrap_or(Value::Null);
    }
    match &r["value"] {
        Value::String(s) if !s.is_empty() => Value::String(s.clone()),
        Value::Null | Value::Bool(false) => r.clone(),
        Value::String(_) => r.clone(),
        v => v.clone(),
    }
}

/// What a sign-in result is, for logs (never its text).
pub fn auth_state_shape(result: &str) -> String {
    let v = auth_state_value(result);
    match &v {
        Value::String(s) => format!("string of {} chars", s.len()),
        Value::Object(o) => format!("object with keys {:?}", o.keys().collect::<Vec<_>>()),
        other => (if other.is_null() { "null" } else { "other" }).to_string(),
    }
}

/// Ask again after signing in: `state` is the sign-in window's result
/// (Teams' `BotAuthResult`, see `auth_state_value`).
pub async fn unfurl_with(
    client: &TeamsClient,
    url: &str,
    thread: &str,
    state: Option<&str>,
) -> Result<Option<AppCard>> {
    // The link goes to an app's bot (a service of its own), like a preview
    // request goes to Microsoft's: the same switch decides.
    if !crate::security::Guard::current()
        .feature_allowed(whinchat_protocol::privacy::feature::LINK_PREVIEWS)
    {
        return Ok(None);
    }
    let Some(app) = app_for(client, url).await? else {
        return Ok(None);
    };
    // An app the organization's policy blocks isn't asked: the link gets
    // the plain URL preview (or none), as with no app.
    if !crate::policy::current().app_allowed(&app.app_id, false) {
        tracing::info!("app link {}: blocked by your organization", app.name);
        return Ok(None);
    }
    if app.needs_install {
        tracing::info!("app link {}: not installed (Show Preview)", app.name);
        return Ok(Some(install_card(&app, url)));
    }
    let token = crate::auth::oauth::access_token_for("https://api.spaces.skype.com/.default")
        .await
        .unwrap_or_default();
    let display = client.display_name().unwrap_or_default();
    let endpoint = format!(
        "{}/v1/agents/28:{}/invoke",
        client.chat_service_url(),
        super::path_segment(&app.bot_id)
    );
    let mut body = query_body(&app, url, thread, &display, &token);
    if let Some(st) = state.filter(|s| !s.is_empty()) {
        tracing::info!(
            "app link {}: asking again with the sign-in result ({})",
            app.name,
            auth_state_shape(st)
        );
        body["value"]["state"] = auth_state_value(st);
    }
    let resp = match client
        .chat_request_with(
            reqwest::Method::POST,
            &endpoint,
            &body,
            &[("content-type", "application/json")],
        )
        .await
    {
        Ok(r) => r,
        Err(e) => {
            // The chat service's own words (BotError and the like); no
            // tokens are in them.
            let why: String = format!("{e:#}").chars().take(600).collect();
            tracing::info!("app link {}: the app didn't answer: {why}", app.name);
            return Err(e.context("The app didn't answer"));
        }
    };
    let text = resp.text_capped().await.unwrap_or_default();
    let reply: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let card = card_from_reply(&reply, &app, url);
    tracing::info!(
        "app link {}: {} card={}",
        app.name,
        invoke_name(&app),
        card.is_some()
    );
    Ok(card)
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    fn wiki() -> Value {
        json!({
            "id": "25492237-70ef-4c56-a36e-dd3405edd40e", "name": "Wikipedia Search",
            "largeImageUrl": "https://res.cdn.office.net/teamsappdata/x/25492237_largeimage.png",
            "privacyUrl": "https://example.com/privacy", "termsOfUseUrl": "https://example.com/terms",
            "messageExtensions": [{ "botId": "25492237-70ef-4c56-a36e-dd3405edd40e",
                "messageHandlers": [{ "type": "link", "value": { "domains": ["*.wikipedia.org"], "supportsAnonymousAccess": true } }] }]
        })
    }

    /// Teams' own form of the match (the regexes `domains_match` used to
    /// compile per domain and URL), kept to check the faster match against.
    fn domains_match_by_regex(url: &str, domains: &[String]) -> bool {
        let Ok(parsed) = url::Url::parse(url) else {
            return false;
        };
        let href = parsed.as_str();
        let usable: Vec<&String> = domains.iter().filter(|d| domain_usable(d)).collect();
        let (paths, hosts): (Vec<&String>, Vec<&String>) =
            usable.into_iter().partition(|d| d.contains('/'));
        for d in hosts {
            let pat: Vec<String> = d
                .split('.')
                .map(|l| regex::escape(l).replace("\\*", "[^/^.]+"))
                .collect();
            if let Ok(re) =
                regex::Regex::new(&format!("(?i)^https://{}((/|\\?).*)?$", pat.join("[.]")))
                && re.is_match(href)
            {
                return true;
            }
        }
        paths
            .iter()
            .any(|d| regex::Regex::new(&d.replace('*', "(.*)")).is_ok_and(|re| re.is_match(url)))
    }

    /// Many wildcards against a long label stay quick (no backtracking
    /// blow-up), with the same answers as Teams' regex.
    #[test]
    fn many_wildcards_match_in_bounded_time() {
        let pattern = "*a*a*a*a*a*a*a*ab.example.com".to_string();
        let url = format!("https://{}.example.com/", "a".repeat(63));
        let start = std::time::Instant::now();
        assert!(!domains_match(&url, std::slice::from_ref(&pattern)));
        // A blow-up takes minutes; the bound is only there to fail it, so it is loose.
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
        let hit = format!("https://{}b.example.com/", "a".repeat(62));
        assert!(domains_match(&hit, std::slice::from_ref(&pattern)));
        assert_eq!(
            domains_match(&hit, std::slice::from_ref(&pattern)),
            domains_match_by_regex(&hit, std::slice::from_ref(&pattern))
        );
        assert!(label_matches(b"*", b"x"));
        assert!(!label_matches(b"*", b""));
        assert!(!label_matches(b"a*", b"a"));
        assert!(label_matches(b"a*b", b"axxb"));
        assert!(!label_matches(b"a*b", b"ax/b"));
    }

    /// The label match gives what Teams' regexes give (review H-11).
    #[test]
    fn domain_match_results_unchanged() {
        let domains = [
            "*.wikipedia.org",
            "wikipedia.org",
            "*.WikiPedia.ORG",
            "a*b.example.com",
            "*-*.example.com",
            "*.*.example.com",
            "www.youtube.com",
            "youtu.be",
            "*.sharepoint.com",
            "contoso.sharepoint.com/sites/*",
            "github.com/*/pull/*",
            "*.com",
            "a.*",
            "example.com:8443",
            "user@example.com",
            "x.y.z.example.co.uk",
            "*",
            "bad[.example.com",
            "bad(/*",
        ];
        let urls = [
            "https://en.wikipedia.org/wiki/Rust_(programming_language",
            "https://EN.Wikipedia.org/wiki/x?y=1",
            "https://wikipedia.org/wiki/x",
            "https://wikipedia.org",
            "http://en.wikipedia.org/wiki/x",
            "https://en.m.wikipedia.org/",
            "https://en.wikipedia.org.evil.com/",
            "https://evil.com/?u=en.wikipedia.org",
            "https://axb.example.com/",
            "https://ab.example.com/",
            "https://a-b.example.com/x",
            "https://a.b.example.com/",
            "https://www.youtube.com/watch?v=1",
            "https://youtu.be/abc",
            "https://contoso.sharepoint.com/sites/team/doc.docx",
            "https://contoso.sharepoint.com:443/x",
            "https://github.com/o/r/pull/1",
            "https://example.com:8443/x",
            "https://user@example.com/x",
            "https://x.y.z.example.co.uk/p",
            "https://xn--bcher-kva.example.com/",
            "https://bücher.example.com/",
            "not a url",
            "https://a.b.com/",
        ];
        for d in domains {
            for u in urls {
                let one = vec![d.to_string()];
                assert_eq!(
                    domains_match(u, &one),
                    domains_match_by_regex(u, &one),
                    "{d} against {u}"
                );
            }
        }
        let all: Vec<String> = domains
            .iter()
            .map(std::string::ToString::to_string)
            .collect();
        for u in urls {
            assert_eq!(
                domains_match(u, &all),
                domains_match_by_regex(u, &all),
                "{u}"
            );
        }
    }

    #[test]
    fn a_path_domain_is_not_a_regex() {
        let d = |v: &str| vec![v.to_string()];
        // Metacharacters match themselves only.
        assert!(!domains_match("https://other.test/a", &d("x.y|/")));
        assert!(!domains_match("https://other.test/a", &d("(.*).test/")));
        assert!(!domains_match("https://other.test/a", &d("x.test/")));
        // Anchored at the host: the pattern in a query or path of another host.
        assert!(!domains_match(
            "https://other.test/?u=a.test/items/1",
            &d("a.test/items/*")
        ));
        assert!(!domains_match(
            "https://xa.test/items/1",
            &d("a.test/items/*")
        ));
        assert!(domains_match(
            "https://A.test/items/1",
            &d("a.test/items/*")
        ));
        assert!(!domains_match(
            "https://a.test/items/1",
            &d("*.test/items/*")
        ));
        assert!(domains_match(
            "https://b.a.test/items/1",
            &d("*.a.test/items/*")
        ));
    }

    #[test]
    fn matches_domains_as_teams() {
        let d = |v: &[&str]| {
            v.iter()
                .map(std::string::ToString::to_string)
                .collect::<Vec<_>>()
        };
        assert!(domains_match(
            "https://en.wikipedia.org/wiki/Rust_(programming_language",
            &d(&["*.wikipedia.org"])
        ));
        assert!(!domains_match(
            "https://wikipedia.org/wiki/x",
            &d(&["*.wikipedia.org"])
        ));
        assert!(!domains_match(
            "http://en.wikipedia.org/wiki/x",
            &d(&["*.wikipedia.org"])
        ));
        assert!(domains_match(
            "https://github.com/rust-lang/cargo",
            &d(&["github.com"])
        ));
        assert!(!domains_match(
            "https://www.github.com/rust-lang/rust",
            &d(&["github.com"])
        ));
        assert!(domains_match(
            "https://contoso.com/items/42?x=1",
            &d(&["contoso.com/items/*"])
        ));
        // Wildcards in the last two labels don't count.
        assert!(!domains_match("https://a.b.com/", &d(&["*.com", "a.*"])));
    }

    #[test]
    fn the_index_keeps_what_matching_needs() {
        let mut catalog_wiki = wiki();
        catalog_wiki["inputExtensions"] = catalog_wiki["messageExtensions"].take();
        catalog_wiki
            .as_object_mut()
            .unwrap()
            .remove("messageExtensions");
        catalog_wiki["longDescription"] = "lots".into();
        let other = json!({ "id": "x", "name": "No links", "inputExtensions": [{ "botId": "b", "commands": [] }] });
        let idx = index_from(&[catalog_wiki, other]);
        assert_eq!(idx.len(), 1);
        assert!(idx[0].get("longDescription").is_none());
        let a = find_app(
            "https://en.wikipedia.org/wiki/Lighthouse",
            &idx,
            &Default::default(),
            &[],
        )
        .unwrap();
        assert_eq!(
            (a.name.as_str(), a.bot_id.as_str()),
            ("Wikipedia Search", "25492237-70ef-4c56-a36e-dd3405edd40e")
        );
    }

    #[test]
    fn picks_installed_then_anonymous_apps() {
        let cat = vec![wiki()];
        let none = std::collections::HashMap::new();
        let a = find_app(
            "https://en.wikipedia.org/wiki/Ferris_wheel",
            &cat,
            &none,
            &[],
        )
        .unwrap();
        assert_eq!((a.name.as_str(), a.installed), ("Wikipedia Search", false));
        assert_eq!(invoke_name(&a), "composeExtension/anonymousQueryLink");
        // Not anonymous and not installed: Teams' Install permission card.
        let mut closed = wiki();
        closed["messageExtensions"][0]["messageHandlers"][0]["value"]["supportsAnonymousAccess"] =
            false.into();
        assert!(
            find_app(
                "https://en.wikipedia.org/wiki/x",
                &[closed.clone()],
                &none,
                &[]
            )
            .unwrap()
            .needs_install
        );
        // ...unless ECS lists it, or it is installed.
        assert!(
            !find_app(
                "https://en.wikipedia.org/wiki/x",
                &[closed.clone()],
                &none,
                &["25492237-70EF-4c56-a36e-dd3405edd40e".into()]
            )
            .unwrap()
            .needs_install
        );
        let ents = std::collections::HashMap::from([(
            "25492237-70ef-4c56-a36e-dd3405edd40e".to_string(),
            "Installed".to_string(),
        )]);
        let i = find_app("https://en.wikipedia.org/wiki/x", &[closed], &ents, &[]).unwrap();
        assert_eq!(invoke_name(&i), "composeExtension/queryLink");
        assert!(find_app("https://www.rust-lang.org/", &cat, &none, &[]).is_none());
    }

    #[test]
    fn reads_the_reply_and_sends_as_teams() {
        // Wikipedia Search's reply and Teams' message for it (TEST 168a).
        let reply = json!({"composeExtension":{"attachments":[{"content":{"title":"<a href=\"https://en.wikipedia.org/wiki/Rust%20%28programming%20language%29\" target=\"_blank\">Rust (programming language)</a>","text":"<span>Rust</span> is a general-purpose <span>programming</span> language","images":[{"alt":"Rust (programming language)","url":"https://us-prod.asyncgw.teams.microsoft.com/urlp/v1/url/content?url=x"}]},"contentType":"application/vnd.microsoft.card.thumbnail","preview":{"content":{"title":"Rust (programming language)","text":"<span>Rust</span> is a general-purpose <span>programming</span> language","images":[{"alt":"Rust (programming language)","url":"https://us-prod.asyncgw.teams.microsoft.com/urlp/v1/url/content?url=x"}]},"contentType":"application/vnd.microsoft.card.thumbnail"}}]}});
        let app = find_app(
            "https://en.wikipedia.org/wiki/Rust_(programming_language",
            &[wiki()],
            &Default::default(),
            &[],
        )
        .unwrap();
        let url = "https://en.wikipedia.org/wiki/Rust_(programming_language";
        let c = card_from_reply(&reply, &app, url).unwrap();
        assert_eq!(c.content_type, "application/vnd.microsoft.card.thumbnail");
        assert!(c.anonymous);
        let p = c.preview.clone().unwrap();
        assert_eq!(
            (p.title.as_str(), p.description.as_str()),
            (
                "Rust (programming language)",
                "Rust is a general-purpose programming language"
            )
        );
        assert_eq!(
            p.thumbnail,
            "https://us-prod.asyncgw.teams.microsoft.com/urlp/v1/url/content?url=x"
        );
        let id = new_card_client_id();
        assert!(
            id.starts_with("app-preview-card-ps") && id.len() == "app-preview-card-ps".len() + 32
        );
        assert!(is_link_card(&id));
        let cards: Value = serde_json::from_str(&cards_property(&c, &id)).unwrap();
        assert_eq!(cards[0]["appName"], "Wikipedia Search");
        assert_eq!(cards[0]["cardClientId"], id.as_str());
        assert_eq!(
            cards[0]["content"]["images"][0]["alt"],
            "Rust (programming language)"
        );
        assert!(
            inline_span(&id)
                .starts_with("<span class=\"inline-compose-card\" itemid=\"app-preview-card-ps")
        );
        let b = query_body(&app, url, "19:t@thread.v2", "OST Test 1", "tok");
        assert_eq!(
            b,
            json!({"name":"composeExtension/anonymousQueryLink","appId":"25492237-70ef-4c56-a36e-dd3405edd40e","value":{"url":url},"imdisplayname":"OST Test 1","userAadToken":"tok","conversation":{"id":"19:t@thread.v2"}})
        );
        // Auth or config replies give Teams' permission card: an anonymous
        // app's sign-in has no address (Show Preview installs first); an
        // installed app's needs one; its pre-auth card goes above the link.
        let anon = card_from_reply(
            &json!({"composeExtension":{"type":"auth","suggestedActions":{"actions":[]}}}),
            &app,
            url,
        )
        .unwrap();
        assert_eq!(
            (anon.permission.as_str(), anon.auth_url.as_str()),
            ("auth", "")
        );
        let installed = LinkApp {
            installed: true,
            ..app.clone()
        };
        assert!(
            card_from_reply(
                &json!({"composeExtension":{"type":"auth","suggestedActions":{"actions":[]}}}),
                &installed,
                url
            )
            .is_none()
        );
        let signin = card_from_reply(&json!({"composeExtension":{"type":"auth","suggestedActions":{"actions":[{"type":"openUrl","value":"https://token.botframework.com/x"}]},
            "items":[{"card":{"contentType":"application/vnd.microsoft.card.thumbnail","content":{"title":"Repo"}}}]}}), &installed, url).unwrap();
        assert_eq!(
            (signin.auth_url.as_str(), signin.content["title"].as_str()),
            ("https://token.botframework.com/x", Some("Repo"))
        );
        assert_eq!(install_card(&app, url).permission, "install");
    }

    #[test]
    fn sends_the_sign_in_result_as_teams() {
        // Teams' transport: JsonAuthResult parsed, StringAuthResult as its
        // text even when the text looks like JSON, an empty one whole.
        assert_eq!(
            auth_state_value(r#"{"type":"JsonAuthResult","value":"{\"code\":\"1\"}"}"#),
            json!({"code":"1"})
        );
        assert_eq!(
            auth_state_value(r#"{"type":"StringAuthResult","value":"{\"code\":\"1\"}"}"#),
            json!("{\"code\":\"1\"}")
        );
        assert_eq!(
            auth_state_value(r#"{"type":"StringAuthResult","value":"123456"}"#),
            json!("123456")
        );
        assert_eq!(
            auth_state_value(r#"{"type":"StringAuthResult","value":""}"#),
            json!({"type":"StringAuthResult","value":""})
        );
        assert_eq!(auth_state_value("123456"), json!("123456"));
        assert_eq!(
            auth_state_shape(r#"{"type":"StringAuthResult","value":"123456"}"#),
            "string of 6 chars"
        );
    }
}

#[cfg(test)]
#[path = "link_unfurl_net_tests.rs"]
mod net_tests;
