// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Microsoft Graph API: joined teams and channels

use crate::instance::Scoped;
use crate::net::Capped as _;
use anyhow::{Context, Result};
use serde::Deserialize;

use super::client::TeamsClient;

#[derive(Debug, Deserialize)]
struct TeamsResponse {
    value: Vec<Team>,
}

#[derive(Debug, Deserialize)]
struct Team {
    id: String,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ChannelsResponse {
    value: Vec<Channel>,
}

#[derive(Debug, Deserialize)]
struct Channel {
    id: String,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
}

/// List joined teams and channels (prints to stdout).
pub async fn list_teams() -> Result<()> {
    let client = TeamsClient::new().await?;
    let teams = list_teams_data(&client).await?;

    println!("\nTeams and Channels:");
    println!("{:-<60}", "");

    if teams.is_empty() {
        println!("  (no teams found)");
        return Ok(());
    }

    for team in &teams {
        println!("Team: {} ({} channels)", team.name, team.channels.len());
        for ch in &team.channels {
            println!("  {:<30} {}", ch.name, ch.id);
        }
        println!();
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Data-returning API functions for front-end integration
// ---------------------------------------------------------------------------

/// Team metadata for display.
pub struct TeamInfo {
    pub id: String,
    pub name: String,
    pub channels: Vec<ChannelInfo>,
    /// Expanded in the list (Teams keeps isCollapsed per team).
    pub expanded: bool,
}

/// Channel metadata for display.
pub struct ChannelInfo {
    pub id: String,
    pub name: String,
    /// Teams' isMessageRead is false: messages you haven't read.
    pub unread: bool,
}

/// Your teams for a client as Teams' chat list has them (the channels you
/// show, unread flags, collapsed teams), or from Graph when Teams' list
/// can't be read (no unread state then).
pub async fn tui_teams(client: &TeamsClient) -> Result<Vec<TeamInfo>> {
    match list_teams_csa(client).await {
        Ok(list) => Ok(list
            .into_iter()
            .map(|t| TeamInfo {
                id: t.id,
                name: t.name,
                expanded: t.expanded,
                channels: t
                    .channels
                    .into_iter()
                    .filter(|c| c.shown)
                    .map(|c| ChannelInfo {
                        id: c.id,
                        name: c.name,
                        unread: c.unread,
                    })
                    .collect(),
            })
            .collect()),
        Err(e) => {
            tracing::warn!("Teams' team list failed ({:#}); using Graph", e);
            list_teams_data(client).await
        }
    }
}

/// List joined teams with their channels and return structured data.
pub async fn list_teams_data(client: &TeamsClient) -> Result<Vec<TeamInfo>> {
    tracing::debug!("Fetching joined teams...");
    let resp = client.graph_get("/me/joinedTeams").await?;
    let teams: TeamsResponse = resp
        .json_capped()
        .await
        .context("Failed to parse joinedTeams response")?;

    let mut result = Vec::new();

    for team in &teams.value {
        let team_name = team.display_name.as_deref().unwrap_or(&team.id).to_string();
        tracing::debug!("Fetching channels for team: {} ({})", team_name, team.id);

        let path = format!("/teams/{}/channels", super::path_segment(&team.id));
        let channels = match client.graph_get(&path).await {
            Ok(resp) => {
                let channels_resp: ChannelsResponse = resp
                    .json_capped()
                    .await
                    .context("Failed to parse channels response")?;
                channels_resp
                    .value
                    .into_iter()
                    .map(|ch| ChannelInfo {
                        name: ch.display_name.unwrap_or_else(|| ch.id.clone()),
                        id: ch.id,
                        unread: false,
                    })
                    .collect()
            }
            Err(e) => {
                tracing::warn!("Failed to fetch channels for {}: {:#}", team_name, e);
                Vec::new()
            }
        };

        result.push(TeamInfo {
            id: team.id.clone(),
            name: team_name,
            channels,
            expanded: true,
        });
    }

    Ok(result)
}

/// A channel as the chat list shows it (Teams' CSA team list).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct ListChannel {
    pub id: String,
    pub name: String,
    /// Shown in the list (Teams' isFavorite); hidden channels aren't listed.
    pub shown: bool,
    pub unread: bool,
    pub muted: bool,
    pub general: bool,
    /// Never opened (Teams' "New" badge; never on General).
    pub new: bool,
    pub description: String,
    /// Manage notifications: "all", "mentions" or "mute".
    pub notify: crate::api::channels::NotifyMode,
    /// You own it (Edit channel, Manage channel, the email address).
    pub owner: bool,
    /// Its layout: "`PostReply`" (Posts) or "Conversational" (Threads).
    pub layout: String,
    /// When it was last active (its last message's compose time, ISO);
    /// Manage team's "Last active".
    pub last_active: String,
    /// Teams' channelType: 0 standard, 1 private, 2 shared.
    pub channel_type: u8,
    pub archived: bool,
    /// Its own `SharePoint` site, for private and shared channels
    /// (sharepointSiteUrl; empty for standard ones).
    pub site_url: String,
    /// Shared into this team from another one.
    pub shared_in: bool,
    /// Recommended for everyone's list (Teams' isFavoriteByDefault;
    /// Manage team shows "Recommended").
    pub recommended: bool,
    /// When you last read it (its consumption horizon's timeStamp, ms; 0
    /// never): Teams' app place picker lists recently read channels first.
    pub read_ms: i64,
    /// Where you last read it (its consumption horizon's arrival time, ms;
    /// 0 never): Teams' go-to ranking weighs it.
    pub horizon_ms: i64,
}

/// A team as the chat list shows it.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct ListTeam {
    /// The team's group id (as Graph names teams).
    pub id: String,
    /// The team's thread id (19:…@thread.tacv2).
    pub thread_id: String,
    pub name: String,
    /// Expanded in the list (Teams keeps isCollapsed per team).
    pub expanded: bool,
    pub archived: bool,
    /// Joined and never read in (Teams' isNewForUser: no channel has a
    /// read horizon).
    pub new: bool,
    pub channels: Vec<ListChannel>,
    /// Deleted channels (Manage team ▸ Channels ▸ Deleted).
    pub deleted_channels: Vec<ListChannel>,
    /// The team's description.
    pub description: String,
    /// Its `SharePoint` site (teamSiteInformation.sharepointSiteUrl).
    pub site_url: String,
    /// You own the team (memberRoleString "admin").
    pub owner: bool,
    /// A public team (CSA accessType 3; 1 is private).
    pub public: bool,
    /// A secret team (accessType 2, Teams' `TeamAccessType` SECRET): the
    /// list's tooltip says Secret.
    pub secret: bool,
    /// Your role: "admin" (Owner), "user" (Member) or "guest" (Guest).
    pub role: String,
    /// Its people as Teams counts them on Your teams and channels:
    /// owners + members + guests, less bots (membershipSummary).
    pub people: u64,
    /// Teams' teamType (0 a team; class, PLC, staff… for education).
    pub team_type: u64,
    /// The team picture's `ETag` (it changes with the picture).
    pub picture_etag: String,
    /// Pinned to the top of your list (Teams' isFavorite).
    pub favorite: bool,
    /// Members may add and remove apps (teamSettings, and
    /// teamGuestSettings for guests).
    pub member_apps: bool,
    pub guest_apps: bool,
    /// Members and guests may delete channels (the team's
    /// teamSettings.deleteTopic / teamGuestSettings.deleteTopic, Teams' deleteChannel;
    /// Teams' channel menu offers them Delete channel).
    pub member_delete_channels: bool,
    pub guest_delete_channels: bool,
}

fn read_horizon(c: &serde_json::Value) -> bool {
    c.pointer("/consumptionHorizon/originalArrivalTime")
        .and_then(serde_json::Value::as_i64)
        .is_some_and(|t| t > 0)
}

/// A team's people as Teams counts them (owners + members + guests, less
/// bots, from its membershipSummary).
pub fn people_count(summary: &serde_json::Value) -> u64 {
    let n = |k: &str| {
        summary
            .get(k)
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0)
    };
    (n("adminRoleCount") + n("userRoleCount") + n("guestRoleCount") - n("botCount")).max(0) as u64
}

