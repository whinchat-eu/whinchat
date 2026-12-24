// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! A channel's tabs as Teams desktop has them (docs/spec/channel-tabs.md):
//! the middle tier's pinned tabs (as Teams reads them, which includes the
//! channel Page), each tab's kind, its menu (order, visibility and
//! disabled states as Teams computes them), Teams' order algorithm for
//! moves, and rename / remove / copy link through the same services.

use crate::instance::Scoped;
use crate::net::Capped as _;
use std::collections::HashMap;
use std::sync::Mutex;

use anyhow::{Context, Result, bail};
use serde::Serialize;

use super::client::TeamsClient;

/// Files (Shared): a predefined `StaticExtensionTab`.
pub const FILES_APP: &str = "3ed5b337-c2c9-4d5d-b7b4-84ff09a8fc1c";
/// Channel Pages (Loop).
pub const PAGES_APP: &str = "5ae80e49-7ada-461a-a6bd-c5df2e0cdb06";
/// Website tabs.
pub const WEB_APP: &str = "com.microsoft.teamspace.tab.web";

/// The kinds of tab whose menus differ (Teams' `__typename`s).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Kind {
    /// Posts: no menu.
    Posts,
    /// Files (Shared): predefined static app tab.
    StaticExtension,
    /// A real channel Page.
    ChannelPage,
    Website,
    /// An app tab (the current Notes app is one).
    Extension,
    /// A legacy `OneNote` tab (settings with a section URL).
    OneNote,
}

/// One entry of a tab's menu.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MenuItem {
    /// Teams' key: popOut, expandTab, reloadTab, goToWebsite, copyLink,
    /// renameTab, updateTab, devicePermissions, aboutTab, moveLeft,
    /// moveRight, removeTab, or divider.
    pub key: &'static str,
    /// In the app language.
    pub label: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tab {
    /// The pinned tab id (`tab::<guid>`), or the app id for Files.
    pub id: String,
    pub name: String,
    pub app_id: String,
    pub kind: Kind,
    pub entity_id: String,
    /// Where the tab's content lives, placeholders filled (for native
    /// views to identify it; never loaded as a page).
    pub content_url: String,
    /// The tab's content address as stored, placeholders kept (Teams'
    /// app host fills them from the app's context).
    pub content_template: String,
    /// What Open in browser opens (https only; empty when none).
    pub website_url: String,
    pub order: f64,
    pub draggable: bool,
    /// Teams opens website tabs in the browser (enableDeprecateWebsiteTab,
    /// on in Teams): clicking one opens `website_url` and never selects it.
    pub opens_in_browser: bool,
    /// The chevron menu of the selected tab.
    pub menu: Vec<MenuItem>,
    /// The right-click menu.
    pub context_menu: Vec<MenuItem>,
    /// Teams gives app and website tabs a conversation of their own
    /// (canHaveTabConversation): Show / Hide tab conversation.
    pub can_converse: bool,
    /// That conversation's root post (the tab's replyChainId, the middle
    /// tier's messageId); empty until someone starts it.
    pub conversation: String,
    /// The app's icon (its definition's largeImageUrl).
    pub icon: String,
    /// Its app's configuration page (galleryTabs[0].configurationUrl,
    /// placeholders kept), when the tab offers Settings.
    pub config_url: String,
    /// A Page tab's maker (settings.creatorUserMri) until its page exists:
    /// Teams hides someone else's link-less Page tab and makes the page in
    /// yours.
    pub creator: String,
    /// Teams' stand-in Page tab (isLieChannelPageTab): a channel with no
    /// Page tab of its own shows "Page" after Shared until someone opens
    /// it, which makes the page and a real tab with this id.
    pub lie: bool,
    /// Its app has a meeting side panel in this conversation's scope
    /// ([`AppFlags::side_panel_in`]): a meeting's tab the call window can
    /// open (`PlatformTabSection`).
    pub meeting_side_panel: bool,
}

/// What a tab's URLs may be told about where they are, as Teams fills
/// their `{placeholders}`.
#[derive(Debug, Clone, Default)]
pub struct TabContext {
    pub tenant: String,
    pub upn: String,
    pub team: String,
    pub channel: String,
    pub channel_name: String,
}

/// Fill a URL's `{name}` placeholders as Teams does (URL-encoded); unknown
/// ones become empty.
pub(crate) fn fill(url: &str, ctx: &TabContext, entity_id: &str) -> String {
    let enc = |v: &str| url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
    let mut out = String::new();
    let mut rest = url;
    while let Some(i) = rest.find('{') {
        let Some(j) = rest[i..].find('}') else { break };
        out.push_str(&rest[..i]);
        let value = match &rest[i + 1..i + j] {
            "locale" => "en-us",
            "tid" | "tenantId" => &ctx.tenant,
            "upn" | "userPrincipalName" | "loginHint" => &ctx.upn,
            "groupId" | "teamId" => &ctx.team,
            "channelId" => &ctx.channel,
            "channelName" => &ctx.channel_name,
            "entityId" => entity_id,
            "theme" => "default",
            _ => "",
        };
        out.push_str(&enc(value));
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    out
}

/// A stored address with its placeholders, kept only if it's an https
/// link (else empty).
pub fn https_template(url: &str) -> String {
    if url.starts_with("https://") && !url.contains(['<', '>', '"', '\'', ' ']) {
        url.to_string()
    } else {
        String::new()
    }
}

/// A URL kept only if it's an https link (else empty).
pub fn https_url(url: &str) -> String {
    https_only(url)
}

pub(crate) fn https_only(url: &str) -> String {
    if !url.contains('{') && reqwest::Url::parse(url).is_ok_and(|u| u.scheme() == "https") {
        url.to_string()
    } else {
        String::new()
    }
}

/// A tab's kind, from its app (Teams' app id → tab kind table).
pub(crate) fn kind_of(app_id: &str, id: &str) -> Kind {
    match app_id {
        FILES_APP if id == FILES_APP => Kind::StaticExtension,
        PAGES_APP => Kind::ChannelPage,
        WEB_APP => Kind::Website,
        "com.microsoft.teamspace.tab.notes" => Kind::OneNote,
        _ => Kind::Extension,
    }
}

/// What a tab's menu needs from its app's definition.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AppFlags {
    /// The app declares device permissions (App permissions).
    pub device_permissions: bool,
    /// Its configurable tab can be set up again (`galleryTabs[0].
    /// canUpdateConfiguration`, Teams' tabPermission.canUpdateConfig):
    /// Settings.
    pub can_update_config: bool,
    /// It has a meeting side panel in a group chat (a meeting chat), and in
    /// a team (a channel meeting): a tab in that scope whose context
    /// includes meetingSidePanel, or whose meetingSurfaces include
    /// sidePanel ([`super::store_content::meeting_side_panel`]).
    pub side_panel_chat: bool,
    pub side_panel_team: bool,
}

impl AppFlags {
    /// Its meeting side panel in a channel meeting (`team`) or a meeting
    /// chat.
    pub fn side_panel_in(&self, team: bool) -> bool {
        if team {
            self.side_panel_team
        } else {
            self.side_panel_chat
        }
    }
}

