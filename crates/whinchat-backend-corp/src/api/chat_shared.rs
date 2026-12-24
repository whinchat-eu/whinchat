// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! A chat's Shared tab (TASK-0639): everything shared in the chat, from
//! Substrate's `AllFiles` service, as Teams 26304 asks for it (captured on
//! winpc, 2026-12-09):
//!
//! `GET https://substrate.office.com/AllFiles/api/users('OID:{me}@{tenant}')/AllShared?ThreadId={chat}&ItemTypes=File&ItemTypes=Link&ItemTypes=Media&PageSize=100`
//!
//! with a Substrate token, `x-anchormailbox: Oid:{me}@{tenant}`,
//! `x-client-localtime` and `client-request-id`. The reply is `{Items,
//! Bookmark, HasMoreItems}`: each item is a File (`FileData`: name,
//! extension, `SharePoint` ids, the sharing link and the file's address), a
//! Link (`WeblinkData`: address, title, description, preview picture) or
//! Media (`MediaData`: an AMS picture), with who shared it, when, and the
//! message it came in. The next page passes `Bookmark`.

use crate::net::Capped as _;
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;

use super::client::TeamsClient;

const SCOPE: &str = "https://substrate.office.com/.default";
const BASE: &str = "https://substrate.office.com/AllFiles/api/users";
/// Items per page, as Teams asks.
pub const PAGE_SIZE: usize = 100;

/// One thing shared in the chat.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SharedItem {
    /// "file", "link" or "media".
    pub kind: String,
    /// A file's name; a link's address; "Image" for a picture.
    pub name: String,
    /// A file's extension, lowercase ("docx").
    pub ext: String,
    /// Where it opens: a file's sharing link, a link's address.
    pub url: String,
    /// A file's own address (its library path).
    pub file_url: String,
    /// A file's site, library and item (the share dialog's and Copy
    /// link's).
    pub site_url: String,
    pub list_id: String,
    pub unique_id: String,
    /// A link's page title, description and preview picture; its host.
    pub title: String,
    pub description: String,
    pub preview: String,
    pub host: String,
    /// A picture's AMS address (its full-size view).
    pub ams: String,
    /// Who shared it: name, MRI and address.
    pub by_name: String,
    pub by_mri: String,
    pub by_smtp: String,
    /// When (ISO).
    pub shared: String,
    /// The message it came in.
    pub message_id: String,
}

/// A page of the chat's shared items.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Page {
    pub items: Vec<SharedItem>,
    /// The next page's bookmark ("" when there's none).
    pub bookmark: String,
    pub more: bool,
}

/// The service's address for `chat` (`bookmark` for a later page).
pub fn url(oid: &str, tenant: &str, chat: &str, bookmark: &str) -> String {
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let mut u = format!(
        "{BASE}('OID:{oid}@{tenant}')/AllShared?ThreadId={}&ItemTypes=File&ItemTypes=Link&ItemTypes=Media&PageSize={PAGE_SIZE}",
        enc(chat)
    );
    if !bookmark.is_empty() {
        u.push_str("&Bookmark=");
        u.push_str(&enc(bookmark));
    }
    u
}

/// The address's host ("en.wikipedia.org").
fn host_of(u: &str) -> String {
    url::Url::parse(u)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
}

