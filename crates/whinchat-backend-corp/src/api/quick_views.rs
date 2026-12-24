// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The part of the app's quick views that message actions need: the reminders
//! stream.

use crate::net::Capped as _;
use anyhow::Result;

use super::client::TeamsClient;

/// Every record of your `48:reminders` stream, newest first, and whether
/// that was the whole stream. Each set, edit and due event is a record, so
/// it is read page by page (its `_metadata.backwardLink`), up to 10 pages
/// of 100: room for Teams' 200 open reminders and their changes.
pub async fn reminder_records(client: &TeamsClient) -> Result<(Vec<serde_json::Value>, bool)> {
    let mut v = read(client, "48:reminders").await?;
    let mut all: Vec<serde_json::Value> = v["messages"].as_array().cloned().unwrap_or_default();
    let mut whole = false;
    for _ in 0..10 {
        let back = v
            .pointer("/_metadata/backwardLink")
            .and_then(|l| l.as_str())
            .unwrap_or_default()
            .to_string();
        let page = v["messages"].as_array().map_or(0, std::vec::Vec::len);
        if back.is_empty() || page < 100 {
            whole = true;
            break;
        }
        let url = if back.contains("pageSize=") {
            back
        } else {
            format!("{back}&pageSize=100")
        };
        v = client.chat_get(&url).await?.json_capped().await?;
        all.extend(v["messages"].as_array().cloned().unwrap_or_default());
    }
    Ok((all, whole))
}

async fn read(client: &TeamsClient, conv: &str) -> Result<serde_json::Value> {
    let url = format!(
        "{}/v1/users/ME/conversations/{conv}/messages?view=msnp24Equivalent&pageSize=100",
        client.chat_service_url()
    );
    match client.chat_get(&url).await {
        Ok(r) => Ok(r.json_capped().await?),
        // Someone who has never saved (or followed) anything has no such
        // stream yet: the chat service answers 404, and the list is empty.
        Err(e) if is_missing(&e) => Ok(serde_json::json!({ "messages": [] })),
        Err(e) => Err(e),
    }
}

fn is_missing(e: &anyhow::Error) -> bool {
    format!("{e:#}").contains("HTTP 404")
}