/// A tab's menus, as Teams builds them (`We` plus its `c` / `m` filters,
/// channel entry point, desktop host). `can_update` is the channel's
/// isAllowedToUpdateTabs; `app` what the tab's app declares;
/// `can_left` / `can_right` whether it can move.
pub fn menus(
    kind: Kind,
    can_update: bool,
    app: AppFlags,
    can_left: bool,
    can_right: bool,
) -> (Vec<MenuItem>, Vec<MenuItem>) {
    use Kind::*;
    if kind == Posts {
        return (Vec::new(), Vec::new());
    }
    use crate::i18n::tr_id;
    let item = |key, label| MenuItem {
        key,
        label,
        enabled: true,
    };
    let divider = || MenuItem {
        key: "divider",
        label: String::new(),
        enabled: true,
    };
    // Per item: the tab kinds that keep it (module 542104).
    let reload_expand = matches!(kind, StaticExtension | Extension | Website | OneNote);
    let popout = matches!(kind, Extension | ChannelPage);
    let copy_link = matches!(kind, Extension | Website | OneNote | ChannelPage);
    let rename = can_update && matches!(kind, Website | Extension | ChannelPage);
    let remove = can_update && matches!(kind, Website | Extension | OneNote | ChannelPage);
    let about = matches!(kind, Extension | Website | OneNote);
    // Open in browser needs a website URL and `!n4`: a website tab, which
    // Teams opens in the browser anyway (enableDeprecateWebsiteTab), has
    // none (seen on winpc 2026-11-16: Copy link, Rename, About, Move, Remove).
    let website = matches!(kind, Extension | OneNote);
    let perms = app.device_permissions && matches!(kind, Extension | StaticExtension);
    // Settings (Update, module 189744 `eb`): an app tab whose app lets its
    // configuration be updated; a website tab never (enableDeprecateWebsiteTab).
    let settings = can_update && kind == Extension && app.can_update_config;
    let mut all: Vec<(MenuItem, bool)> = Vec::new();
    let mut push = |m: MenuItem, submenu_only: bool, keep: bool| {
        if keep {
            all.push((m, submenu_only));
        }
    };
    push(
        item(
            "popOut",
            tr_id("Open tab in new window", "extensibility:kb8ixr8m0"),
        ),
        false,
        popout,
    );
    push(
        item("expandTab", tr_id("Expand tab", "extensibility:k9oizye16")),
        true,
        reload_expand,
    );
    push(
        item("reloadTab", tr_id("Reload tab", "extensibility:k1eoad9j9")),
        true,
        reload_expand,
    );
    push(
        item(
            "goToWebsite",
            tr_id("Open in browser", "extensibility:k9hj5pgm9"),
        ),
        false,
        website,
    );
    push(
        item(
            "copyLink",
            tr_id("Copy link to tab", "extensibility:k6hbp3jub"),
        ),
        false,
        copy_link,
    );
    // The divider before Rename shows with Rename (ConfigDivider).
    push(divider(), false, rename);
    push(
        item("renameTab", tr_id("Rename", "extensibility:k52ozwndw")),
        false,
        rename,
    );
    push(
        item("updateTab", tr_id("Settings", "extensibility:k5getf51n")),
        false,
        settings,
    );
    push(
        item(
            "devicePermissions",
            tr_id("App permissions", "extensibility:k3bpq3z6e"),
        ),
        false,
        perms,
    );
    push(
        item(
            "aboutTab",
            tr_id("About this tab", "extensibility:k9tl9vpwx"),
        ),
        false,
        about,
    );
    push(
        MenuItem {
            key: "moveLeft",
            label: tr_id("Move left", "framework:k2nw9flpz"),
            enabled: can_left,
        },
        false,
        true,
    );
    push(
        MenuItem {
            key: "moveRight",
            label: tr_id("Move right", "framework:k4ow0360"),
            enabled: can_right,
        },
        false,
        true,
    );
    push(divider(), false, remove);
    push(
        item("removeTab", tr_id("Remove", "extensibility:k5w6otyxa")),
        false,
        remove,
    );
    let menu = all.iter().map(|(m, _)| m.clone()).collect();
    let context = all
        .iter()
        .filter(|(_, s)| !s)
        .map(|(m, _)| m.clone())
        .collect();
    (menu, context)
}

/// Teams' tab order constants (worker module 61009).
pub(crate) const WALL: f64 = 100_000.0;
pub(crate) const GAP: f64 = 10_000.0;
const MIN_GAP: f64 = 50.0;

fn mid(mut a: f64, b: f64) -> f64 {
    if a < WALL && b > WALL {
        a = WALL;
    }
    let c = f64::midpoint(a, b);
    let f = c.floor();
    if f > a { f } else { c }
}

/// The order Teams gives tab `i` of `orders` (the list after the move,
/// the moved tab at `i`; worker module 80574).
pub fn new_order(i: usize, orders: &[f64]) -> f64 {
    let n = orders.len();
    if i == 0 && n == 1 {
        WALL + GAP
    } else if i == 0 {
        let r = orders[1];
        if r > WALL {
            mid(WALL, r)
        } else {
            mid(0.0, r).max(r - MIN_GAP)
        }
    } else if i == n - 1 {
        orders[i - 1].max(WALL) + GAP
    } else {
        mid(orders[i - 1], orders[i + 1])
    }
}

/// djb2 as Teams computes it (module 428148: JS int32 shifts, uint32 result).
fn djb2(s: &str) -> u32 {
    let mut u: f64 = 5381.0;
    for c in s.encode_utf16() {
        let shifted = f64::from((u as i64 as i32) << 5);
        u = shifted + u + f64::from(c);
    }
    (u as i64) as u32
}

/// Copy link to tab, as Teams builds it (module 137308): the link, and the
/// HTML that carries the tab's name.
pub fn copy_link(tab: &Tab, channel_id: &str, group_id: &str, tenant_id: &str) -> (String, String) {
    let _ = group_id;
    copy_link_in(tab, channel_id, false, tenant_id)
}

/// Copy link to tab in a channel or (`chat`) a chat: Teams' chat links are
/// `/l/chat/{conversation}/{tab}` with the context
/// `{"chatId":…,"contextType":"chat"}` (module 407834).
pub fn copy_link_in(tab: &Tab, channel_id: &str, chat: bool, tenant_id: &str) -> (String, String) {
    let enc = encode_uri_component;
    let kind = if chat { "chat" } else { "channel" };
    let path = if tab.entity_id.is_empty() {
        format!("{kind}/{}/{}", enc(channel_id), enc(&tab.id))
    } else {
        let key = format!("{}:{}", tab.app_id, tab.entity_id.replace('+', " "));
        format!("entity/{}/_djb2_msteams_prefix_{}", tab.app_id, djb2(&key))
    };
    // JSON.stringify({subEntityId: undefined, channelId}) drops the
    // undefined key.
    let context = if chat {
        format!(
            "{{\"chatId\":{},\"contextType\":\"chat\"}}",
            serde_json::Value::from(channel_id)
        )
    } else {
        format!("{{\"channelId\":{}}}", serde_json::Value::from(channel_id))
    };
    // Teams' links carry the context and tenant only (read from its
    // clipboard on winpc, 2026-11-09, for the Notes and Page tabs).
    let mut query = vec![format!("context={}", enc(&context))];
    if !tenant_id.is_empty() {
        query.push(format!("tenantId={tenant_id}"));
    }
    let link = format!("https://teams.microsoft.com/l/{path}?{}", query.join("&"));
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#39;")
    };
    let html = format!(
        "<div itemprop=\"teams-copy-link\"><a href=\"{}\" title=\"{}\" data-origin-known=\"true\">{}</a></div>",
        esc(&link),
        esc(&link),
        esc(&tab.name)
    );
    (link, html)
}

/// JavaScript's encodeURIComponent (leaves `A-Z a-z 0-9 - _ . ! ~ * ' ( )`),
/// for query values and deep links; the shared [`super::path_segment`].
pub fn encode_uri_component(s: &str) -> String {
    super::path_segment(s)
}

/// A channel thread id, checked before it reaches a URL path.
fn check_channel(channel_id: &str) -> Result<()> {
    let ok = channel_id.starts_with("19:")
        && channel_id.len() < 200
        && channel_id[3..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@=".contains(&b));
    if ok { Ok(()) } else { bail!("Not a channel") }
}

/// A pinned tab id (`tab::<guid>`), checked.
pub(crate) fn check_tab(id: &str) -> Result<()> {
    let guid = id.strip_prefix("tab::").unwrap_or("");
    if uuid::Uuid::parse_str(guid).is_ok() {
        Ok(())
    } else {
        bail!("Not a tab")
    }
}

pub async fn middle_tier(client: &TeamsClient) -> Result<(String, String)> {
    let base = client
        .middle_tier_url()
        .context("No Teams middle-tier endpoint")?;
    let token = super::directory::middle_tier_token().await?;
    Ok((base, token))
}

/// The middle tier's pinned tabs of a channel (Teams' `GetPinnedTabs`).
async fn pinned(client: &TeamsClient, channel_id: &str) -> Result<Vec<serde_json::Value>> {
    check_channel(channel_id)?;
    let (base, token) = middle_tier(client).await?;
    let v: serde_json::Value = client
        .http()
        .get(format!(
            "{base}/v1.0/channels/{}/tabs",
            super::path_segment(channel_id)
        ))
        .bearer_auth(&token)
        .send()
        .await?
        .error_for_status()?
        .json_capped()
        .await?;
    let mut tabs = v
        .get("value")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    tabs.sort_by(|a, b| order_of(a).total_cmp(&order_of(b)));
    Ok(tabs)
}

fn order_of(t: &serde_json::Value) -> f64 {
    t.get("order")
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(f64::MAX)
}

fn str_at(t: &serde_json::Value, p: &str) -> String {
    t.pointer(p)
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_string()
}

type Facts = (AppFlags, String, String);
static APP_FACTS: Scoped<Mutex<Option<HashMap<String, Facts>>>> = Scoped::new(|| Mutex::new(None));

/// Forget the app definitions read (signing out or in).
pub(crate) fn forget_app_facts() {
    if let Ok(mut c) = APP_FACTS.lock() {
        *c = None;
    }
}

/// What a tab needs from its app's definition: its menu flags and its
/// icon (largeImageUrl, https only). Cached.
pub(crate) async fn app_facts(client: &TeamsClient, app_id: &str) -> (AppFlags, String, String) {
    if let Some(v) = APP_FACTS
        .lock()
        .ok()
        .and_then(|c| c.as_ref()?.get(app_id).cloned())
    {
        return v;
    }
    let Ok((base, token)) = middle_tier(client).await else {
        return (AppFlags::default(), String::new(), String::new());
    };
    let enc: String = url::form_urlencoded::byte_serialize(app_id.as_bytes()).collect();
    let v = async {
        let d: serde_json::Value = client
            .http()
            .get(format!("{base}/beta/users/apps/definitions/{enc}"))
            .bearer_auth(&token)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json_capped()
            .await
            .ok()?;
        Some((
            app_flags(&d),
            https_only(
                d.get("largeImageUrl")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default(),
            ),
            https_template(
                d.pointer("/galleryTabs/0/configurationUrl")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default(),
            ),
        ))
    }
    .await;
    // Failures aren't cached (the next load asks again).
    let Some(v) = v else {
        return (AppFlags::default(), String::new(), String::new());
    };
    if let Ok(mut c) = APP_FACTS.lock() {
        c.get_or_insert_with(HashMap::new)
            .insert(app_id.to_string(), v.clone());
    }
    v
}

/// A tab menu's flags from an app definition.
pub fn app_flags(d: &serde_json::Value) -> AppFlags {
    AppFlags {
        device_permissions: d
            .get("devicePermissions")
            .and_then(|p| p.as_array())
            .is_some_and(|p| !p.is_empty()),
        can_update_config: d
            .pointer("/galleryTabs/0/canUpdateConfiguration")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        side_panel_chat: super::store_content::meeting_side_panel(d, "groupchat"),
        side_panel_team: super::store_content::meeting_side_panel(d, "team"),
    }
}

/// What About this tab shows (Teams' About dialog: the app's name, icon,
/// description, developer, and privacy / terms links), from the middle
/// tier's app definition.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AppAbout {
    pub name: String,
    pub icon: String,
    pub description: String,
    pub developer: String,
    pub developer_url: String,
    pub privacy_url: String,
    pub terms_url: String,
    /// Not full trust: Teams lists the identity information it gets.
    pub needs_identity: bool,
}

