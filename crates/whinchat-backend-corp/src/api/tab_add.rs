// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The chat service thread properties that hold the tabs of a chat or a
//! channel (`tab::{guid}`): the part of the app's tab adding that reading and
//! removing tabs need. Adding tabs is not taken over.

use crate::net::Capped as _;
use anyhow::{Context, Result, bail};

use super::client::TeamsClient;
use super::tabs;

/// What follows a channel id to name one of its posts
/// (`<channel>;messageid=<post>`, as Breakout rooms name a channel
/// meeting's post).
pub const POST_MARK: &str = ";messageid=";

/// The `tab::` properties of a thread's property map, parsed, in Teams'
/// order (by `order`).
pub fn property_tabs(props: &serde_json::Value) -> Vec<serde_json::Value> {
    let mut tabs: Vec<serde_json::Value> = props
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| k.starts_with("tab::"))
        .filter_map(|(_, v)| match v {
            serde_json::Value::String(s) => serde_json::from_str(s).ok(),
            serde_json::Value::Object(_) => Some(v.clone()),
            _ => None,
        })
        .filter(|t: &serde_json::Value| {
            t.get("id")
                .and_then(|i| i.as_str())
                .is_some_and(|i| i.starts_with("tab::"))
        })
        .collect();
    tabs.sort_by(|a, b| order_of(a).total_cmp(&order_of(b)));
    tabs
}

/// A thread's properties (`GET {chatsvc}/v1/threads/{id}?view=msnp24Equivalent`),
/// or a channel post's ([`meeting_post`]: the message's own properties).
pub async fn thread_properties(client: &TeamsClient, thread_id: &str) -> Result<serde_json::Value> {
    check_thread(thread_id)?;
    let url = format!(
        "{}?view=msnp24Equivalent",
        properties_path(client, thread_id)
    );
    let v: serde_json::Value = client
        .chat_get(&url)
        .await?
        .json_capped()
        .await
        .context("Thread")?;
    Ok(v.get("properties").cloned().unwrap_or_default())
}

/// Set a thread's `defaultTabHiddenApps::` flag (Teams' setThreadProperty
/// with `true`), or clear it with `false` (null).
pub async fn put_thread_flag(
    client: &TeamsClient,
    thread_id: &str,
    name: &str,
    on: bool,
) -> Result<()> {
    check_thread(thread_id)?;
    anyhow::ensure!(meeting_post(thread_id).is_none(), "Not a conversation");
    anyhow::ensure!(
        name.starts_with("defaultTabHiddenApps::")
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b':'),
        "Not a tab flag"
    );
    let url = format!(
        "{}/v1/threads/{}/properties?name={}",
        client.chat_service_url(),
        tabs::encode_uri_component(thread_id),
        tabs::encode_uri_component(name)
    );
    let value = if on {
        serde_json::Value::Bool(true)
    } else {
        serde_json::Value::Null
    };
    client
        .chat_request(
            reqwest::Method::PUT,
            &url,
            &serde_json::json!({ name: value }),
        )
        .await?;
    Ok(())
}

/// Remove a tab: its thread property set to null (Teams' Remove, in chats
/// and channels alike).
pub async fn remove_property(client: &TeamsClient, thread_id: &str, tab_id: &str) -> Result<()> {
    put_property(client, thread_id, tab_id, None).await
}

/// A tab's name as Teams shows it: the stored name is URI-encoded (Teams
/// keeps `encodeURIComponent(name)`, e.g. "Team%20Notebook") and shown
/// decoded; a name that doesn't decode is shown as it is.
pub fn display_name(stored: &str) -> String {
    crate::text::percent_decode_strict(stored).unwrap_or_else(|| stored.to_string())
}

/// The name Teams stores for a new or renamed tab (worker module 850195
/// `l`): `encodeURIComponent` of the (decoded, trimmed) name, with " (n)"
/// added when another tab here already has that name ("test list" →
/// "test%20list (1)").
pub fn stored_name(name: &str, others: &[String]) -> String {
    let encoded = tabs::encode_uri_component(&display_name(name.trim()));
    let plain = display_name(&encoded);
    let mut n: i64 = -1;
    for o in others {
        if o.eq_ignore_ascii_case(&plain) {
            n = n.max(0);
        } else if let (Some(head), Some(rest)) = (o.get(..plain.len()), o.get(plain.len()..))
            && head.eq_ignore_ascii_case(&plain)
            && let Some(num) = rest.strip_prefix(" (").and_then(|r| r.strip_suffix(')'))
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
            && let Ok(k) = num.parse::<i64>()
        {
            n = n.max(k);
        }
    }
    if n > -1 {
        format!("{encoded} ({})", n + 1)
    } else {
        encoded
    }
}

/// The Channel calendar app (Teams' calendar-tab, drawn by Teams itself).
pub const CALENDAR_APP: &str = "44263ed4-f1ac-4e96-93aa-d24dd50459ea";

fn order_of(t: &serde_json::Value) -> f64 {
    t.get("order")
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(f64::MAX)
}

/// A conversation thread id (or a channel post, [`meeting_post`]),
/// checked before it reaches a URL path.
fn check_thread(id: &str) -> Result<()> {
    let id = meeting_post(id).map_or(id, |(c, _)| c);
    let ok = id.starts_with("19:")
        && id.len() < 200
        && id[3..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@=".contains(&b));
    if ok {
        Ok(())
    } else {
        bail!("Not a conversation")
    }
}

/// The tab property URL's path for `id` (a thread's, or a channel post's).
fn properties_path(client: &TeamsClient, id: &str) -> String {
    match meeting_post(id) {
        Some((channel, post)) => format!(
            "{}/v1/users/ME/conversations/{}/messages/{post}",
            client.chat_service_url(),
            tabs::encode_uri_component(channel)
        ),
        None => format!(
            "{}/v1/threads/{}",
            client.chat_service_url(),
            tabs::encode_uri_component(id)
        ),
    }
}

/// Set (or, with `None`, clear) a thread's `tab::` property; a channel
/// post's is cleared with `""`, as Teams' Remove clears it there.
async fn put_property(
    client: &TeamsClient,
    thread_id: &str,
    tab_id: &str,
    value: Option<&str>,
) -> Result<()> {
    check_thread(thread_id)?;
    tabs::check_tab(tab_id)?;
    let url = format!(
        "{}/properties?name={}",
        properties_path(client, thread_id),
        tabs::encode_uri_component(tab_id)
    );
    let body = match (value, meeting_post(thread_id)) {
        (None, Some(_)) => serde_json::json!({ tab_id: "" }),
        _ => serde_json::json!({ tab_id: value }),
    };
    client
        .chat_request(reqwest::Method::PUT, &url, &body)
        .await?;
    Ok(())
}

/// A channel meeting's tabs live on its channel post, not on a thread:
/// the channel and post of `id` when it names a post
/// (`<channel>;messageid=<post>`). Captured on winpc 2026-11-29 adding a
/// Website tab to "Design review" (Test Team > General) with its page's
/// "+": `PUT {chatsvc}/v1/users/ME/conversations/{channel}/messages/{post}/
/// properties?name=tab::{id}` with the tab JSON, and Remove the same PUT
/// with `""`.
pub fn meeting_post(id: &str) -> Option<(&str, &str)> {
    let (channel, post) = id.split_once(POST_MARK)?;
    (!post.is_empty() && post.len() < 30 && post.bytes().all(|b| b.is_ascii_digit()))
        .then_some((channel, post))
}