/// Read Teams' team list (`{csa}/api/v1/teams/users/me/teams`).
pub fn list_teams_from(v: &serde_json::Value) -> Vec<ListTeam> {
    let b = |x: &serde_json::Value, k: &str| {
        x.get(k)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    };
    let s = |x: &serde_json::Value, k: &str| {
        x.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|t| !b(t, "isDeleted"))
        .map(|t| {
            let all: Vec<&serde_json::Value> = t
                .get("channels")
                .and_then(|c| c.as_array())
                .into_iter()
                .flatten()
                .collect();
            let channels: Vec<&serde_json::Value> =
                all.iter().copied().filter(|c| !b(c, "isDeleted")).collect();
            let thread = s(t, "id");
            let channel_of = |c: &&serde_json::Value| ListChannel {
                id: s(c, "id"),
                name: s(c, "displayName"),
                // General's place in the list is the team's
                // isGeneralChannelFavorite (Hide / Show set it there).
                shown: if b(c, "isGeneral") {
                    t.get("isGeneralChannelFavorite")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(true)
                } else {
                    b(c, "isFavorite")
                },
                unread: c.get("isMessageRead").and_then(serde_json::Value::as_bool) == Some(false),
                muted: b(c, "isMuted"),
                general: b(c, "isGeneral"),
                new: !b(c, "isGeneral") && !read_horizon(c),
                description: s(c, "description"),
                notify: crate::api::channels::Notify::from_properties(
                    &s(c, "channelNotificationSettings"),
                    c.get("alerts")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(true),
                )
                .mode,
                owner: s(c, "memberRoleString") == "admin",
                layout: Some(s(c, "modality"))
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| "PostReply".into()),
                // Its last message, else when it was made (Teams shows a
                // new channel as active since then).
                last_active: c
                    .pointer("/lastMessage/composeTime")
                    .and_then(|v| v.as_str())
                    .filter(|t| !t.is_empty())
                    .or_else(|| c.get("creationTime").and_then(|v| v.as_str()))
                    .unwrap_or_default()
                    .to_string(),
                // CSA says channelType 1 for private and shared alike;
                // threadSubType / isShared tell them apart.
                channel_type: match s(c, "threadSubType").as_str() {
                    "SharedChannel" => 2,
                    "PrivateChannel" => 1,
                    _ if b(c, "isShared") => 2,
                    _ => c
                        .get("channelType")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0)
                        .min(1) as u8,
                },
                archived: b(c, "isArchived"),
                // A private or shared channel's own site (Teams names
                // a file's team from it in search).
                site_url: s(c, "sharepointSiteUrl"),
                shared_in: b(c, "isShared")
                    && !s(c, "parentTeamId").is_empty()
                    && s(c, "parentTeamId") != thread,
                recommended: b(c, "isFavoriteByDefault") && !b(c, "isGeneral"),
                read_ms: [
                    "/consumptionHorizon/timeStamp",
                    "/consumptionHorizon/originalArrivalTime",
                ]
                .iter()
                .find_map(|k| {
                    c.pointer(k)
                        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                })
                .unwrap_or(0),
                horizon_ms: c
                    .pointer("/consumptionHorizon/originalArrivalTime")
                    .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                    .unwrap_or(0),
            };
            let mut list: Vec<ListChannel> = channels.iter().map(channel_of).collect();
            let deleted: Vec<ListChannel> = all
                .iter()
                .filter(|c| b(c, "isDeleted"))
                .map(channel_of)
                .collect();
            // General first, then by name (Teams' channel order).
            list.sort_by(|a, b| {
                b.general
                    .cmp(&a.general)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });
            let group = channels
                .iter()
                .map(|c| s(c, "groupId"))
                .find(|g| !g.is_empty())
                .or_else(|| {
                    t.pointer("/teamSiteInformation/groupId")
                        .and_then(|g| g.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_default();
            ListTeam {
                id: if group.is_empty() { s(t, "id") } else { group },
                thread_id: s(t, "id"),
                name: s(t, "displayName"),
                expanded: !b(t, "isCollapsed"),
                archived: b(t, "isArchived"),
                new: !channels.iter().any(|c| read_horizon(c)),
                channels: list,
                deleted_channels: deleted,
                description: s(t, "description"),
                site_url: t
                    .pointer("/teamSiteInformation/sharepointSiteUrl")
                    .and_then(|u| u.as_str())
                    .unwrap_or_default()
                    .to_string(),
                owner: s(t, "memberRoleString") == "admin",
                public: t.get("accessType").and_then(serde_json::Value::as_u64) == Some(3),
                secret: t.get("accessType").and_then(serde_json::Value::as_u64) == Some(2),
                role: Some(s(t, "memberRoleString").to_lowercase())
                    .filter(|r| !r.is_empty())
                    .unwrap_or_else(|| "user".into()),
                people: people_count(
                    t.get("membershipSummary")
                        .unwrap_or(&serde_json::Value::Null),
                ),
                team_type: t
                    .get("teamType")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
                picture_etag: s(t, "pictureETag"),
                favorite: b(t, "isFavorite"),
                member_apps: t
                    .pointer("/teamSettings/installAndUninstallApps")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(true),
                guest_apps: t
                    .pointer("/teamGuestSettings/installAndUninstallApps")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                member_delete_channels: t
                    .pointer("/teamSettings/deleteTopic")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                guest_delete_channels: t
                    .pointer("/teamGuestSettings/deleteTopic")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
            }
        })
        .collect()
}

/// The channels the teams list last read: channel thread → (team name,
/// channel name). Activity names a channel's place from it, as Teams does
/// from its own store, rather than reading the thread (TASK-0728).
#[allow(clippy::type_complexity)]
static LISTED_CHANNELS: Scoped<
    std::sync::RwLock<Option<std::collections::HashMap<String, (String, String)>>>,
> = Scoped::new(|| std::sync::RwLock::new(None));

/// Forget the channels and tags read (signing out or in: they are the
/// account's).
pub(crate) fn forget_account_lists() {
    if let Ok(mut m) = LISTED_CHANNELS.write() {
        *m = None;
    }
    if let Ok(mut t) = MY_TAGS.write() {
        t.clear();
    }
}

/// A channel's team and name as the teams list last read them.
pub fn listed_channel(thread_id: &str) -> Option<(String, String)> {
    LISTED_CHANNELS
        .read()
        .ok()?
        .as_ref()?
        .get(thread_id)
        .cloned()
}

/// Remember the channels of a teams list.
pub fn remember_listed_channels(teams: &[ListTeam]) {
    if let Ok(mut m) = LISTED_CHANNELS.write() {
        let m = m.get_or_insert_with(Default::default);
        for t in teams {
            for c in &t.channels {
                m.insert(c.id.clone(), (t.name.clone(), c.name.clone()));
            }
        }
    }
}

/// Your teams and their channels as Teams' chat list has them.
pub async fn list_teams_csa(client: &TeamsClient) -> Result<Vec<ListTeam>> {
    let token =
        crate::auth::oauth::access_token_for("https://chatsvcagg.teams.microsoft.com/.default")
            .await?;
    let csa = client.csa_base();
    let v: serde_json::Value = client
        .http()
        .get(format!(
            "{csa}/api/v1/teams/users/me/teams?enableMembershipSummary=true"
        ))
        .bearer_auth(&token)
        .send()
        .await?
        .error_for_status()
        .context("Teams list")?
        .json_capped()
        .await?;
    let mut teams = list_teams_from(&v);
    remember_listed_channels(&teams);
    // Teams' order: the order you set (the teamsOrder preference), the rest
    // as the service lists them (a stable sort, as Teams' sortBy).
    let order = teams_order(client, &token, &csa).await.unwrap_or_default();
    apply_teams_order(&mut teams, &order);
    Ok(teams)
}

/// Your team order (`GET {csa}/api/v1/teams/users/me/discover/preferences`,
/// category teamsOrder: [{teamId, order}]), by team thread id.
pub fn teams_order_from(v: &serde_json::Value) -> std::collections::HashMap<String, i64> {
    fn find(v: &serde_json::Value) -> Option<serde_json::Value> {
        match v {
            serde_json::Value::Object(m) => {
                if let Some(t) = m.get("teamsOrder") {
                    return Some(t.clone());
                }
                if m.get("category").and_then(|c| c.as_str()) == Some("teamsOrder") {
                    return m.get("value").cloned();
                }
                m.values().find_map(find)
            }
            serde_json::Value::Array(a) => a.iter().find_map(find),
            _ => None,
        }
    }
    let mut list = find(v).unwrap_or_default();
    if let Some(s) = list.as_str() {
        list = serde_json::from_str(s).unwrap_or_default();
    }
    if let Some(s) = list.get("value").and_then(|x| x.as_str()) {
        list = serde_json::from_str(s).unwrap_or_default();
    }
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| Some((e["teamId"].as_str()?.to_string(), e["order"].as_i64()?)))
        .collect()
}