/// An app's description as Teams shows it (module 160381: markdown-it's
/// "zero" profile with link, emphasis, list, newline and escape, each line
/// its own block), as the UI toolkit rich text: runs of text lines joined by line
/// breaks, "- " / "* " / "+ " lines as a list, `[text](https://…)` links and
/// `*` / `**` emphasis; everything else escaped.
pub fn description_html(md: &str) -> String {
    fn esc(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }
    /// Where the link text that `s` opens ends (its matching `]`; brackets
    /// inside nest, escaped ones don't count), as markdown-it reads it.
    fn label_end(s: &str) -> Option<usize> {
        let (mut depth, mut escaped) = (0usize, false);
        for (i, c) in s.char_indices().skip(1) {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '[' => depth += 1,
                ']' if depth == 0 => return Some(i),
                ']' => depth -= 1,
                _ => {}
            }
        }
        None
    }
    fn inline(s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while !rest.is_empty() {
            if let Some(stripped) = rest.strip_prefix('\\')
                && let Some(c) = stripped.chars().next().filter(char::is_ascii_punctuation)
            {
                out.push_str(&esc(&c.to_string()));
                rest = &stripped[c.len_utf8()..];
                continue;
            }
            if rest.starts_with('[')
                && let Some(close) = label_end(rest)
                && rest[close..].starts_with("](")
                && let Some(end) = rest[close + 2..].find(')')
                && rest[close + 2..].starts_with("https://")
            {
                let text = &rest[1..close];
                let url = &rest[close + 2..close + 2 + end];
                out.push_str(&format!("<a href=\"{}\">{}</a>", esc(url), esc(text)));
                rest = &rest[close + 3 + end..];
                continue;
            }
            let emphasis = [("**", "b"), ("*", "i")]
                .into_iter()
                .find_map(|(mark, tag)| {
                    let body = rest.strip_prefix(mark)?;
                    let end = body.find(mark).filter(|&e| e > 0)?;
                    Some((
                        format!("<{tag}>{}</{tag}>", esc(&body[..end])),
                        &body[end + mark.len()..],
                    ))
                });
            if let Some((html, after)) = emphasis {
                out.push_str(&html);
                rest = after;
                continue;
            }
            let c = rest.chars().next().unwrap_or_default();
            out.push_str(&esc(&c.to_string()));
            rest = &rest[c.len_utf8()..];
        }
        out
    }
    let mut html = String::new();
    let mut text: Vec<String> = Vec::new();
    let mut items: Vec<String> = Vec::new();
    let flush_text = |html: &mut String, text: &mut Vec<String>| {
        if !text.is_empty() {
            html.push_str(&format!("<p>{}</p>", text.join("<br/>")));
            text.clear();
        }
    };
    let flush_items = |html: &mut String, items: &mut Vec<String>| {
        if !items.is_empty() {
            html.push_str("<ul>");
            for i in items.drain(..) {
                html.push_str(&format!("<li>{i}</li>"));
            }
            html.push_str("</ul>");
        }
    };
    for line in md.lines() {
        let l = line.trim();
        if l.is_empty() {
            flush_text(&mut html, &mut text);
            flush_items(&mut html, &mut items);
        } else if let Some(item) = ["- ", "* ", "+ "].iter().find_map(|m| l.strip_prefix(m)) {
            flush_text(&mut html, &mut text);
            items.push(inline(item));
        } else {
            flush_items(&mut html, &mut items);
            text.push(inline(l));
        }
    }
    flush_text(&mut html, &mut text);
    flush_items(&mut html, &mut items);
    html
}

pub fn about_from(d: &serde_json::Value) -> AppAbout {
    let s = |k: &str| https_only(d.get(k).and_then(|v| v.as_str()).unwrap_or_default());
    let t = |k: &str| {
        d.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    AppAbout {
        name: t("name"),
        icon: s("largeImageUrl"),
        description: description_html(&t("longDescription")),
        developer: t("developerName"),
        developer_url: s("developerUrl"),
        privacy_url: s("privacyUrl"),
        terms_url: s("termsOfUseUrl"),
        needs_identity: !d
            .get("isFullTrust")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    }
}

/// An app's definition from the middle tier (Teams' `GetAppDefinition`).
pub async fn app_about(client: &TeamsClient, app_id: &str) -> Result<AppAbout> {
    let (base, token) = middle_tier(client).await?;
    let enc: String = url::form_urlencoded::byte_serialize(app_id.as_bytes()).collect();
    let d: serde_json::Value = client
        .http()
        .get(format!("{base}/beta/users/apps/definitions/{enc}"))
        .bearer_auth(&token)
        .send()
        .await?
        .error_for_status()?
        .json_capped()
        .await?;
    Ok(about_from(&d))
}

/// Whether the signed-in user may change the channel's tabs (Teams'
/// isAllowedToUpdateTabs for a standard channel: owners yes, guests no,
/// members per the team's "create, update and remove tabs" setting; never
/// in an archived team).
async fn can_update_tabs(client: &TeamsClient, team_id: &str) -> bool {
    let team: Option<serde_json::Value> = async {
        client
            .graph_get(&format!(
                "/teams/{team_id}?$select=isArchived,memberSettings"
            ))
            .await
            .ok()?
            .json_capped()
            .await
            .ok()
    }
    .await;
    let Some(team) = team else { return false };
    if team
        .get("isArchived")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return false;
    }
    let me = client.object_id().unwrap_or_default();
    let owner = async {
        let v: serde_json::Value = client
            .graph_get(&format!("/groups/{team_id}/owners?$select=id&$top=999"))
            .await
            .ok()?
            .json_capped()
            .await
            .ok()?;
        Some(
            v.get("value")?
                .as_array()?
                .iter()
                .any(|o| o.get("id").and_then(|i| i.as_str()) == Some(me.as_str())),
        )
    }
    .await
    .unwrap_or(false);
    owner
        || team
            .pointer("/memberSettings/allowCreateUpdateRemoveTabs")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
}

