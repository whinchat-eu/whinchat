// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The part of the app-details handling that link previews need: your apps and the
//! catalog.

use crate::net::Capped as _;
use std::collections::HashMap;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::client::TeamsClient;

/// Your apps and their states (Teams' aggregated user entitlements:
/// `POST {mt}/beta/users/apps/aggregatedEntitlements?appbarview=userpinned`
/// with `[]`), by lowercase app id.
pub async fn entitlements(client: &TeamsClient) -> Result<HashMap<String, String>> {
    let base = client
        .middle_tier_url()
        .context("No Teams middle-tier endpoint")?;
    let token = super::directory::middle_tier_token().await?;
    let v: serde_json::Value = client
        .http()
        .post(format!(
            "{base}/beta/users/apps/aggregatedEntitlements?appbarview=userpinned"
        ))
        .bearer_auth(token)
        .json(&serde_json::json!([]))
        .send()
        .await?
        .error_for_status()?
        .json_capped()
        .await?;
    Ok(v.pointer("/value/userEntitlements")
        .and_then(|u| u.as_object())
        .into_iter()
        .flat_map(|o| o.values())
        .filter_map(|l| l.as_array())
        .flatten()
        .filter_map(|e| {
            Some((
                e.get("id")?.as_str()?.to_lowercase(),
                e.get("state")
                    .and_then(|s| s.as_str())
                    .unwrap_or_default()
                    .to_string(),
            ))
        })
        .collect())
}

/// The middle tier's catalog of apps (Teams' definitionsv2), page by page:
/// `each` gets each page's definitions, read as `T`.
pub(crate) async fn catalog_pages<T: serde::de::DeserializeOwned>(
    client: &TeamsClient,
    mut each: impl FnMut(Vec<T>),
) -> Result<()> {
    #[derive(Deserialize)]
    struct Page<T> {
        #[serde(default = "Option::default")]
        value: Option<PageValue<T>>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PageValue<T> {
        #[serde(default = "Option::default")]
        app_definitions: Option<Vec<T>>,
        #[serde(default)]
        continuation_token: Option<String>,
    }
    let base = client
        .middle_tier_url()
        .context("No Teams middle-tier endpoint")?;
    let token = super::directory::middle_tier_token().await?;
    let mut cont: Option<String> = None;
    for _ in 0..50 {
        let mut rq = client
            .http()
            .get(format!("{base}/beta/users/apps/definitionsv2"))
            .bearer_auth(&token);
        if let Some(c) = &cont {
            rq = rq.header("x-ms-continuation", c);
        }
        let page: Page<T> = rq.send().await?.error_for_status()?.json_capped().await?;
        let Some(v) = page.value else {
            break;
        };
        each(v.app_definitions.unwrap_or_default());
        cont = v.continuation_token.filter(|c| !c.is_empty());
        if cont.is_none() {
            break;
        }
    }
    Ok(())
}