/// One reply item as a [`SharedItem`] (None for a kind Teams doesn't list).
pub fn item(v: &Value) -> Option<SharedItem> {
    let s = |x: &Value, k: &str| {
        x.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let mut it = SharedItem {
        by_name: s(v, "SharedByDisplayName"),
        by_mri: s(v, "SharedByMRIId"),
        by_smtp: s(v, "SharedBySmtp"),
        shared: s(v, "SharedDateTime"),
        message_id: [s(v, "TeamsMessageId"), s(v, "ParentMessageId")]
            .into_iter()
            .find(|m| !m.is_empty())
            .unwrap_or_default(),
        ..Default::default()
    };
    match s(v, "ItemType").as_str() {
        "File" => {
            let f = v.get("FileData")?;
            it.kind = "file".into();
            it.name = s(f, "FileName");
            it.ext = s(f, "FileExtension").to_ascii_lowercase();
            it.url = s(f, "WebUrl");
            it.file_url = s(f, "FileUrl");
            it.site_url = s(f, "SiteUrl");
            it.list_id = s(f, "ListId");
            it.unique_id = s(f, "ImmutableId");
            it.preview = s(f, "PreviewUrl");
            if it.url.is_empty() {
                it.url = it.file_url.clone();
            }
        }
        "Link" => {
            let l = v.get("WeblinkData")?;
            it.kind = "link".into();
            it.url = s(l, "WebUrl");
            it.name = it.url.clone();
            it.title = s(l, "Title");
            it.description = s(l, "Description");
            it.preview = s(l, "PreviewImage");
            it.host = host_of(&it.url);
        }
        "Media" => {
            let m = v.get("MediaData")?;
            it.kind = "media".into();
            it.name = "Image".into();
            // Only Teams' media store: the picture is fetched with our
            // token, and anything else (a local path, data:, another host)
            // is never loaded.
            it.ams = s(m, "AmsReference");
            if !super::messages::is_ams_url(&it.ams) {
                return None;
            }
        }
        _ => return None,
    }
    (!it.url.is_empty() || !it.ams.is_empty()).then_some(it)
}

/// A reply as a [`Page`].
pub fn page(v: &Value) -> Page {
    Page {
        items: v["Items"]
            .as_array()
            .map_or_default(|a| a.iter().filter_map(item).collect()),
        bookmark: v["Bookmark"].as_str().unwrap_or_default().to_string(),
        more: v["HasMoreItems"].as_bool().unwrap_or(false),
    }
}

/// One page of `chat`'s shared items.
pub async fn list(client: &TeamsClient, chat: &str, bookmark: &str) -> Result<Page> {
    let oid = client.object_id().unwrap_or_default();
    let tenant = client.tenant_id().unwrap_or_default();
    anyhow::ensure!(!oid.is_empty() && !tenant.is_empty(), "Not signed in");
    let token = crate::auth::oauth::access_token_for(SCOPE)
        .await
        .context("Substrate token")?;
    let request_id = uuid::Uuid::new_v4().to_string();
    let resp = crate::auth::token_hosts::http_client()
        .get(url(&oid, &tenant, chat, bookmark))
        .bearer_auth(token)
        .header("accept", "application/json")
        .header("x-anchormailbox", format!("Oid:{oid}@{tenant}"))
        .header(
            "x-client-localtime",
            crate::clock::iso_ms(jiff::Timestamp::now()),
        )
        .header("client-request-id", &request_id)
        .header("clientrequestid", &request_id)
        .send()
        .await
        .context("Shared items")?;
    let status = resp.status();
    let text = resp.text_capped().await.unwrap_or_default();
    anyhow::ensure!(status.is_success(), "Shared items failed ({status})");
    Ok(page(
        &serde_json::from_str(&text).context("Shared items reply")?,
    ))
}

/// Every shared item, following the bookmarks (at most `pages` pages).
pub async fn all(client: &TeamsClient, chat: &str, pages: usize) -> Result<Vec<SharedItem>> {
    let mut out = Vec::new();
    let mut bookmark = String::new();
    for _ in 0..pages.max(1) {
        let p = list(client, chat, &bookmark).await?;
        out.extend(p.items);
        if !p.more || p.bookmark.is_empty() || p.bookmark == bookmark {
            break;
        }
        bookmark = p.bookmark;
    }
    Ok(out)
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_address_is_teams() {
        assert_eq!(
            url("00061461", "00061457", "19:ef21@thread.v2", ""),
            "https://substrate.office.com/AllFiles/api/users('OID:00061461@00061457')/AllShared?ThreadId=19%3Aef21%40thread.v2&ItemTypes=File&ItemTypes=Link&ItemTypes=Media&PageSize=100"
        );
        assert!(url("a", "b", "c", "x y").ends_with("&Bookmark=x+y"));
    }

    #[test]
    fn items_are_read_from_the_reply() {
        let reply = json!({"Items": [
            {"ItemType": "File", "FileData": {"FileName": "ost-share-test.txt", "FileExtension": "TXT", "ImmutableId": "1dd3", "ListId": "0e0a",
              "WebUrl": "https://x-my.sharepoint.com/:t:/p/a/IQC", "SiteUrl": "https://x-my.sharepoint.com/personal/a", "FileUrl": "https://x-my.sharepoint.com/personal/a/Documents/ost-share-test.txt", "PreviewUrl": ""},
             "SharedByMRIId": "8:orgid:4287", "SharedBySmtp": "a@example.com", "SharedByDisplayName": "OST Test 1", "TeamsMessageId": "1794605708479", "SharedDateTime": "2026-11-13T21:35:08.479+00:00"},
            {"ItemType": "Link", "WeblinkData": {"WebUrl": "https://en.wikipedia.org/wiki/Lighthouse", "Title": "\n Lighthouse \n", "Description": "A tower", "PreviewImage": "https://p/x"},
             "SharedByDisplayName": "OST Test 1", "TeamsMessageId": "1"},
            {"ItemType": "Media", "MediaData": {"AmsReference": "https://us-api.asm.skype.com/v1/objects/0-wus/views/imgo", "Type": "AMSImage"}, "SharedByDisplayName": "Rudy", "ParentMessageId": "2"},
            {"ItemType": "Other"}
        ], "Bookmark": "b1", "HasMoreItems": true});
        let p = page(&reply);
        assert_eq!(p.items.len(), 3);
        assert!(p.more);
        assert_eq!(p.bookmark, "b1");
        let f = &p.items[0];
        assert_eq!(
            (f.kind.as_str(), f.name.as_str(), f.ext.as_str()),
            ("file", "ost-share-test.txt", "txt")
        );
        assert_eq!(f.url, "https://x-my.sharepoint.com/:t:/p/a/IQC");
        assert_eq!((f.list_id.as_str(), f.unique_id.as_str()), ("0e0a", "1dd3"));
        assert_eq!(f.message_id, "1794605708479");
        let l = &p.items[1];
        assert_eq!(
            (l.kind.as_str(), l.title.as_str(), l.host.as_str()),
            ("link", "Lighthouse", "en.wikipedia.org")
        );
        let m = &p.items[2];
        assert_eq!(
            (m.kind.as_str(), m.name.as_str(), m.message_id.as_str()),
            ("media", "Image", "2")
        );
        assert!(m.ams.ends_with("/views/imgo"));
    }

    #[test]
    fn a_picture_off_teams_media_store_is_dropped() {
        for ams in [
            "file:///etc/passwd",
            "data:image/svg+xml,<svg/>",
            "https://example.com/a.png",
            "http://us-api.asm.skype.com/v1/objects/0-wus/views/imgo",
            "",
        ] {
            let v = json!({"ItemType": "Media", "MediaData": {"AmsReference": ams}, "ParentMessageId": "2"});
            assert!(item(&v).is_none(), "{ams}");
        }
    }
}

#[cfg(test)]
#[path = "chat_shared_net_tests.rs"]
mod net_tests;