/// Save your team order as Teams does when you drag a team or use Start
/// reordering (measured on winpc 2026-11-16): `PUT {chatsvc}/v1/users/ME/
/// properties?name=teamsOrder` with `{"teamsOrder": "[{teamId, order}]"}`
/// (a JSON string), every team by thread id from 0.
pub async fn set_teams_order(client: &TeamsClient, thread_ids: &[String]) -> Result<()> {
    let url = format!(
        "{}/v1/users/ME/properties?name=teamsOrder",
        client.chat_service_url()
    );
    client
        .chat_request(reqwest::Method::PUT, &url, &teams_order_body(thread_ids))
        .await?;
    Ok(())
}

pub fn teams_order_body(thread_ids: &[String]) -> serde_json::Value {
    let list: Vec<serde_json::Value> = thread_ids
        .iter()
        .enumerate()
        .map(|(i, t)| serde_json::json!({ "teamId": t, "order": i }))
        .collect();
    serde_json::json!({ "teamsOrder": serde_json::Value::Array(list).to_string() })
}

/// Sort teams by the order you set; teams without one keep their place
/// after them.
pub fn apply_teams_order(teams: &mut [ListTeam], order: &std::collections::HashMap<String, i64>) {
    teams.sort_by_key(|t| {
        order
            .get(&t.thread_id)
            .or_else(|| order.get(&t.id))
            .copied()
            .unwrap_or(i64::MAX)
    });
}