/// The tabs of a channel in Teams' order: Posts, then the pinned tabs
/// (Files as Shared first), with their menus.
pub async fn channel_tabs(
    client: &TeamsClient,
    team_id: &str,
    channel_id: &str,
    channel_name: &str,
) -> Result<Vec<Tab>> {
    if uuid::Uuid::parse_str(team_id).is_err() {
        bail!("Not a team");
    }
    let pinned = pinned(client, channel_id).await?;
    let can_update = can_update_tabs(client, team_id).await;
    let ctx = TabContext {
        tenant: client.tenant_id().unwrap_or_default(),
        upn: client.user_principal_name().unwrap_or_default(),
        team: team_id.to_string(),
        channel: channel_id.to_string(),
        channel_name: channel_name.to_string(),
    };
    let mut perms = HashMap::new();
    let mut icons = HashMap::new();
    for t in &pinned {
        let app = str_at(t, "/appId");
        if let std::collections::hash_map::Entry::Vacant(e) = perms.entry(app.clone()) {
            let (p, icon, config) = app_facts(client, e.key()).await;
            e.insert(p);
            icons.insert(app, (icon, config));
        }
    }
    let mut tabs = tabs_from(&pinned, &ctx, can_update, &perms);
    // The channel's own tab properties, read once when needed: a Page tab
    // whose page isn't made yet has its maker only there
    // (settings.creatorUserMri, which the middle tier's list leaves out),
    // and whether the stand-in Page is hidden is a property too.
    let mut props: Option<serde_json::Value> = None;
    if tabs
        .iter()
        .any(|t| t.kind == Kind::ChannelPage && t.content_url.is_empty() && t.creator.is_empty())
    {
        props = super::tab_add::thread_properties(client, channel_id)
            .await
            .ok();
    }
    if let Some(props) = &props {
        let bare = |s: &str| s.trim_start_matches("tab::").to_ascii_lowercase();
        let made: HashMap<String, String> = super::tab_add::property_tabs(props)
            .iter()
            .filter(|p| str_at(p, "/settings/componentUrl").is_empty())
            .map(|p| {
                (
                    bare(&str_at(p, "/id")),
                    str_at(p, "/settings/creatorUserMri"),
                )
            })
            .collect();
        for t in tabs.iter_mut().filter(|t| {
            t.kind == Kind::ChannelPage && t.content_url.is_empty() && t.creator.is_empty()
        }) {
            if let Some(c) = made.get(&bare(&t.id)) {
                t.creator = c.clone();
            }
        }
    }
    let me = client.self_mri().unwrap_or_default();
    let leaves_page = tabs
        .iter()
        .all(|t| t.kind != Kind::ChannelPage || hidden_page(t, &me));
    if leaves_page && props.is_none() {
        // A failed read shows the stand-in, as Teams' does (no properties,
        // nothing hidden).
        props = super::tab_add::thread_properties(client, channel_id)
            .await
            .ok();
    }
    let hidden = props.as_ref().is_some_and(page_tab_hidden);
    let mut tabs = settle_pages(tabs, &me, hidden, channel_id);
    fill_menus(&mut tabs, can_update, &perms);
    for t in &mut tabs {
        let (icon, config) = icons.get(&t.app_id).cloned().unwrap_or_default();
        t.icon = icon;
        if t.menu.iter().any(|m| m.key == "updateTab") {
            t.config_url = config;
        }
    }
    Ok(tabs)
}

fn tabs_from(
    pinned: &[serde_json::Value],
    ctx: &TabContext,
    can_update: bool,
    perms: &HashMap<String, AppFlags>,
) -> Vec<Tab> {
    let mut tabs = vec![Tab {
        id: "com.microsoft.channeltabs.posts".into(),
        name: "Posts".into(),
        app_id: "com.microsoft.channeltabs.posts".into(),
        kind: Kind::Posts,
        entity_id: String::new(),
        content_url: String::new(),
        content_template: String::new(),
        website_url: String::new(),
        order: 1.0,
        draggable: false,
        opens_in_browser: false,
        menu: Vec::new(),
        context_menu: Vec::new(),
        can_converse: false,
        conversation: String::new(),
        icon: String::new(),
        config_url: String::new(),
        creator: String::new(),
        lie: false,
        meeting_side_panel: false,
    }];
    for t in pinned {
        let id = str_at(t, "/id");
        let app_id = str_at(t, "/appId");
        let kind = kind_of(&app_id, &id);
        let entity_id = str_at(t, "/configuration/entityId");
        let files = kind == Kind::StaticExtension;
        tabs.push(Tab {
            name: if files {
                "Shared".into()
            } else {
                super::tab_add::display_name(&str_at(t, "/name"))
            },
            content_url: fill(&str_at(t, "/configuration/contentUrl"), ctx, &entity_id),
            content_template: https_template(&str_at(t, "/configuration/contentUrl")),
            website_url: https_only(&fill(
                &str_at(t, "/configuration/websiteUrl"),
                ctx,
                &entity_id,
            )),
            order: if files { 2.0 } else { order_of(t) },
            draggable: !files,
            opens_in_browser: kind == Kind::Website,
            menu: Vec::new(),
            context_menu: Vec::new(),
            can_converse: matches!(kind, Kind::Extension | Kind::Website | Kind::OneNote)
                && id.starts_with("tab:"),
            conversation: Some(str_at(t, "/messageId"))
                .filter(|m| !m.is_empty() && m != "0" && m.bytes().all(|b| b.is_ascii_digit()))
                .unwrap_or_default(),
            icon: String::new(),
            config_url: String::new(),
            creator: ["/settings/creatorUserMri", "/configuration/creatorUserMri"]
                .iter()
                .map(|k| str_at(t, k))
                .find(|c| !c.is_empty())
                .unwrap_or_default(),
            lie: false,
            meeting_side_panel: false,
            id,
            app_id,
            kind,
            entity_id: if files { String::new() } else { entity_id },
        });
    }
    fill_menus(&mut tabs, can_update, perms);
    tabs
}

/// Sort the tabs and give each its menus. Moves: not for fixed tabs; the
/// first movable tab can't go left, the last can't go right. Teams' stand-in
/// Page keeps only Move left / Move right (every other item is for a real
/// Page, module 542104).
fn fill_menus(tabs: &mut [Tab], can_update: bool, perms: &HashMap<String, AppFlags>) {
    tabs.sort_by(|a, b| a.order.total_cmp(&b.order));
    // The stand-in's own Move items are Teams' (among all the movable
    // tabs); a stored tab's are among the stored ones, the only ones
    // move_tab can reorder.
    let movable: Vec<usize> = (0..tabs.len()).filter(|&i| tabs[i].draggable).collect();
    let stored: Vec<usize> = movable.iter().copied().filter(|&i| !tabs[i].lie).collect();
    for (i, tab) in tabs.iter_mut().enumerate() {
        let movable = if tab.lie { &movable } else { &stored };
        let pos = movable.iter().position(|&m| m == i);
        let can_left = pos.is_some_and(|p| p > 0);
        let can_right = pos.is_some_and(|p| p + 1 < movable.len());
        let app = perms.get(&tab.app_id).copied().unwrap_or_default();
        // (A channel's tabs: a channel meeting's, in the team scope.)
        tab.meeting_side_panel = app.side_panel_in(true);
        let (mut menu, mut context) = menus(tab.kind, can_update, app, can_left, can_right);
        if tab.lie {
            let moves = |m: &MenuItem| m.key == "moveLeft" || m.key == "moveRight";
            menu.retain(moves);
            context.retain(moves);
        }
        // The Channel calendar, which Teams draws itself: Expand, Reload,
        // Copy link, Rename, About, Move left / right and Remove (Teams on
        // the web, 2026-12-09), no new window or browser, and no tab
        // conversation.
        if tab.app_id == super::tab_add::CALENDAR_APP {
            let native = |m: &MenuItem| {
                !matches!(
                    m.key,
                    "popOut" | "goToWebsite" | "updateTab" | "devicePermissions"
                )
            };
            menu.retain(native);
            context.retain(native);
            tab.can_converse = false;
        }
        tab.menu = menu;
        tab.context_menu = context;
    }
}

/// The thread property that keeps a channel's stand-in Page away (Teams'
/// `defaultTabHiddenApps::ChannelPageTab`, set when someone removes the
/// stand-in or the channel's last Page).
pub const PAGE_HIDDEN_PROPERTY: &str = "defaultTabHiddenApps::ChannelPageTab";

/// Whether a channel's thread properties hide its stand-in Page (Teams'
/// getDefaultTabHiddenAppIds: any truthy `defaultTabHiddenApps::` value).
pub fn page_tab_hidden(props: &serde_json::Value) -> bool {
    match props.get(PAGE_HIDDEN_PROPERTY) {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::String(s)) => !s.is_empty(),
        Some(serde_json::Value::Number(n)) => n.as_f64().is_some_and(|n| n != 0.0),
        Some(_) => true,
    }
}

/// Teams hides a Page tab whose page isn't made yet when someone else made
/// it (worker `STt`: no componentUrl and a creatorUserMri that isn't you).
fn hidden_page(t: &Tab, me: &str) -> bool {
    t.kind == Kind::ChannelPage
        && t.content_url.is_empty()
        && !t.creator.is_empty()
        && t.creator != me
}

/// The stand-in Pages' ids by channel: Teams makes one `tab::{uuid}` per
/// channel view and keeps it until the view goes; the app keeps it while it
/// runs, so a reload of the tab list never starts a second page.
static LIE_IDS: Scoped<Mutex<Option<HashMap<String, String>>>> = Scoped::new(|| Mutex::new(None));