async fn teams_order(
    client: &TeamsClient,
    token: &str,
    csa: &str,
) -> Result<std::collections::HashMap<String, i64>> {
    // Teams keeps it among your user properties (where it writes it, and
    // reads it back as a user preference); the discover preferences are
    // the older copy.
    let url = format!("{}/v1/users/ME/properties", client.chat_service_url());
    if let Ok(r) = client.chat_get(&url).await {
        let props: serde_json::Value = r.json_capped().await.unwrap_or_default();
        if props.get("teamsOrder").is_some() {
            return Ok(teams_order_from(
                &serde_json::json!({ "teamsOrder": props["teamsOrder"] }),
            ));
        }
    }
    let v: serde_json::Value = client
        .http()
        .get(format!("{csa}/api/v1/teams/users/me/discover/preferences"))
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()?
        .json_capped()
        .await?;
    Ok(teams_order_from(&v))
}

/// A team tag, as Teams' @ picker offers it (CSA `tagCards`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TeamTag {
    /// `tagId`, the mention's `mri`.
    pub id: String,
    pub name: String,
    /// `memberCount` ("1 person", "N people").
    pub count: u64,
    /// `currentMemberIsPartOfTag`: a mention of it mentions you.
    pub mine: bool,
}

/// The tags in a CSA `tagCards` reply.
pub fn team_tags_from(v: &serde_json::Value) -> Vec<TeamTag> {
    v.get("tagCards")
        .and_then(|t| t.as_array())
        .into_iter()
        .flatten()
        .filter_map(|t| {
            Some(TeamTag {
                id: t.get("tagId")?.as_str()?.to_string(),
                name: t.get("tagName")?.as_str()?.to_string(),
                count: t
                    .get("memberCount")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
                mine: t
                    .get("currentMemberIsPartOfTag")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect()
}

/// The ids of the tags you are in, from every team whose tags were read
/// (Teams' `currentUserTagIds`: a mention of one of them mentions you).
static MY_TAGS: Scoped<std::sync::RwLock<Vec<String>>> =
    Scoped::new(|| std::sync::RwLock::new(Vec::new()));

/// Whether `id` is a tag you are in (as far as the tags read so far say).
pub fn is_my_tag(id: &str) -> bool {
    MY_TAGS.read().is_ok_and(|t| t.iter().any(|x| x == id))
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
pub(crate) fn note_tags_for_test(tags: &[TeamTag]) {
    note_tags(tags);
}

fn note_tags(tags: &[TeamTag]) {
    if let Ok(mut mine) = MY_TAGS.write() {
        for t in tags {
            mine.retain(|x| x != &t.id);
            if t.mine {
                mine.push(t.id.clone());
            }
        }
    }
}

/// A team's tags (`team_thread_id` is its General channel's thread), as
/// Teams reads them for the @ picker:
/// `GET {csa}/api/v1/teams/{id}/tagCards?tagType=any`.
pub async fn team_tags(client: &TeamsClient, team_thread_id: &str) -> Result<Vec<TeamTag>> {
    let token =
        crate::auth::oauth::access_token_for("https://chatsvcagg.teams.microsoft.com/.default")
            .await?;
    let csa = client.csa_base();
    let v: serde_json::Value = client
        .http()
        .get(format!(
            "{csa}/api/v1/teams/{}/tagCards?tagType=any",
            super::path_segment(team_thread_id)
        ))
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()
        .context("Team tags")?
        .json_capped()
        .await?;
    let tags = team_tags_from(&v);
    note_tags(&tags);
    Ok(tags)
}

/// A tag as Manage team ▸ Tags lists it (CSA `tagCards` / `deletedTags`).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct TagCard {
    pub id: String,
    pub name: String,
    pub description: String,
    pub member_ids: Vec<String>,
    pub count: u64,
    /// You are in it ("Tags assigned to you").
    pub mine: bool,
    /// For edits (`if-match`).
    pub version: u64,
    /// Where it was imported from (empty for tags made in the team).
    pub source: String,
}

/// The tags of a `tagCards` (or `deletedTags`) reply.
pub fn tag_cards_from(v: &serde_json::Value) -> Vec<TagCard> {
    let list = v.get("tagCards").unwrap_or(v);
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let s = |k: &str| {
                t.get(k)
                    .and_then(|x| x.as_str())
                    .unwrap_or_default()
                    .to_string()
            };
            let member_ids: Vec<String> = t
                .get("memberIds")
                .and_then(|m| m.as_array())
                .into_iter()
                .flatten()
                .filter_map(|m| m.as_str().map(str::to_string))
                .collect();
            Some(TagCard {
                id: t.get("tagId")?.as_str()?.to_string(),
                name: s("tagName"),
                description: s("tagDescription"),
                count: t
                    .get("memberCount")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(member_ids.len() as u64),
                member_ids,
                mine: t
                    .get("currentMemberIsPartOfTag")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                version: t
                    .get("version")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
                source: s("tagSource"),
            })
        })
        .collect()
}

/// A team's tags for Manage team ▸ Tags: the live ones, the deleted ones,
/// and whether only owners may change them.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct TagList {
    pub tags: Vec<TagCard>,
    pub deleted: Vec<TagCard>,
    pub only_owners: bool,
}

/// Teams' CSA base for the region and its token.
pub(crate) async fn csa(client: &TeamsClient) -> Result<(String, String)> {
    let token =
        crate::auth::oauth::access_token_for("https://chatsvcagg.teams.microsoft.com/.default")
            .await?;
    let csa = client.csa_base();
    Ok((format!("{csa}/api"), token))
}

/// One CSA tag request; the reply's JSON (null when empty).
async fn csa_tag_request(
    client: &TeamsClient,
    method: reqwest::Method,
    path: &str,
    body: Option<serde_json::Value>,
    if_match: Option<u64>,
) -> Result<serde_json::Value> {
    let (base, token) = csa(client).await?;
    let mut req = client
        .http()
        .request(method, format!("{base}/{path}"))
        .bearer_auth(token);
    if let Some(v) = if_match {
        req = req.header("if-match", v.to_string());
    }
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().await?;
    let status = resp.status();
    let text = resp.text_capped().await.unwrap_or_default();
    if !status.is_success() {
        anyhow::bail!(
            "Tags: {status} {}",
            text.chars().take(200).collect::<String>()
        );
    }
    Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
}

/// Your teams' tag cards, for the To: line's tag search (Teams 26304's
/// getTeamsTagCards: `GET teams/users/me/teams/tagCards?tagType=any&
/// pageSize=500`, tagType any while enableScheduledTags is on): the cards
/// of every team's `teamTagCards[].tagCards`, each with its team's
/// `threadId` and `threadName`.
pub async fn my_tag_cards(client: &TeamsClient) -> Result<Vec<serde_json::Value>> {
    let v = csa_tag_request(
        client,
        reqwest::Method::GET,
        "v1/teams/users/me/teams/tagCards?tagType=any&pageSize=500",
        None,
        None,
    )
    .await?;
    Ok(team_tag_cards(&v))
}

/// The cards of a `teams/users/me/teams/tagCards` reply: each team's
/// `{teamId, teamName, tagCards}`, its id and name put on its cards as
/// `threadId` / `threadName` where they lack them (as Teams' cache does).
pub fn team_tag_cards(v: &serde_json::Value) -> Vec<serde_json::Value> {
    v["teamTagCards"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|t| {
            let cards = t["tagCards"].as_array().cloned().unwrap_or_default();
            // (A card that is not an object is no card; writing a field into it would panic.)
            cards
                .into_iter()
                .filter(serde_json::Value::is_object)
                .map(move |mut c| {
                    for (k, from) in [("threadId", "teamId"), ("threadName", "teamName")] {
                        if c[k].as_str().unwrap_or_default().is_empty()
                            && let Some(x) = t[from].as_str()
                        {
                            c[k] = x.into();
                        }
                    }
                    c
                })
        })
        .collect()
}

/// `GET teams/{team}/tagCards?tagType=any` and `teams/{team}/deletedTags`.
pub async fn tag_list(client: &TeamsClient, team_thread: &str) -> Result<TagList> {
    let v = csa_tag_request(
        client,
        reqwest::Method::GET,
        &format!(
            "v1/teams/{}/tagCards?tagType=any",
            super::path_segment(team_thread)
        ),
        None,
        None,
    )
    .await?;
    let deleted = csa_tag_request(
        client,
        reqwest::Method::GET,
        &format!("v1/teams/{}/deletedTags", super::path_segment(team_thread)),
        None,
        None,
    )
    .await
    .map_or_default(|d| tag_cards_from(&d));
    let tags = tag_cards_from(&v);
    note_tags(
        &tags
            .iter()
            .map(|t| TeamTag {
                id: t.id.clone(),
                name: t.name.clone(),
                count: t.count,
                mine: t.mine,
            })
            .collect::<Vec<_>>(),
    );
    Ok(TagList {
        tags,
        deleted,
        only_owners: v
            .pointer("/teamTagSettings/onlyOwnersCanUpdate")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    })
}

/// A tag's members' MRIs (`GET teams/{team}/tags/{tag}/members?pageSize=200`).
pub async fn tag_members(
    client: &TeamsClient,
    team_thread: &str,
    tag: &str,
) -> Result<Vec<String>> {
    let v = csa_tag_request(
        client,
        reqwest::Method::GET,
        &format!(
            "v1/teams/{}/tags/{}/members?pageSize=200",
            super::path_segment(team_thread),
            super::path_segment(tag)
        ),
        None,
        None,
    )
    .await?;
    Ok(v["members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["memberId"].as_str().map(str::to_string))
        .collect())
}

/// Create a tag (`POST teams/{team}/tags`).
pub async fn create_tag(
    client: &TeamsClient,
    team_thread: &str,
    name: &str,
    description: &str,
    members: &[String],
) -> Result<()> {
    csa_tag_request(
        client,
        reqwest::Method::POST,
        &format!("v1/teams/{}/tags", super::path_segment(team_thread)),
        Some(create_tag_body(team_thread, name, description, members)),
        None,
    )
    .await?;
    Ok(())
}

/// Teams' create body.
pub fn create_tag_body(
    team_thread: &str,
    name: &str,
    description: &str,
    members: &[String],
) -> serde_json::Value {
    serde_json::json!({
        "threadId": team_thread,
        "tagName": name.trim(),
        "tagDescription": description.trim(),
        "memberIds": members,
    })
}

/// Rename / describe a tag (`PATCH {csa}/api/v2/teams/{team}/tags/{tag}`,
/// `if-match` its version; Teams' only v2 tag call).
pub async fn update_tag(
    client: &TeamsClient,
    team_thread: &str,
    tag: &str,
    version: u64,
    name: &str,
    description: &str,
) -> Result<()> {
    let body = serde_json::json!({ "tagName": name.trim(), "tagDescription": description.trim() });
    csa_tag_request(
        client,
        reqwest::Method::PATCH,
        &format!(
            "v2/teams/{}/tags/{}",
            super::path_segment(team_thread),
            super::path_segment(tag)
        ),
        Some(body),
        Some(version),
    )
    .await?;
    Ok(())
}

/// Delete a tag (`DELETE teams/{team}/tags/{tag}`) or restore a deleted one
/// (`POST teams/{team}/tags/{tag}/restore`).
pub async fn delete_tag(
    client: &TeamsClient,
    team_thread: &str,
    tag: &str,
    restore: bool,
) -> Result<()> {
    if restore {
        csa_tag_request(
            client,
            reqwest::Method::POST,
            &format!(
                "v1/teams/{}/tags/{}/restore",
                super::path_segment(team_thread),
                super::path_segment(tag)
            ),
            None,
            None,
        )
        .await?;
    } else {
        csa_tag_request(
            client,
            reqwest::Method::DELETE,
            &format!(
                "v1/teams/{}/tags/{}",
                super::path_segment(team_thread),
                super::path_segment(tag)
            ),
            None,
            None,
        )
        .await?;
    }
    Ok(())
}

/// Add people to a tag (`…/memberTags?tagType=team&action=add`, by tag
/// name) or take them out (`action=delete`, by tag id).
pub async fn change_tag_members(
    client: &TeamsClient,
    team_thread: &str,
    tag_id: &str,
    tag_name: &str,
    members: &[String],
    add: bool,
) -> Result<()> {
    let (action, body) = tag_members_body(tag_id, tag_name, members, add);
    csa_tag_request(
        client,
        reqwest::Method::POST,
        &format!(
            "v1/teams/{}/memberTags?tagType=team&action={action}",
            super::path_segment(team_thread)
        ),
        Some(body),
        None,
    )
    .await?;
    Ok(())
}

/// Teams' memberTags bodies.
pub fn tag_members_body(
    tag_id: &str,
    tag_name: &str,
    members: &[String],
    add: bool,
) -> (&'static str, serde_json::Value) {
    if add {
        (
            "add",
            serde_json::json!({ "memberIds": members, "tagNames": [tag_name] }),
        )
    } else {
        (
            "delete",
            serde_json::json!({ "memberIds": members, "tagIds": [tag_id] }),
        )
    }
}

/// The tags each person has (`POST teams/{team}/memberTags?tagType=any&action=get`).
pub async fn member_tags(
    client: &TeamsClient,
    team_thread: &str,
    mris: &[String],
) -> Result<Vec<(String, Vec<String>)>> {
    if mris.is_empty() {
        return Ok(Vec::new());
    }
    let v = csa_tag_request(
        client,
        reqwest::Method::POST,
        &format!(
            "v1/teams/{}/memberTags?tagType=any&action=get",
            super::path_segment(team_thread)
        ),
        Some(serde_json::json!({ "memberIds": mris })),
        None,
    )
    .await?;
    Ok(member_tags_from(&v))
}

/// Each member's tag names from a memberTags reply.
pub fn member_tags_from(v: &serde_json::Value) -> Vec<(String, Vec<String>)> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["memberId"].as_str()?.to_string();
            let tags = m["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t["tagName"].as_str().map(str::to_string))
                .collect();
            Some((id, tags))
        })
        .collect()
}