fn lie_page_id(channel_id: &str) -> String {
    let mut ids = LIE_IDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ids.get_or_insert_with(HashMap::new)
        .entry(channel_id.to_string())
        .or_insert_with(|| format!("tab::{}", uuid::Uuid::new_v4()))
        .clone()
}

/// Teams' stand-in Page (Zm in the channel tab list, module 177792): "Page"
/// right after the built-in tabs (Posts, Shared), with no page yet.
fn lie_page(channel_id: &str, taken: &[String]) -> Tab {
    Tab {
        id: lie_page_id(channel_id),
        // Tabs are picked by name: "Page" gets a number when another tab
        // already has it.
        name: super::tab_add::display_name(&super::tab_add::stored_name(
            &crate::i18n::tr("Page"),
            taken,
        )),
        app_id: PAGES_APP.into(),
        kind: Kind::ChannelPage,
        entity_id: String::new(),
        content_url: String::new(),
        content_template: String::new(),
        website_url: String::new(),
        order: 2.5,
        draggable: true,
        opens_in_browser: false,
        menu: Vec::new(),
        context_menu: Vec::new(),
        can_converse: false,
        conversation: String::new(),
        icon: String::new(),
        config_url: String::new(),
        creator: String::new(),
        lie: true,
        meeting_side_panel: false,
    }
}

/// Whether `tab` is the channel's stand-in Page (no tab of its own yet).
pub fn is_lie_page(channel_id: &str, tab: &str) -> bool {
    let ids = LIE_IDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ids.as_ref()
        .and_then(|m| m.get(channel_id))
        .is_some_and(|id| id == tab)
}

/// Teams' tabs with the stand-in Page settled: others' link-less Pages
/// left out, and "Page" added after Shared when no Page is left and the
/// channel doesn't hide it. Once the channel has a Page of its own, the
/// stand-in's id is let go (a later stand-in gets a new one).
fn settle_pages(mut tabs: Vec<Tab>, me: &str, hidden: bool, channel_id: &str) -> Vec<Tab> {
    tabs.retain(|t| !hidden_page(t, me));
    if tabs.iter().any(|t| t.kind == Kind::ChannelPage) || hidden {
        let mut ids = LIE_IDS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(m) = ids.as_mut() {
            m.remove(channel_id);
        }
    } else {
        let taken: Vec<String> = tabs.iter().map(|t| t.name.clone()).collect();
        tabs.push(lie_page(channel_id, &taken));
    }
    tabs
}

/// Move a tab one place left or right among the movable tabs, as Teams
/// does: only the moved tab gets a new order (Teams' algorithm), saved
/// with one `UpdatePinnedTabs` PATCH.
pub async fn move_tab(
    client: &TeamsClient,
    channel_id: &str,
    tab: &str,
    right: bool,
) -> Result<()> {
    check_tab(tab)?;
    let tabs: Vec<serde_json::Value> = pinned(client, channel_id)
        .await?
        .into_iter()
        .filter(|t| str_at(t, "/appId") != FILES_APP)
        .collect();
    let i = tabs
        .iter()
        .position(|t| str_at(t, "/id") == tab)
        .context("No such tab")?;
    let j = if right { Some(i + 1) } else { i.checked_sub(1) }
        .filter(|j| *j < tabs.len())
        .context("The tab is already at that end")?;
    save_moved(client, channel_id, tabs, i, j).await
}

/// Drop a dragged tab at `to` among the movable tabs (Teams' tab list
/// drag and drop: the same single-tab order change as Move left/right).
pub async fn move_tab_to(
    client: &TeamsClient,
    channel_id: &str,
    tab: &str,
    to: usize,
) -> Result<()> {
    check_tab(tab)?;
    let tabs: Vec<serde_json::Value> = pinned(client, channel_id)
        .await?
        .into_iter()
        .filter(|t| str_at(t, "/appId") != FILES_APP)
        .collect();
    let i = tabs
        .iter()
        .position(|t| str_at(t, "/id") == tab)
        .context("No such tab")?;
    anyhow::ensure!(to < tabs.len(), "No such place");
    if to == i {
        return Ok(());
    }
    save_moved(client, channel_id, tabs, i, to).await
}

/// Move tab `i` to `j` and save only its new order.
async fn save_moved(
    client: &TeamsClient,
    channel_id: &str,
    mut tabs: Vec<serde_json::Value>,
    i: usize,
    j: usize,
) -> Result<()> {
    let moved = tabs.remove(i);
    tabs.insert(j, moved);
    let orders: Vec<f64> = tabs.iter().map(order_of).collect();
    let mut changed = tabs[j].clone();
    changed["order"] = serde_json::json!(new_order(j, &orders));
    patch_pinned(client, channel_id, &[changed]).await
}