/// A team's tag settings (`teams/{team}/tagSettings`): who may change
/// tags, the apps whose automatic tags are switched off, and the version
/// edits need.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct TagSettings {
    pub only_owners: bool,
    pub disallowed_sources: Vec<String>,
    pub version: u64,
}

pub fn tag_settings_from(v: &serde_json::Value) -> TagSettings {
    TagSettings {
        only_owners: v["onlyOwnersCanUpdate"].as_bool().unwrap_or(false),
        disallowed_sources: v["disallowedSources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(str::to_string))
            .collect(),
        version: v["version"].as_u64().unwrap_or(0),
    }
}

/// Read a team's tag settings.
pub async fn tag_settings(client: &TeamsClient, team_thread: &str) -> Result<TagSettings> {
    let v = csa_tag_request(
        client,
        reqwest::Method::GET,
        &format!("v1/teams/{}/tagSettings", super::path_segment(team_thread)),
        None,
        None,
    )
    .await?;
    Ok(tag_settings_from(&v))
}

/// Write them (`PUT …/tagSettings`, `if-match` the version), as Teams does.
pub async fn set_tag_settings(
    client: &TeamsClient,
    team_thread: &str,
    s: &TagSettings,
) -> Result<()> {
    let body = serde_json::json!({ "onlyOwnersCanUpdate": s.only_owners, "disallowedSources": s.disallowed_sources });
    csa_tag_request(
        client,
        reqwest::Method::PUT,
        &format!("v1/teams/{}/tagSettings", super::path_segment(team_thread)),
        Some(body),
        Some(s.version),
    )
    .await?;
    Ok(())
}

/// A tag member's row (Name, Title, Location, Organization), from Graph.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct TagPerson {
    pub mri: String,
    pub name: String,
    pub title: String,
    pub location: String,
    pub organization: String,
    pub mail: String,
}

/// The people behind tag member MRIs.
pub async fn tag_people(client: &TeamsClient, mris: &[String]) -> Vec<TagPerson> {
    let mut out = Vec::new();
    for mri in mris {
        let mut p = TagPerson {
            mri: mri.clone(),
            ..Default::default()
        };
        if let Some(oid) = crate::identity::work_object_id(mri)
            && uuid::Uuid::parse_str(oid).is_ok()
            && let Ok(resp) = client
                .graph_get(&format!("/users/{oid}?$select=displayName,jobTitle,officeLocation,department,mail,userPrincipalName"))
                .await
            && let Ok(u) = resp.json_capped::<serde_json::Value>().await
        {
            let s = |k: &str| u[k].as_str().unwrap_or_default().to_string();
            p.name = s("displayName");
            p.title = s("jobTitle");
            p.location = s("officeLocation");
            p.organization = s("department");
            p.mail = u["mail"].as_str().or_else(|| u["userPrincipalName"].as_str()).unwrap_or_default().to_string();
        }
        out.push(p);
    }
    out
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tag_tests {
    use super::*;

    #[test]
    fn your_teams_tag_cards_are_flattened() {
        let v = serde_json::json!({"teamTagCards": [
            {"teamId": "19:t1@thread.tacv2", "teamName": "T1", "tagCards": [{"tagId": "a", "threadName": "Own"}]},
            {"tagCards": []},
            {"teamId": "19:t2@thread.tacv2", "teamName": "T2", "tagCards": [{"tagId": "b"}, {"tagId": "c"}]}
        ]});
        let cards = team_tag_cards(&v);
        let ids: Vec<&str> = cards.iter().map(|c| c["tagId"].as_str().unwrap()).collect();
        assert_eq!(team_tag_cards(&v).len(), 3);
        assert_eq!(ids, ["a", "b", "c"]);
        // The team's id and name go on its cards, unless they have them.
        assert_eq!(cards[0]["threadName"], "Own");
        assert_eq!(cards[0]["threadId"], "19:t1@thread.tacv2");
        assert_eq!(cards[1]["threadName"], "T2");
        assert!(team_tag_cards(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn a_tag_card_that_is_not_an_object_is_dropped_not_a_panic() {
        let v = serde_json::json!({"teamTagCards": [
            {"teamId": "19:t1@thread.tacv2", "teamName": "T1", "tagCards": [1, "x", null, [], {"tagId": "a"}]}
        ]});
        let cards = team_tag_cards(&v);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["threadId"], "19:t1@thread.tacv2");
    }

    #[test]
    fn tags_are_read_and_written_as_teams() {
        // Teams' reply on Test Team's Tags tab (2026-11-09).
        let v = serde_json::json!({"tagCards":[{"tagId":"tmu3aacUko","tagName":"OST test tag","memberIds":["8:orgid:00000000-0000-4000-8000-000000000001"],"memberCount":1,"tagType":"team","currentMemberIsPartOfTag":true,"scheduledMembers":[],"version":1}],"teamTagSettings":{"onlyOwnersCanUpdate":false,"tagCount":1,"disallowedSources":[],"enableAutomaticTags":null,"automaticTagsNeedsRefresh":true,"version":134},"continuationToken":""});
        let t = tag_cards_from(&v);
        assert_eq!(t.len(), 1);
        assert_eq!(
            (t[0].id.as_str(), t[0].count, t[0].mine, t[0].version),
            ("tmu3aacUko", 1, true, 1)
        );
        assert!(tag_cards_from(&serde_json::json!([])).is_empty());
        let (a, b) = tag_members_body("tmu3aacUko", "OST test tag", &["8:orgid:x".into()], true);
        assert_eq!(
            (a, b.to_string().as_str()),
            (
                "add",
                r#"{"memberIds":["8:orgid:x"],"tagNames":["OST test tag"]}"#
            )
        );
        let (a, b) = tag_members_body("tmu3aacUko", "OST test tag", &["8:orgid:x".into()], false);
        assert_eq!(
            (a, b.to_string().as_str()),
            (
                "delete",
                r#"{"memberIds":["8:orgid:x"],"tagIds":["tmu3aacUko"]}"#
            )
        );
        assert_eq!(create_tag_body("19:t", " A ", "", &[])["tagName"], "A");
        // Teams' memberTags reply on the Members tab.
        let v = serde_json::json!([{"memberId":"8:orgid:00000000-0000-4000-8000-000000000001","tags":[{"tagName":"OST test tag","tagId":"tmu3aacUko"}],"version":0}]);
        assert_eq!(
            member_tags_from(&v),
            vec![(
                "8:orgid:00000000-0000-4000-8000-000000000001".to_string(),
                vec!["OST test tag".to_string()]
            )]
        );
    }
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod list_tests {
    use super::*;

    #[test]
    fn tag_cards_read_as_teams_picker_shows_them() {
        // As Teams read Test Team's tags on winpc.
        let v = serde_json::json!({"tagCards":[{"tagId":"tmu3aacUko","tagName":"OST test tag","memberIds":["8:orgid:00000000-0000-4000-8000-000000000001"],"memberCount":1,"tagType":"team","currentMemberIsPartOfTag":true,"scheduledMembers":[],"version":1}],"continuationToken":""});
        let tags = team_tags_from(&v);
        assert_eq!(
            tags,
            vec![TeamTag {
                id: "tmu3aacUko".into(),
                name: "OST test tag".into(),
                count: 1,
                mine: true
            }]
        );
        note_tags(&tags);
        // (Another id, as the messages tests use this one.)
        let t = TeamTag {
            id: "listTestTag".into(),
            ..tags[0].clone()
        };
        note_tags(std::slice::from_ref(&t));
        assert!(is_my_tag("listTestTag") && !is_my_tag("other"));
        note_tags(&[TeamTag { mine: false, ..t }]);
        assert!(!is_my_tag("listTestTag"));
    }

    #[test]
    fn teams_list_reads_shown_channels_unread_and_new() {
        let v = serde_json::json!([
            {"id": "t1", "displayName": "OST Test Team", "isCollapsed": false, "isArchived": false, "channels": [
                {"id": "c1", "displayName": "General", "groupId": "g1", "isFavorite": true, "isGeneral": true, "isMessageRead": true,
                 "consumptionHorizon": {"originalArrivalTime": 1794089841241i64}},
                {"id": "c2", "displayName": "Hidden one", "isFavorite": false, "isMessageRead": false},
                {"id": "c3", "displayName": "Alpha", "isFavorite": true, "isMessageRead": false}
            ]},
            {"id": "t2", "displayName": "Secure Coast", "isCollapsed": true, "channels": [
                {"id": "c4", "displayName": "General", "isFavorite": true, "isGeneral": true, "isMessageRead": true}
            ]}
        ]);
        let t = list_teams_from(&v);
        assert!(!t[0].new && t[1].new);
        assert_eq!((t[0].id.as_str(), t[0].thread_id.as_str()), ("g1", "t1"));
        assert!(t[0].expanded && !t[1].expanded);
        let names: Vec<&str> = t[0].channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["General", "Alpha", "Hidden one"]);
        assert!(!t[0].channels[2].shown);
        assert!(t[0].channels[1].unread && t[0].channels[1].new);
        assert!(!t[1].channels[0].new);
        // A hidden General: the team's isGeneralChannelFavorite (Teams
        // keeps the channel's isFavorite), as captured after Hide.
        let hidden = serde_json::json!([{"id": "t1", "displayName": "T", "isGeneralChannelFavorite": false, "channels": [
            {"id": "c1", "displayName": "General", "isFavorite": true, "isGeneral": true}]}]);
        assert!(!list_teams_from(&hidden)[0].channels[0].shown);
        // Who may delete channels (CSA's teamSettings.deleteTopic, as read
        // for Test Team on 2026-11-27).
        let perms = serde_json::json!([{"id": "t1", "displayName": "T", "channels": [],
            "teamSettings": {"deleteTopic": true, "createTopic": true}, "teamGuestSettings": {"deleteTopic": false}}]);
        let p = &list_teams_from(&perms)[0];
        assert!(p.member_delete_channels && !p.guest_delete_channels);
        assert!(!t[0].member_delete_channels);
    }

    #[test]
    fn teams_follow_your_order_then_the_service_order() {
        let v = serde_json::json!([
            {"id": "t1", "displayName": "OST Test Team", "channels": []},
            {"id": "t2", "displayName": "Secure Coast", "channels": []},
            {"id": "t3", "displayName": "Another", "channels": []}]);
        let mut t = list_teams_from(&v);
        apply_teams_order(&mut t, &Default::default());
        assert_eq!(
            t.iter().map(|t| t.thread_id.as_str()).collect::<Vec<_>>(),
            vec!["t1", "t2", "t3"]
        );
        let order = teams_order_from(
            &serde_json::json!({"preferences": [{"category": "teamsOrder", "value": "[{\"teamId\":\"t3\",\"order\":0}]"}]}),
        );
        apply_teams_order(&mut t, &order);
        assert_eq!(
            t.iter().map(|t| t.thread_id.as_str()).collect::<Vec<_>>(),
            vec!["t3", "t1", "t2"]
        );
        assert!(teams_order_from(&serde_json::json!({})).is_empty());
        // What Teams writes when you move a team (and reads back).
        let body = teams_order_body(&["t2".into(), "t1".into()]);
        let list: serde_json::Value =
            serde_json::from_str(body["teamsOrder"].as_str().unwrap()).unwrap();
        assert_eq!(
            list,
            serde_json::json!([{"teamId": "t2", "order": 0}, {"teamId": "t1", "order": 1}])
        );
        let back = teams_order_from(&body);
        assert_eq!(back.get("t2"), Some(&0));
        assert_eq!(back.get("t1"), Some(&1));
    }

    #[test]
    fn people_role_and_type_as_your_teams_page_shows_them() {
        // Test Team's membershipSummary as CSA gave it: one owner, three
        // bots (counted as users); Teams shows "1 people".
        let v = serde_json::json!([{"id": "t1", "displayName": "OST Test Team", "memberRoleString": "admin", "teamType": 0,
            "membershipSummary": {"botCount": 3, "mutedMembersCount": 0, "totalMemberCount": 4, "adminRoleCount": 1, "userRoleCount": 3},
            "channels": []},
            {"id": "t2", "displayName": "Secure Coast", "memberRoleString": "User", "accessType": 3,
            "membershipSummary": {"botCount": 0, "adminRoleCount": 2, "userRoleCount": 2, "guestRoleCount": 1}, "channels": []}]);
        let t = list_teams_from(&v);
        assert_eq!(
            (t[0].people, t[0].role.as_str(), t[0].team_type),
            (1, "admin", 0)
        );
        assert_eq!(
            (t[1].people, t[1].role.as_str(), t[1].public),
            (5, "user", true)
        );
        assert_eq!(
            people_count(&serde_json::json!({"botCount": 5, "adminRoleCount": 1})),
            0
        );
    }
}

#[cfg(test)]
#[path = "teams_net_tests.rs"]
mod net_tests;

#[cfg(test)]
#[path = "teams_tag_cards_tests.rs"]
mod tag_cards_tests;