async fn patch_pinned(
    client: &TeamsClient,
    channel_id: &str,
    tabs: &[serde_json::Value],
) -> Result<()> {
    check_channel(channel_id)?;
    let (base, token) = middle_tier(client).await?;
    client
        .http()
        .patch(format!(
            "{base}/beta/channels/{}/tabs",
            super::path_segment(channel_id)
        ))
        .bearer_auth(&token)
        .json(&tabs)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

/// Why a new tab name can't be used, as Teams' Rename dialog says it
/// (none when it can), in the app language.
pub fn rename_error(name: &str, others: &[String]) -> Option<String> {
    use crate::i18n::tr_id;
    let trimmed = name.trim();
    if trimmed.is_empty() {
        Some(tr_id("Name is required", "extensibility:k7hld280c"))
    } else if name.chars().count() > 128 {
        Some(crate::i18n::tr("Tab name cannot exceed 128 characters."))
    } else if others
        .iter()
        .any(|o| o.trim().to_lowercase() == trimmed.to_lowercase())
    {
        Some(tr_id(
            "You already have a tab with that name. Try a different one.",
            "extensibility:k7gfc5tqi",
        ))
    } else {
        None
    }
}

/// Rename a tab, as Teams saves it (`UpdatePinnedTabs` with the new name,
/// stored URI-encoded as Teams stores tab names).
pub async fn rename(client: &TeamsClient, channel_id: &str, tab: &str, name: &str) -> Result<()> {
    check_tab(tab)?;
    let tabs = pinned(client, channel_id).await?;
    // The names as shown: the stored ones are URI-encoded ("Team%20Notebook").
    let others: Vec<String> = tabs
        .iter()
        .filter(|t| str_at(t, "/id") != tab)
        .map(|t| super::tab_add::display_name(&str_at(t, "/name")))
        .collect();
    if let Some(e) = rename_error(name, &others) {
        bail!(e);
    }
    let mut t = tabs
        .into_iter()
        .find(|t| str_at(t, "/id") == tab)
        .context("No such tab")?;
    t["name"] = serde_json::json!(super::tab_add::stored_name(name, &[]));
    patch_pinned(client, channel_id, &[t]).await
}

/// Remove a tab, as Teams does: its channel thread property set to null
/// (captured on winpc 2026-11-16, removing a website tab from Test
/// Team › General: `PUT {chatsvc}/v1/threads/{channel}/properties?name=tab::{id}`
/// with `{"tab::{id}": null}`).
///
/// Removing the channel's last Page also hides its stand-in for good, as
/// Teams' setAppDefaultTabHiddenPermanently does (thread property
/// `defaultTabHiddenApps::ChannelPageTab` set to true).
pub async fn remove(client: &TeamsClient, channel_id: &str, tab: &str) -> Result<()> {
    check_channel(channel_id)?;
    let props = super::tab_add::thread_properties(client, channel_id)
        .await
        .ok();
    super::tab_add::remove_property(client, channel_id, tab).await?;
    if let Some(props) = props
        && last_page(&props, tab)
        && let Err(e) =
            super::tab_add::put_thread_flag(client, channel_id, PAGE_HIDDEN_PROPERTY, true).await
    {
        tracing::warn!("hiding the channel's stand-in Page failed: {e:#}");
    }
    Ok(())
}

/// Whether `tab` is the channel's only Page tab (Teams counts the channel's
/// tab properties by definitionId).
fn last_page(props: &serde_json::Value, tab: &str) -> bool {
    let pages: Vec<String> = super::tab_add::property_tabs(props)
        .iter()
        .filter(|t| str_at(t, "/definitionId") == PAGES_APP)
        .map(|t| str_at(t, "/id"))
        .collect();
    pages.len() == 1 && pages[0] == tab
}

/// The post that starts a tab's conversation, as Teams sends it ("Start
/// conversation" in the tab's Conversation pane, captured 2026-11-09): the
/// text "Added a new tab at the top of this channel. Here's a link." with
/// the tab as a deeplink file.
pub fn conversation_post(
    channel_id: &str,
    tab: &Tab,
    me: &str,
    display_name: &str,
    client_message_id: &str,
    now: &str,
) -> serde_json::Value {
    tab_link_post(
        channel_id,
        &tab.id,
        &tab.name,
        "Added a new tab at the top of this channel. Here's a link.",
        me,
        display_name,
        client_message_id,
        now,
    )
}

/// A post that carries a tab as a deeplink file, with `text` (Start
/// conversation's text, or Add a tab's "I added a tab at the top of this
/// chat/channel. Check it out!").
#[allow(clippy::too_many_arguments)]
pub fn tab_link_post(
    conversation_id: &str,
    tab_id: &str,
    tab_name: &str,
    text: &str,
    me: &str,
    display_name: &str,
    client_message_id: &str,
    now: &str,
) -> serde_json::Value {
    let channel_id = conversation_id;
    // In Teams' key order (the property is a string, compared as sent).
    let q = |v: &str| serde_json::Value::String(v.to_string()).to_string();
    let files = format!(
        r#"[{{"itemid":{id},"fileName":{name},"fileType":"deeplink","fileInfo":{{"serverRelativeUrl":""}},"fileChicletState":{{}},"@type":"http://schema.skype.com/File","version":2,"id":{id},"type":"deeplink","title":{name},"botFileProperties":{{}},"filePreview":{{}}}}]"#,
        id = q(tab_id),
        name = q(tab_name)
    );
    serde_json::json!({
        "id": "-1",
        "type": "Message",
        "conversationid": channel_id,
        "conversationLink": format!("blah/{channel_id}"),
        "from": me,
        "fromUserId": me,
        "composetime": now,
        "originalarrivaltime": now,
        "content": text,
        "messagetype": "Text",
        "contenttype": "Text",
        "imdisplayname": display_name,
        "clientmessageid": client_message_id,
        "callId": "",
        "state": 0,
        "version": "0",
        "amsreferences": [],
        "properties": {
            "importance": "",
            "title": "",
            "links": "[]",
            "mentions": "[]",
            "onbehalfof": null,
            "files": files,
            "formatVariant": "TEAMS",
        },
    })
}

/// The channel thread's `tab::…` property with the conversation's root set
/// (Teams keeps every other field as it was).
pub fn with_reply_chain(property: &str, root: &str) -> Result<String> {
    let mut v: serde_json::Value = serde_json::from_str(property).context("Tab property")?;
    v.as_object_mut().context("Tab property")?.insert(
        "replyChainId".into(),
        serde_json::Value::String(root.into()),
    );
    Ok(v.to_string())
}

/// Start a tab's conversation as Teams does: post the tab's link in the
/// channel, make that post the tab's reply chain (its thread property) and
/// mark the chain read. Returns the root post's id.
pub async fn start_conversation(
    client: &TeamsClient,
    channel_id: &str,
    tab: &Tab,
) -> Result<String> {
    if !tab.can_converse {
        bail!("This tab has no conversation");
    }
    let base = client.chat_service_url();
    let me = client.self_mri().context("Not signed in")?;
    let now = crate::clock::now_iso_ms();
    let cmid = super::outbox::new_client_message_id();
    let body = conversation_post(
        channel_id,
        tab,
        &me,
        &client.display_name().unwrap_or_default(),
        &cmid,
        &now,
    );
    let url = format!(
        "{base}/v1/users/ME/conversations/{}/messages",
        encode_uri_component(channel_id)
    );
    let reply: serde_json::Value = client
        .chat_post(&url, &body)
        .await?
        .json_capped()
        .await
        .context("Post reply")?;
    let root = reply
        .get("OriginalArrivalTime")
        .and_then(serde_json::Value::as_i64)
        .context("The post has no id")?
        .to_string();
    // The tab's thread property, with the root.
    let thread_url = format!(
        "{base}/v1/threads/{}?view=msnp24Equivalent",
        encode_uri_component(channel_id)
    );
    let thread: serde_json::Value = client
        .chat_get(&thread_url)
        .await?
        .json_capped()
        .await
        .context("Channel thread")?;
    let name = &tab.id;
    let property = thread
        .pointer("/properties")
        .and_then(|p| p.get(name))
        .and_then(|v| v.as_str())
        .context("The tab isn't in the channel's properties")?;
    let updated = with_reply_chain(property, &root)?;
    let prop_url = format!(
        "{base}/v1/threads/{}/properties?name={}",
        encode_uri_component(channel_id),
        encode_uri_component(name)
    );
    client
        .chat_request(
            reqwest::Method::PUT,
            &prop_url,
            &serde_json::json!({ name: updated }),
        )
        .await?;
    let rc_url = format!(
        "{base}/v1/users/ME/conversations/{}/rcmetadata/{root}",
        encode_uri_component(channel_id)
    );
    let ch: i64 = root.parse().context("Post id")?;
    client
        .chat_request(
            reqwest::Method::PUT,
            &rc_url,
            &serde_json::json!({ "ch": ch }),
        )
        .await?;
    Ok(root)
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    fn keys(m: &[MenuItem]) -> Vec<String> {
        m.iter()
            .map(|i| {
                if i.enabled {
                    i.key.to_string()
                } else {
                    format!("{}(off)", i.key)
                }
            })
            .collect()
    }

    // Only an app with a meeting side panel is a meeting's app tab: Polls'
    // gallery tab has the meetingSidePanel context, Word's is a chat tab.
    #[test]
    fn a_tabs_app_is_a_meeting_app_only_with_a_meeting_side_panel() {
        let polls = serde_json::json!({ "galleryTabs": [{ "scopes": ["groupchat", "team"], "context": ["meetingSidePanel", "meetingChatTab"] }] });
        let word = serde_json::json!({ "galleryTabs": [{ "scopes": ["groupchat", "team"], "context": ["privateChatTab", "channelTab"] }] });
        let surfaces = serde_json::json!({ "galleryTabs": [{ "scopes": ["team"], "meetingSurfaces": ["sidePanel"] }] });
        assert!(app_flags(&polls).side_panel_in(false) && app_flags(&polls).side_panel_in(true));
        assert!(!app_flags(&word).side_panel_in(false) && !app_flags(&word).side_panel_in(true));
        // A team-only side panel isn't a meeting chat's.
        assert!(app_flags(&surfaces).side_panel_in(true));
        assert!(!app_flags(&surfaces).side_panel_in(false));
        assert!(!app_flags(&serde_json::json!({})).side_panel_in(false));
    }

    /// The menus Windows Teams showed for Test Team › General
    /// (read from the live client, 2026-11-06).
    #[test]
    fn the_channel_calendar_tab_has_teams_menu() {
        // Teams on the web (2026-12-09): Expand tab, Reload tab, Copy link
        // to tab | Rename, About this tab, Move left, Move right | Remove.
        let pinned = vec![
            serde_json::json!({"id": "tab::00000000-0000-4000-8000-000000000037",
            "appId": super::super::tab_add::CALENDAR_APP, "name": "Channel%20Calendar", "order": 110000.0,
            "configuration": {"contentUrl": ""}}),
        ];
        let t = tabs_from(&pinned, &TabContext::default(), true, &HashMap::new());
        let cal = t.iter().find(|t| t.name == "Channel Calendar").unwrap();
        assert_eq!(cal.kind, Kind::Extension);
        assert!(cal.content_template.is_empty() && !cal.can_converse);
        let k = keys(&cal.menu);
        assert!(
            !k.iter()
                .any(|k| k.starts_with("popOut") || k.starts_with("goToWebsite")),
            "{k:?}"
        );
        assert!(
            k.iter().any(|k| k.starts_with("removeTab"))
                && k.iter().any(|k| k.starts_with("renameTab")),
            "{k:?}"
        );
    }

    #[test]
    fn menus_match_the_live_client() {
        let pinned = vec![
            serde_json::json!({"id": FILES_APP, "appId": FILES_APP, "name": "Files", "order": 2.0,
                "configuration": {"entityId": "FileBrowserTabApp"}}),
            serde_json::json!({"id": "tab::00000000-0000-4000-8000-000000000038", "appId": "00000000-0000-4000-8000-000000000039",
                "name": "Notes", "order": 10000.0, "configuration": {"entityId": "NOTES",
                "contentUrl": "https://www.onenote.com/teams/ChannelNotes?groupId={groupId}"}}),
            serde_json::json!({"id": "tab::00000000-0000-4000-8000-000000000040", "appId": PAGES_APP,
                "name": "Page", "order": 10.0, "configuration": {}}),
        ];
        let perms = HashMap::from([(
            "00000000-0000-4000-8000-000000000039".to_string(),
            AppFlags {
                device_permissions: true,
                can_update_config: false,
                side_panel_chat: false,
                side_panel_team: false,
            },
        )]);
        let t = tabs_from(&pinned, &TabContext::default(), true, &perms);
        let names: Vec<_> = t.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Posts", "Shared", "Page", "Notes"]);
        assert!(t[0].menu.is_empty() && t[0].context_menu.is_empty());
        assert_eq!(
            keys(&t[1].menu),
            ["expandTab", "reloadTab", "moveLeft(off)", "moveRight(off)"]
        );
        assert_eq!(
            keys(&t[1].context_menu),
            ["moveLeft(off)", "moveRight(off)"]
        );
        assert_eq!(
            keys(&t[2].menu),
            [
                "popOut",
                "copyLink",
                "divider",
                "renameTab",
                "moveLeft(off)",
                "moveRight",
                "divider",
                "removeTab"
            ]
        );
        assert_eq!(t[2].menu, t[2].context_menu);
        assert_eq!(
            keys(&t[3].menu),
            [
                "popOut",
                "expandTab",
                "reloadTab",
                "goToWebsite",
                "copyLink",
                "divider",
                "renameTab",
                "devicePermissions",
                "aboutTab",
                "moveLeft",
                "moveRight(off)",
                "divider",
                "removeTab"
            ]
        );
        assert_eq!(
            keys(&t[3].context_menu),
            [
                "popOut",
                "goToWebsite",
                "copyLink",
                "divider",
                "renameTab",
                "devicePermissions",
                "aboutTab",
                "moveLeft",
                "moveRight(off)",
                "divider",
                "removeTab"
            ]
        );
        // Without update rights: no Rename / Remove (nor their dividers).
        let t = tabs_from(&pinned, &TabContext::default(), false, &perms);
        assert_eq!(
            keys(&t[2].menu),
            ["popOut", "copyLink", "moveLeft(off)", "moveRight"]
        );
    }

    #[test]
    fn settings_follow_the_apps_can_update_configuration() {
        // SharePoint's channel tab (canUpdateConfiguration true), as Teams
        // listed it on winpc 2026-11-20: … Rename, Settings, About this tab …
        let def = serde_json::json!({"galleryTabs": [{"canUpdateConfiguration": true, "scopes": ["Team"]}]});
        let app = app_flags(&def);
        assert!(app.can_update_config && !app.device_permissions);
        let (menu, context) = menus(Kind::Extension, true, app, true, false);
        let k: Vec<&str> = menu.iter().map(|m| m.key).collect();
        assert_eq!(
            k,
            [
                "popOut",
                "expandTab",
                "reloadTab",
                "goToWebsite",
                "copyLink",
                "divider",
                "renameTab",
                "updateTab",
                "aboutTab",
                "moveLeft",
                "moveRight",
                "divider",
                "removeTab"
            ]
        );
        assert_eq!(menu[7].label, "Settings");
        assert!(context.iter().any(|m| m.key == "updateTab"));
        // Not without the right to change tabs, nor for an app that doesn't
        // allow it, nor for a website tab.
        assert!(
            !menus(Kind::Extension, false, app, true, false)
                .0
                .iter()
                .any(|m| m.key == "updateTab")
        );
        assert!(
            !menus(Kind::Extension, true, AppFlags::default(), true, false)
                .0
                .iter()
                .any(|m| m.key == "updateTab")
        );
        assert!(
            !menus(Kind::Website, true, app, true, false)
                .0
                .iter()
                .any(|m| m.key == "updateTab")
        );
    }

    #[test]
    fn moves_use_teams_order_algorithm() {
        // Between neighbours: the floored midpoint.
        assert_eq!(new_order(1, &[10.0, 0.0, 10000.0]), 5005.0);
        // Crossing the wall: the left side counts as the wall.
        assert_eq!(new_order(1, &[10.0, 0.0, 120000.0]), 110000.0);
        // To the end: past the wall by a gap.
        assert_eq!(new_order(1, &[10000.0, 0.0]), 110000.0);
        assert_eq!(new_order(1, &[130000.0, 0.0]), 140000.0);
        // To the front: half the right neighbour, at most a minimum gap below it.
        assert_eq!(new_order(0, &[0.0, 10.0]), 5.0);
        assert_eq!(new_order(0, &[0.0, 10000.0]), 9950.0);
        assert_eq!(new_order(0, &[0.0, 120000.0]), 110000.0);
        assert_eq!(new_order(0, &[0.0]), 110000.0);
    }

    #[test]
    fn rename_errors_are_teams_own() {
        let others = vec!["Notes".to_string(), "Page".to_string()];
        assert_eq!(
            rename_error("  ", &others).as_deref(),
            Some("Name is required")
        );
        assert_eq!(
            rename_error(&"x".repeat(129), &others).as_deref(),
            Some("Tab name cannot exceed 128 characters.")
        );
        assert_eq!(
            rename_error(" notes ", &others).as_deref(),
            Some("A tab with this name already exists. Choose another name.")
        );
        assert_eq!(rename_error("Plans", &others).as_deref(), None);
    }

    #[test]
    fn tab_conversation_post_is_teams() {
        let tab = Tab {
            id: "tab::00000000-0000-4000-8000-000000000041".into(),
            name: "Notes".into(),
            app_id: "00000000-0000-4000-8000-000000000039".into(),
            kind: Kind::Extension,
            entity_id: String::new(),
            content_url: String::new(),
            content_template: String::new(),
            website_url: String::new(),
            order: 10000.0,
            draggable: true,
            opens_in_browser: false,
            menu: Vec::new(),
            context_menu: Vec::new(),
            can_converse: true,
            conversation: String::new(),
            icon: String::new(),
            config_url: String::new(),
            creator: String::new(),
            lie: false,
            meeting_side_panel: false,
        };
        let v = conversation_post(
            "19:a@thread.tacv2",
            &tab,
            "8:orgid:me",
            "OST Test 1",
            "123",
            "2026-11-09T17:31:58.118Z",
        );
        assert_eq!(
            v["content"],
            "Added a new tab at the top of this channel. Here's a link."
        );
        assert_eq!(v["messagetype"], "Text");
        assert_eq!(v["conversationLink"], "blah/19:a@thread.tacv2");
        // Teams' captured files property, byte for byte.
        assert_eq!(
            v["properties"]["files"],
            r#"[{"itemid":"tab::00000000-0000-4000-8000-000000000041","fileName":"Notes","fileType":"deeplink","fileInfo":{"serverRelativeUrl":""},"fileChicletState":{},"@type":"http://schema.skype.com/File","version":2,"id":"tab::00000000-0000-4000-8000-000000000041","type":"deeplink","title":"Notes","botFileProperties":{},"filePreview":{}}]"#
        );
        let prop = r#"{"id":"tab::x","name":"Notes","order":10000,"settings":{"websiteUrl":"https://onenote.com/"}}"#;
        let out: serde_json::Value =
            serde_json::from_str(&with_reply_chain(prop, "1794245518435").unwrap()).unwrap();
        assert_eq!(out["replyChainId"], "1794245518435");
        assert_eq!(out["settings"]["websiteUrl"], "https://onenote.com/");
    }

    #[test]
    fn tabs_know_their_conversation() {
        let pinned = vec![
            serde_json::json!({"appId": "00000000-0000-4000-8000-000000000039", "id": "tab::n", "name": "Notes", "order": 10000.0, "messageId": "1794245518435", "configuration": {"entityId": "NOTES"}}),
            serde_json::json!({"appId": "00000000-0000-4000-8000-000000000039", "id": "tab::m", "name": "More", "order": 10001.0, "messageId": "0", "configuration": {"entityId": "X"}}),
            serde_json::json!({"appId": PAGES_APP, "id": "tab::p", "name": "Page", "order": 10.0, "directive": "channel-page-tab", "configuration": {}}),
        ];
        let ctx = TabContext::default();
        let tabs = tabs_from(&pinned, &ctx, true, &HashMap::new());
        let by = |n: &str| tabs.iter().find(|t| t.name == n).unwrap().clone();
        assert!(by("Notes").can_converse && by("Notes").conversation == "1794245518435");
        assert!(by("More").can_converse && by("More").conversation.is_empty());
        assert!(!by("Page").can_converse && !by("Posts").can_converse);
    }

    #[test]
    fn a_channel_without_a_page_shows_teams_stand_in() {
        let files = serde_json::json!({"appId": FILES_APP, "id": FILES_APP, "name": "Files", "order": 0.0, "configuration": {}});
        let notes = serde_json::json!({"appId": "00000000-0000-4000-8000-000000000039", "id": "tab::n", "name": "Notes", "order": 10000.0, "configuration": {"entityId": "NOTES"}});
        let ctx = TabContext::default();
        let me = "8:orgid:me";
        let names = |t: &[Tab]| t.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        // No Page: the stand-in comes right after Shared, Move left off.
        let channel = "19:lie1@thread.tacv2";
        let base = tabs_from(&[files.clone(), notes.clone()], &ctx, true, &HashMap::new());
        let mut tabs = settle_pages(base.clone(), me, false, channel);
        fill_menus(&mut tabs, true, &HashMap::new());
        assert_eq!(names(&tabs), ["Posts", "Shared", "Page", "Notes"]);
        let page = &tabs[2];
        assert!(page.lie && page.content_url.is_empty() && page.id.starts_with("tab::"));
        assert!(is_lie_page(channel, &page.id));
        let keys: Vec<(&str, bool)> = page
            .context_menu
            .iter()
            .map(|m| (m.key, m.enabled))
            .collect();
        assert_eq!(keys, [("moveLeft", false), ("moveRight", true)]);
        // Notes, the only stored movable tab, moves neither way.
        let notes_moves: Vec<(&str, bool)> = tabs[3]
            .context_menu
            .iter()
            .filter(|m| m.key.starts_with("move"))
            .map(|m| (m.key, m.enabled))
            .collect();
        assert_eq!(notes_moves, [("moveLeft", false), ("moveRight", false)]);
        // The same id on every reload, so opening it makes one page.
        let again = settle_pages(base.clone(), me, false, channel);
        assert_eq!(again.iter().find(|t| t.lie).unwrap().id, page.id);
        // Hidden (someone removed it): no Page; the id is let go.
        let hidden = settle_pages(base.clone(), me, true, channel);
        assert_eq!(names(&hidden), ["Posts", "Shared", "Notes"]);
        assert!(!is_lie_page(channel, &page.id));
        // Another tab already named Page: the stand-in gets a number.
        let named = serde_json::json!({"appId": "00000000-0000-4000-8000-000000000039", "id": "tab::x", "name": "Page", "order": 20.0, "configuration": {"entityId": "X"}});
        let with_named = tabs_from(&[files.clone(), named], &ctx, true, &HashMap::new());
        let tabs = settle_pages(with_named, me, false, "19:lie5@thread.tacv2");
        assert_eq!(tabs.iter().find(|t| t.lie).unwrap().name, "Page (1)");
        // A real Page: no stand-in.
        let real = serde_json::json!({"appId": PAGES_APP, "id": "tab::p", "name": "Page", "order": 10.0, "configuration": {"contentUrl": "https://contoso.sharepoint.com/x.loop"}});
        let with_page = tabs_from(
            &[files.clone(), real, notes.clone()],
            &ctx,
            true,
            &HashMap::new(),
        );
        let tabs = settle_pages(with_page, me, false, "19:lie2@thread.tacv2");
        assert_eq!(
            tabs.iter().filter(|t| t.kind == Kind::ChannelPage).count(),
            1
        );
        assert!(!tabs.iter().any(|t| t.lie));
        // Someone else's link-less Page is hidden, so the stand-in shows;
        // your own stays and makes its page.
        let mut linkless = tabs_from(
            &[
                files.clone(),
                serde_json::json!({"appId": PAGES_APP, "id": "tab::q", "name": "Untitled page", "order": 20.0, "configuration": {}}),
                notes.clone(),
            ],
            &ctx,
            true,
            &HashMap::new(),
        );
        for t in linkless.iter_mut() {
            if t.id == "tab::q" {
                t.creator = "8:orgid:other".into();
            }
        }
        let tabs = settle_pages(linkless.clone(), me, false, "19:lie3@thread.tacv2");
        assert_eq!(
            names(&tabs)
                .iter()
                .filter(|n| *n == "Untitled page")
                .count(),
            0
        );
        assert!(tabs.iter().any(|t| t.lie));
        for t in linkless.iter_mut() {
            if t.id == "tab::q" {
                t.creator = me.into();
            }
        }
        let tabs = settle_pages(linkless, me, false, "19:lie4@thread.tacv2");
        assert!(names(&tabs).contains(&"Untitled page".to_string()) && !tabs.iter().any(|t| t.lie));
    }

    #[test]
    fn removing_the_last_page_hides_the_stand_in() {
        let page = |id: &str| {
            serde_json::json!({"id": id, "definitionId": PAGES_APP, "name": "Page"}).to_string()
        };
        let notes = serde_json::json!({"id": "tab::n", "definitionId": "00000000-0000-4000-8000-000000000039"}).to_string();
        let one = serde_json::json!({"tab::p": page("tab::p"), "tab::n": notes});
        assert!(last_page(&one, "tab::p"));
        assert!(!last_page(&one, "tab::n"));
        let two = serde_json::json!({"tab::p": page("tab::p"), "tab::q": page("tab::q")});
        assert!(!last_page(&two, "tab::p"));
    }

    #[test]
    fn the_hidden_page_property_is_read_as_teams_reads_it() {
        let p = |v: serde_json::Value| serde_json::json!({ PAGE_HIDDEN_PROPERTY: v, "topic": "x" });
        assert!(page_tab_hidden(&p(serde_json::json!(true))));
        assert!(page_tab_hidden(&p(serde_json::json!("true"))));
        assert!(!page_tab_hidden(&p(serde_json::json!(false))));
        assert!(!page_tab_hidden(&p(serde_json::Value::Null)));
        assert!(!page_tab_hidden(&serde_json::json!({"topic": "x"})));
    }

    #[test]
    fn copy_link_is_teams_deep_link() {
        // djb2 as JS computes it (int32 shift, uint32 result).
        assert_eq!(djb2(""), 5381);
        assert_eq!(djb2("a"), 177670);
        let mut tab = Tab {
            id: "tab::00000000-0000-4000-8000-000000000040".into(),
            name: "Page <1>".into(),
            app_id: PAGES_APP.into(),
            kind: Kind::ChannelPage,
            entity_id: String::new(),
            content_url: String::new(),
            content_template: String::new(),
            website_url: String::new(),
            order: 10.0,
            draggable: true,
            opens_in_browser: false,
            menu: Vec::new(),
            context_menu: Vec::new(),
            can_converse: false,
            conversation: String::new(),
            icon: String::new(),
            config_url: String::new(),
            creator: String::new(),
            lie: false,
            meeting_side_panel: false,
        };
        let (link, html) = copy_link(&tab, "19:ab@thread.tacv2", "g-1", "t-1");
        assert_eq!(
            link,
            "https://teams.microsoft.com/l/channel/19%3Aab%40thread.tacv2/tab%3A%3A00000000-0000-4000-8000-000000000040?context=%7B%22channelId%22%3A%2219%3Aab%40thread.tacv2%22%7D&tenantId=t-1"
        );
        assert!(
            html.starts_with("<div itemprop=\"teams-copy-link\"><a href=")
                && html.ends_with(">Page &lt;1&gt;</a></div>")
        );
        tab.entity_id = "NOTES".into();
        tab.app_id = "00000000-0000-4000-8000-000000000039".into();
        let (link, _) = copy_link(&tab, "19:ab@thread.tacv2", "", "");
        assert!(link.starts_with(&format!(
            "https://teams.microsoft.com/l/entity/00000000-0000-4000-8000-000000000039/_djb2_msteams_prefix_{}?",
            djb2("00000000-0000-4000-8000-000000000039:NOTES")
        )));
    }

    #[test]
    fn descriptions_render_as_teams_does() {
        let d = "Intro line.\nSecond line:\n- One *a*[l](https://l.example)\n- Two **b**\nAfter [here](https://x.example/p) and [bad](http://x) \\* <b>.";
        assert_eq!(
            description_html(d),
            "<p>Intro line.<br/>Second line:</p><ul><li>One <i>a</i><a href=\"https://l.example\">l</a></li><li>Two <b>b</b></li></ul>\
             <p>After <a href=\"https://x.example/p\">here</a> and [bad](http://x) * &lt;b&gt;.</p>"
        );
    }

    #[test]
    fn about_comes_from_the_app_definition() {
        let d = serde_json::json!({"name": "OneNote", "largeImageUrl": "https://res.cdn.office.net/x.png",
            "longDescription": "**Notes**", "developerName": "Microsoft Corporation",
            "developerUrl": "https://www.onenote.com/", "privacyUrl": "http://not-https/",
            "termsOfUseUrl": "https://www.microsoft.com/servicesagreement", "isFullTrust": true});
        let a = about_from(&d);
        assert_eq!(
            (a.name.as_str(), a.developer.as_str()),
            ("OneNote", "Microsoft Corporation")
        );
        assert!(a.privacy_url.is_empty(), "https only");
        assert!(!a.needs_identity);
        assert!(about_from(&serde_json::json!({})).needs_identity);
    }

    #[test]
    fn ids_are_checked_before_they_reach_a_path() {
        assert!(check_tab("tab::00000000-0000-4000-8000-000000000040").is_ok());
        assert!(check_tab("00000000-0000-4000-8000-000000000040").is_err());
        assert!(check_tab("tab::../x").is_err());
        assert!(check_channel("19:ab@thread.tacv2").is_ok());
        assert!(check_channel("19:a/b@thread").is_err());
    }
}

#[cfg(test)]
#[path = "tabs_net_tests.rs"]
mod net_tests;

#[cfg(test)]
#[path = "tabs_description_tests.rs"]
mod description_tests;
