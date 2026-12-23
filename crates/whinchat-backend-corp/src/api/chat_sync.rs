// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Meeting chats' kinds (a town hall's "Event group", a meeting's
//! "Planning group") as Teams learns them: from its chat sync, not from
//! each meeting's thread.
//!
//! The chat service's chat list leaves `meetingChatType` out of a chat's
//! threadProperties. Teams (bundles 26304, shared worker) takes it from its
//! CSA start-up sync instead: `GET {csa}/api/v3/teams/users/me?…`
//! (`startupclean`) once, then `GET {csa}/api/v3/teams/users/me/updates?…`
//! with the `x-ms-synctoken` it was handed (`startupdelta`). Each chat in
//! it carries `meetingChatType` ("backroom", "lobby") and
//! `meetingInformation.templateDetails`, which Teams copies into the
//! chat's threadProperties (`W.meetingChatType = j.meetingChatType`). On
//! testpc1 (2026-11-27) a restarted Teams read only the `updates` call and
//! no meeting thread at all.
//!
//! The clean sync is partial (`metadata.hasMoreChats`): for test-account1
//! (2026-11-27) it held 269 of the 373 chats the chat service lists, and
//! its 7 backrooms; of the 66 listed meeting chats it left out, none of
//! the 63 whose threads answered was a backroom. Teams' later
//! `GET {csa}/api/v1/teams/users/me/nonrecentchats?skipNonRecentMeeting=…`
//! added one chat, so the app doesn't read it.
//!
//! The app does the same: one clean sync per session, then a delta, only when
//! the chat list shows a titled meeting chat no sync has been asked about
//! yet (a new one), at most once a minute. A chat a sync left out stays
//! unnamed (its plain title) rather than being asked about again. A
//! refused sync is remembered: nothing is asked again before its
//! `Retry-After`, or a backoff (5 s doubling to 5 min) when it gave none.

use crate::instance::Scoped;
use crate::net::Capped as _;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use anyhow::Result;

use super::client::TeamsClient;

/// The meeting template ids of a town hall and of a webinar.
pub(crate) const WEBINAR_TEMPLATE: &str = "firstparty_d892ef44-003e-480c-9929-07349265a2e2";
pub(crate) const TOWNHALL_TEMPLATE: &str = "firstparty_21f91ef7-6265-4064-b78b-41ab66889d90";

/// Teams' start-up sync query (getStartupDataCommon for v3).
const QUERY: &str = "isPrefetch=false&enableMembershipSummary=true\
&supportsAdditionalSystemGeneratedFolders=true&supportsSliceItems=true\
&enableEngageCommunities=true";

/// The shortest time between two delta syncs.
const DELTA_EVERY: Duration = Duration::from_secs(60);
/// How long the communities a sync named stand before the list asks
/// again (Teams' engageCommunitySyncIntervalInMs, 600000 in production).
const COMMUNITIES_EVERY: Duration = Duration::from_secs(600);
/// The first wait after a refused sync that named no `Retry-After`.
const BACKOFF_FIRST: Duration = Duration::from_secs(5);
/// The longest wait after refused syncs.
const BACKOFF_MAX: Duration = Duration::from_secs(300);

/// What the syncs said so far.
#[derive(Default)]
struct SyncState {
    /// Chat id → backroom kind ("event", "meeting" or "") for every chat
    /// a sync named.
    kinds: HashMap<String, String>,
    /// Meeting chat id → its members' MRIs (lowercase), as the last sync
    /// that named it listed them (Teams keeps a chat's `members` from its
    /// sync and names it from them).
    members: HashMap<String, Vec<String>>,
    /// The roster version each meeting chat's members were kept at (as
    /// the chat list gave it), and the chats whose roster changed since:
    /// a sync is due for them, so joiners become searchable and leavers
    /// stop matching.
    member_versions: HashMap<String, String>,
    stale_rosters: HashMap<String, String>,
    /// The chats wanted when a sync answered: one it left out isn't
    /// asked about again (only a chat that turns up later is).
    asked: HashSet<String>,
    /// The token the last sync handed out, for the next delta.
    token: Option<String>,
    /// When the last sync answered.
    synced_at: Option<Instant>,
    /// Nothing is asked before this (a refused sync's wait).
    retry_at: Option<Instant>,
    /// Refused syncs in a row.
    failures: u32,
    /// Syncs asked for this session (for the start-up log).
    requests: u32,
    /// The Viva Engage communities you belong to, by thread id, once a
    /// sync named them, and when that was.
    communities: Option<HashMap<String, Community>>,
    communities_at: Option<Instant>,
}

/// A Viva Engage community you belong to, as Teams' chat list lists it
/// under Communities: the sync's `engageCommunities` (Teams 26304 keeps
/// them as `EngageCommunity` conversations; read for test-account1 on
/// 2026-11-29).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Community {
    /// Its conversation id, `19:{communityId}@EngageCommunity`.
    pub id: String,
    /// Viva Engage's group id (base64 of `{"_type":"Group","id":…}`), which
    /// its community page is addressed by.
    pub community_id: String,
    pub name: String,
    /// Its Microsoft 365 group.
    pub group_id: String,
    pub official: bool,
    pub admin: bool,
    pub all_company: bool,
    /// Its picture's address (`{width}x{height}` to fill in, Viva Engage's
    /// sign-in needed); empty for the default picture, where Teams shows
    /// the initials.
    pub picture: String,
    /// Its last activity (ISO time) and the same in milliseconds, for
    /// Teams' Most recent order.
    pub last: String,
    pub last_ms: i64,
    /// Activity since you last read it (its last message's arrival after
    /// your consumption horizon).
    pub unread: bool,
}

/// The communities in a sync's reply, and the ids it says were deleted.
pub(crate) fn communities_from(v: &serde_json::Value) -> (Vec<Community>, Vec<String>) {
    let s = |c: &serde_json::Value, k: &str| {
        c.get(k)
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let b = |c: &serde_json::Value, k: &str| {
        c.get(k)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    };
    let mut out = Vec::new();
    let mut gone = Vec::new();
    for c in v
        .get("engageCommunities")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
    {
        let id = s(c, "id");
        if id.is_empty() {
            continue;
        }
        if b(c, "isDeleted") {
            gone.push(id);
            continue;
        }
        let last = c
            .pointer("/lastMessage/originalArrivalTime")
            .and_then(|t| t.as_str())
            .unwrap_or_default()
            .to_string();
        let last_ms = crate::clock::parse_instant(&last).map_or(0, crate::clock::millis);
        let horizon = c
            .pointer("/consumptionHorizon/originalArrivalTime")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0);
        let picture = c
            .get("picture")
            .and_then(|p| p.as_str())
            .filter(|p| !p.is_empty())
            .or_else(|| {
                c.get("pictureRequiresAuthentication")
                    .and_then(|p| p.as_str())
            })
            .unwrap_or_default();
        out.push(Community {
            community_id: Some(s(c, "communityId"))
                .filter(|i| !i.is_empty())
                .unwrap_or_else(|| {
                    id.trim_start_matches("19:")
                        .trim_end_matches("@EngageCommunity")
                        .to_string()
                }),
            name: s(c, "displayName"),
            group_id: s(c, "officeUnifiedGroupId"),
            official: b(c, "isOfficial"),
            admin: b(c, "isAdmin"),
            all_company: b(c, "isAllCompany"),
            // Viva Engage's stand-in picture: Teams draws the initials.
            picture: if picture.ends_with("/group_profile.png") {
                String::new()
            } else {
                picture.to_string()
            },
            unread: last_ms > 0 && last_ms > horizon,
            last,
            last_ms,
            id,
        });
    }
    (out, gone)
}

/// Keep a sync's communities: a clean sync names them all, a delta only
/// the ones that changed.
fn absorb_communities(s: &mut SyncState, v: &serde_json::Value, delta: bool, now: Instant) {
    let (found, gone) = communities_from(v);
    let have = s.communities.get_or_insert_with(HashMap::new);
    if !delta {
        have.clear();
    }
    for c in found {
        have.insert(c.id.clone(), c);
    }
    for id in gone {
        have.remove(&id);
    }
    s.communities_at = Some(now);
}

/// The communities kept, newest activity first (Teams' Most recent).
fn communities_list(s: &SyncState) -> Vec<Community> {
    let mut list: Vec<Community> = s
        .communities
        .as_ref()
        .map_or_default(|m| m.values().cloned().collect());
    list.sort_by(|a, b| b.last_ms.cmp(&a.last_ms).then_with(|| a.name.cmp(&b.name)));
    list
}

/// Counts the forgets: a sync that began before one is the old account's
/// and keeps nothing.
static GENERATION: Scoped<std::sync::atomic::AtomicU64> =
    Scoped::new(|| std::sync::atomic::AtomicU64::new(0));

static STATE: Scoped<std::sync::Mutex<Option<SyncState>>> =
    Scoped::new(|| std::sync::Mutex::new(None));

/// Forget what the syncs kept (signing out or in: the chats, their
/// members and the delta token are the account's).
pub(crate) fn forget() {
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    *STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// One sync at a time: list reads that overlap wait for the one in flight.
static IN_FLIGHT: Scoped<tokio::sync::Mutex<()>> =
    Scoped::new(|| tokio::sync::Mutex::const_new(()));

fn with_state<T>(f: impl FnOnce(&mut SyncState) -> T) -> T {
    f(STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(Default::default))
}

/// A sync's meeting chats' members (each chat's `members[].mri`,
/// lowercase), by chat id.
pub(crate) fn members_from(v: &serde_json::Value) -> HashMap<String, Vec<String>> {
    v.get("chats")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
        .filter(|c| c.get("chatType").and_then(|t| t.as_str()) == Some("meeting"))
        .filter_map(|c| {
            let id = c.get("id")?.as_str()?.to_string();
            let members: Vec<String> = c
                .get("members")?
                .as_array()?
                .iter()
                .filter_map(|m| m.get("mri").or_else(|| m.get("id"))?.as_str())
                .map(str::to_ascii_lowercase)
                .collect();
            Some((id, members))
        })
        .collect()
}

/// The chat list's roster versions of meeting chats (id, version): a chat
/// whose members a sync gave at another version makes the next sync due.
pub(crate) fn note_meeting_rosters(versions: impl IntoIterator<Item = (String, String)>) {
    with_state(|s| note_rosters(s, versions));
}

fn note_rosters(s: &mut SyncState, versions: impl IntoIterator<Item = (String, String)>) {
    for (id, v) in versions {
        if !s.members.contains_key(&id) {
            continue;
        }
        match s.member_versions.get(&id) {
            None => {
                s.member_versions.insert(id, v);
            }
            Some(old) if *old != v => {
                s.stale_rosters.insert(id, v);
            }
            Some(_) => {}
        }
    }
}

/// The members the syncs so far listed for these meeting chats (chats no
/// sync named aren't in the map).
pub(crate) fn synced_members<'a>(
    ids: impl IntoIterator<Item = &'a str>,
) -> HashMap<String, Vec<String>> {
    with_state(|s| {
        ids.into_iter()
            .filter_map(|id| Some((id.to_string(), s.members.get(id)?.clone())))
            .collect()
    })
}

/// A sync's chats as chat id → backroom kind, and its next sync token.
pub(crate) fn kinds_from(v: &serde_json::Value) -> (HashMap<String, String>, Option<String>) {
    let kinds = v
        .get("chats")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let id = c.get("id")?.as_str()?.to_string();
            let mut props = HashMap::new();
            if let Some(t) = c.get("meetingChatType") {
                props.insert("meetingChatType".to_string(), t.clone());
            }
            if let Some(m) = c.get("meetingInformation") {
                props.insert("meeting".to_string(), m.clone());
            }
            Some((id, super::chat::backroom_kind(&props).to_string()))
        })
        .collect();
    let token = v
        .pointer("/metadata/syncToken")
        .and_then(|t| t.as_str())
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    (kinds, token)
}

/// The wait before asking again after `failures` refused syncs in a row,
/// the last one asking for `retry_after`.
fn backoff(failures: u32, retry_after: Option<Duration>) -> Duration {
    retry_after.unwrap_or_else(|| {
        BACKOFF_FIRST
            .saturating_mul(1u32 << failures.saturating_sub(1).min(16))
            .min(BACKOFF_MAX)
    })
}

/// Whether a sync is due for these titled meeting chats: one of them no
/// sync has been asked about yet, no refused sync's wait is running, and
/// the last sync is a minute old.
fn due(s: &SyncState, wanted: &[String], now: Instant) -> bool {
    if wanted
        .iter()
        .all(|id| s.kinds.contains_key(id) || s.asked.contains(id))
        && s.stale_rosters.is_empty()
    {
        return false;
    }
    if s.retry_at.is_some_and(|at| now < at) {
        return false;
    }
    s.synced_at.is_none_or(|at| now >= at + DELTA_EVERY)
}

async fn sync(client: &TeamsClient, token: Option<&str>) -> Result<serde_json::Value> {
    let (base, aad) = super::teams::csa(client).await?;
    let url = match token {
        Some(_) => format!("{base}/v3/teams/users/me/updates?{QUERY}"),
        None => format!("{base}/v3/teams/users/me?{QUERY}"),
    };
    let mut req = client.http().get(&url).bearer_auth(aad);
    if let Some(t) = token {
        req = req.header("x-ms-synctoken", t);
    }
    let resp = req.send().await?;
    let status = resp.status();
    if !status.is_success() {
        let retry_after = super::client::retry_after(resp.headers());
        let body = resp.text_capped().await.unwrap_or_default();
        return Err(super::client::HttpError {
            status: status.as_u16(),
            url: url.split('?').next().unwrap_or_default().to_string(),
            body: body.chars().take(200).collect(),
            retry_after,
        }
        .into());
    }
    resp.json_capped().await
}

/// The backroom kind of each of `wanted` (titled meeting chats) that a
/// sync named; a chat no sync named yet isn't in the map. Syncs only when
/// [`due`].
pub(crate) async fn meeting_kinds(
    client: &TeamsClient,
    wanted: &[String],
) -> HashMap<String, String> {
    let pick = |s: &mut SyncState| {
        wanted
            .iter()
            .filter_map(|id| Some((id.clone(), s.kinds.get(id)?.clone())))
            .collect::<HashMap<_, _>>()
    };
    if !with_state(|s| due(s, wanted, Instant::now())) {
        return with_state(pick);
    }
    let _one = IN_FLIGHT.lock().await;
    // (Another list read may have synced while this one waited.)
    let Some(token) = with_state(|s| {
        due(s, wanted, Instant::now()).then(|| {
            s.requests += 1;
            s.token.clone()
        })
    }) else {
        return with_state(pick);
    };
    let delta = token.is_some();
    let started = GENERATION.load(std::sync::atomic::Ordering::SeqCst);
    let answer = sync(client, token.as_deref()).await;
    with_state(|s| {
        // Forgotten meanwhile (signed out or in): the old account's answer.
        if GENERATION.load(std::sync::atomic::Ordering::SeqCst) != started {
            return HashMap::new();
        }
        let now = Instant::now();
        match answer {
            Ok(v) => {
                let (kinds, next) = kinds_from(&v);
                absorb_communities(s, &v, delta, now);
                s.members.extend(members_from(&v));
                // (A changed roster the delta left out keeps its old
                // members; it isn't asked about again until it changes.)
                let stale = std::mem::take(&mut s.stale_rosters);
                s.member_versions.extend(stale);
                let (chats, backrooms) = (
                    kinds.len(),
                    kinds.values().filter(|k| !k.is_empty()).count(),
                );
                s.kinds.extend(kinds);
                s.asked.extend(wanted.iter().cloned());
                let left_out = wanted.iter().filter(|id| !s.kinds.contains_key(*id));
                tracing::info!(
                    delta,
                    chats,
                    backrooms,
                    wanted = wanted.len(),
                    left_out = left_out.count(),
                    requests = s.requests,
                    "chat sync read (meeting chat kinds)"
                );
                if next.is_some() {
                    s.token = next;
                }
                s.synced_at = Some(now);
                s.retry_at = None;
                s.failures = 0;
            }
            Err(e) => {
                s.failures += 1;
                let retry_after = e
                    .chain()
                    .find_map(|c| c.downcast_ref::<super::client::HttpError>())
                    .and_then(|h| h.retry_after);
                let wait = backoff(s.failures, retry_after);
                tracing::warn!(
                    delta,
                    wait_s = wait.as_secs(),
                    "chat sync failed, not asked again before the wait: {e:#}"
                );
                s.retry_at = Some(now + wait);
            }
        }
        pick(s)
    })
}

/// Whether the communities are due again: never named, or named longer
/// ago than `COMMUNITIES_EVERY`, and no refused sync's wait is running.
fn communities_due(s: &SyncState, now: Instant) -> bool {
    if s.retry_at.is_some_and(|at| now < at) {
        return false;
    }
    s.communities_at
        .is_none_or(|at| now >= at + COMMUNITIES_EVERY)
}

/// The Viva Engage communities you belong to, as Teams' Communities section
/// lists them (newest activity first). They come with the chat sync: the
/// first call reads Teams' clean sync, later ones a delta at most every
/// ten minutes; in between, and after a refused sync, the ones known.
pub async fn engage_communities(client: &TeamsClient) -> Result<Vec<Community>> {
    if !with_state(|s| communities_due(s, Instant::now())) {
        return Ok(with_state(|s| communities_list(s)));
    }
    let _one = IN_FLIGHT.lock().await;
    let Some(token) = with_state(|s| {
        communities_due(s, Instant::now()).then(|| {
            s.requests += 1;
            s.token.clone()
        })
    }) else {
        return Ok(with_state(|s| communities_list(s)));
    };
    let delta = token.is_some();
    let started = GENERATION.load(std::sync::atomic::Ordering::SeqCst);
    let answer = sync(client, token.as_deref()).await;
    with_state(|s| {
        // Forgotten meanwhile (signed out or in): the old account's answer.
        if GENERATION.load(std::sync::atomic::Ordering::SeqCst) != started {
            return Ok(Vec::new());
        }
        let now = Instant::now();
        match answer {
            Ok(v) => {
                let (kinds, next) = kinds_from(&v);
                absorb_communities(s, &v, delta, now);
                s.members.extend(members_from(&v));
                s.kinds.extend(kinds);
                if next.is_some() {
                    s.token = next;
                }
                s.synced_at = Some(now);
                s.retry_at = None;
                s.failures = 0;
                tracing::info!(
                    delta,
                    communities = s
                        .communities
                        .as_ref()
                        .map_or(0, std::collections::HashMap::len),
                    requests = s.requests,
                    "chat sync read (communities)"
                );
                Ok(communities_list(s))
            }
            Err(e) => {
                s.failures += 1;
                let retry_after = e
                    .chain()
                    .find_map(|c| c.downcast_ref::<super::client::HttpError>())
                    .and_then(|h| h.retry_after);
                s.retry_at = Some(now + backoff(s.failures, retry_after));
                if s.communities.is_some() {
                    tracing::warn!(delta, "chat sync failed, communities kept: {e:#}");
                    Ok(communities_list(s))
                } else {
                    Err(e)
                }
            }
        }
    })
}

/// Mark a community read as Teams does when you pick it in the list
/// (shared worker 26304 `markAsReadEngageCommunity`): the kept community
/// is read at once (Teams sets its horizon to now), then
/// `POST {csa}/v1/teams/users/me/EngageCommunity/MarkAsRead?communityId=
/// {conversation id}` with no body. Returns the list as it now stands.
pub async fn mark_community_read(client: &TeamsClient, id: &str) -> Result<Vec<Community>> {
    with_state(|s| {
        if let Some(c) = s.communities.as_mut().and_then(|m| m.get_mut(id)) {
            c.unread = false;
        }
    });
    let (base, aad) = super::teams::csa(client).await?;
    let url = mark_read_url(&base, id);
    let resp = client
        .http()
        .post(&url)
        .bearer_auth(aad)
        .header("Content-Type", "application/json")
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        anyhow::bail!("Marking the community read failed: HTTP {status}");
    }
    Ok(with_state(|s| communities_list(s)))
}

fn mark_read_url(base: &str, id: &str) -> String {
    community_url(base, "MarkAsRead", id)
}

/// `{csa}/v1/teams/users/me/EngageCommunity/{op}?communityId={id}`, as
/// Teams' CSA transport addresses a community (26304: `MarkAsRead`,
/// Unfollow, Leave, Delete, Get).
fn community_url(base: &str, op: &str, id: &str) -> String {
    format!(
        "{base}/v1/teams/users/me/EngageCommunity/{op}?communityId={}",
        url::form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>()
    )
}

/// A community's ··· Hide or Leave (Teams desktop 26304's
/// unfollowEngageCommunity and leaveEngageCommunity): `POST {csa}/v1/
/// teams/users/me/EngageCommunity/Unfollow` (Hide) or `…/Leave`
/// `?communityId={conversation id}` with no body; Teams then drops the
/// community from its list (isDeleted), as the app does here. Returns the list
/// as it now stands.
pub async fn community_unfollow_or_leave(
    client: &TeamsClient,
    id: &str,
    leave: bool,
) -> Result<Vec<Community>> {
    let (base, aad) = super::teams::csa(client).await?;
    let url = community_url(&base, if leave { "Leave" } else { "Unfollow" }, id);
    let resp = client
        .http()
        .post(&url)
        .bearer_auth(aad)
        .header("Content-Type", "application/json")
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        anyhow::bail!(
            "{} the community failed: HTTP {status}",
            if leave { "Leaving" } else { "Hiding" }
        );
    }
    with_state(|s| {
        if let Some(m) = s.communities.as_mut() {
            m.remove(id);
        }
    });
    Ok(with_state(|s| communities_list(s)))
}

/// Viva Engage's app in Teams (its entity links).
const ENGAGE_APP: &str = "683f3525-d193-4a67-8d91-22093beab1ca";

/// A community's link, as its ··· Copy link puts it on the clipboard
/// (Teams desktop 26304, 2026-12-11): Viva Engage's entity link, its
/// context naming the conversation and the group's "all" page.
/// `community_id` is the group id (`Community::community_id`).
pub fn community_link(id: &str, community_id: &str) -> String {
    let q = |s: &str| serde_json::Value::from(s).to_string();
    let sub = format!(
        "{{\"deepLinkType\":\"crossapp\",\"path\":{},\"communityId\":{}}}",
        q(&format!("groups/{community_id}/all")),
        q(id)
    );
    let context = format!(
        "{{\"contextType\":\"engageCommunity\",\"internalId\":{},\"subEntityId\":{}}}",
        q(id),
        q(&sub)
    );
    format!(
        "https://teams.microsoft.com/l/entity/{ENGAGE_APP}?context={}",
        super::path_segment(&context)
    )
}

/// The text of a community's copied link (its HTML's anchor).
pub fn community_link_text(name: &str) -> String {
    format!("{name} | Community | Microsoft Teams")
}

/// The communities as kept now (no sync).
pub fn known_communities() -> Vec<Community> {
    with_state(|s| communities_list(s))
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    #[test]
    fn mark_read_names_the_conversation() {
        assert_eq!(
            mark_read_url(
                "https://teams.microsoft.com/api/csa/amer/api",
                "19:eyJf@EngageCommunity"
            ),
            "https://teams.microsoft.com/api/csa/amer/api/v1/teams/users/me/EngageCommunity/MarkAsRead?communityId=19%3AeyJf%40EngageCommunity"
        );
    }

    #[test]
    fn hide_and_leave_name_the_conversation() {
        let base = "https://teams.microsoft.com/api/csa/amer/api";
        assert_eq!(
            community_url(base, "Unfollow", "19:eyJf@EngageCommunity"),
            "https://teams.microsoft.com/api/csa/amer/api/v1/teams/users/me/EngageCommunity/Unfollow?communityId=19%3AeyJf%40EngageCommunity"
        );
        assert_eq!(
            community_url(base, "Leave", "19:eyJf@EngageCommunity"),
            "https://teams.microsoft.com/api/csa/amer/api/v1/teams/users/me/EngageCommunity/Leave?communityId=19%3AeyJf%40EngageCommunity"
        );
    }

    #[test]
    fn a_community_link_is_teams_own() {
        // Test Community's Copy link on Teams desktop 26304
        // (Test 2, 2026-12-11).
        let g = "eyJfdHlwZSI6Ikdyb3VwIiwiaWQiOiIyMTA0Nzg1Mzg4MTU4OTc2In0";
        assert_eq!(
            community_link(&format!("19:{g}@EngageCommunity"), g),
            "https://teams.microsoft.com/l/entity/683f3525-d193-4a67-8d91-22093beab1ca?context=%7B%22contextType%22%3A%22engageCommunity%22%2C%22internalId%22%3A%2219%3AeyJfdHlwZSI6Ikdyb3VwIiwiaWQiOiIyMTA0Nzg1Mzg4MTU4OTc2In0%40EngageCommunity%22%2C%22subEntityId%22%3A%22%7B%5C%22deepLinkType%5C%22%3A%5C%22crossapp%5C%22%2C%5C%22path%5C%22%3A%5C%22groups%2FeyJfdHlwZSI6Ikdyb3VwIiwiaWQiOiIyMTA0Nzg1Mzg4MTU4OTc2In0%2Fall%5C%22%2C%5C%22communityId%5C%22%3A%5C%2219%3AeyJfdHlwZSI6Ikdyb3VwIiwiaWQiOiIyMTA0Nzg1Mzg4MTU4OTc2In0%40EngageCommunity%5C%22%7D%22%7D"
        );
        assert_eq!(
            community_link_text("OST Test Community"),
            "OST Test Community | Community | Microsoft Teams"
        );
    }

    #[test]
    fn a_sync_names_your_communities() {
        // test-account1's clean sync (2026-11-29), trimmed.
        let v = serde_json::json!({"engageCommunities": [
            {"communityId": "eyJfdHlwZSI6Ikdyb3VwIiwiaWQiOiIyMTA0Nzg1Mzg4MTU4OTc2In0",
             "consumptionHorizon": {"clientMessageId": "0", "originalArrivalTime": 1796017046000_i64, "timeStamp": 1796017046000_i64},
             "displayName": "OST Test Community",
             "id": "19:eyJfdHlwZSI6Ikdyb3VwIiwiaWQiOiIyMTA0Nzg1Mzg4MTU4OTc2In0@EngageCommunity",
             "isAdmin": false, "isAllCompany": false, "isDeleted": false, "isOfficial": false,
             "lastMessage": {"originalArrivalTime": "2026-11-15T22:45:57.5770000+00:00", "previewText": ""},
             "officeUnifiedGroupId": "00000000-0000-4000-8000-000000000026",
             "picture": null,
             "pictureRequiresAuthentication": "https://www.yammer.com/mugshot/images/redirect/{width}x{height}/group_profile.png",
             "threadType": "EngageCommunity"},
            {"id": "19:new@EngageCommunity", "communityId": "new", "displayName": "Newer",
             "lastMessage": {"originalArrivalTime": "2026-11-28T10:00:00.0000000+00:00"},
             "pictureRequiresAuthentication": "https://www.yammer.com/mugshot/images/redirect/{width}x{height}/abc.png"},
            {"id": "19:gone@EngageCommunity", "isDeleted": true}
        ]});
        let (found, gone) = communities_from(&v);
        assert_eq!(gone, ["19:gone@EngageCommunity"]);
        assert_eq!(found.len(), 2);
        let c = &found[0];
        assert_eq!(c.name, "OST Test Community");
        assert_eq!(
            c.community_id,
            "eyJfdHlwZSI6Ikdyb3VwIiwiaWQiOiIyMTA0Nzg1Mzg4MTU4OTc2In0"
        );
        assert_eq!(c.group_id, "00000000-0000-4000-8000-000000000026");
        // The stand-in picture: initials.
        assert_eq!(c.picture, "");
        assert!(c.last_ms > 0);
        // Read since (the horizon is after the last activity).
        assert!(!c.unread);
        assert!(found[1].unread);
        assert!(found[1].picture.ends_with("/abc.png"));

        // Kept by id, newest first; a delta changes only what it names.
        let mut s = SyncState::default();
        let now = Instant::now();
        assert!(communities_due(&s, now));
        absorb_communities(&mut s, &v, false, now);
        assert_eq!(
            communities_list(&s)
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["Newer", "OST Test Community"]
        );
        assert!(!communities_due(&s, now + Duration::from_secs(60)));
        assert!(communities_due(&s, now + COMMUNITIES_EVERY));
        let delta = serde_json::json!({"engageCommunities": [{"id": "19:new@EngageCommunity", "isDeleted": true}]});
        absorb_communities(&mut s, &delta, true, now);
        assert_eq!(
            communities_list(&s)
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["OST Test Community"]
        );
        // A clean sync starts over.
        absorb_communities(
            &mut s,
            &serde_json::json!({"engageCommunities": []}),
            false,
            now,
        );
        assert!(communities_list(&s).is_empty());
        // A refused sync's wait holds them back.
        s.communities_at = None;
        s.retry_at = Some(now + Duration::from_secs(30));
        assert!(!communities_due(&s, now));
    }

    #[test]
    fn a_sync_names_backrooms_by_their_template() {
        let v = serde_json::json!({
            "chats": [
                {"id": "19:meeting_a@thread.v2", "chatType": "meeting", "meetingChatType": "backroom",
                 "meetingInformation": {"templateDetails": {"id": TOWNHALL_TEMPLATE}}},
                {"id": "19:meeting_b@thread.v2", "chatType": "meeting", "meetingChatType": "backroom",
                 "meetingInformation": {"subject": "Plan"}},
                {"id": "19:meeting_c@thread.v2", "chatType": "meeting", "meetingChatType": "lobby"},
                {"id": "19:meeting_d@thread.v2", "chatType": "meeting", "meetingInformation": null},
                {"id": "19:x@thread.v2", "chatType": "chat"}
            ],
            "metadata": {"syncToken": "tok", "isPartialData": true}
        });
        let (kinds, token) = kinds_from(&v);
        assert_eq!(kinds["19:meeting_a@thread.v2"], "event");
        assert_eq!(kinds["19:meeting_b@thread.v2"], "meeting");
        assert_eq!(kinds["19:meeting_c@thread.v2"], "");
        assert_eq!(kinds["19:meeting_d@thread.v2"], "");
        assert_eq!(kinds["19:x@thread.v2"], "");
        assert_eq!(token.as_deref(), Some("tok"));
        let members = members_from(&serde_json::json!({"chats": [
            {"id": "19:meeting_a@thread.v2", "chatType": "meeting",
             "members": [{"mri": "8:orgid:A", "role": "Admin"}, {"mri": "8:orgid:b", "role": "User"}]},
            {"id": "19:x@thread.v2", "chatType": "chat", "members": [{"mri": "8:orgid:c"}]}
        ]}));
        assert_eq!(members.len(), 1);
        assert_eq!(
            members["19:meeting_a@thread.v2"],
            ["8:orgid:a", "8:orgid:b"]
        );
        let (_, none) =
            kinds_from(&serde_json::json!({"chats": [], "metadata": {"syncToken": ""}}));
        assert_eq!(none, None);
    }

    #[test]
    fn syncs_are_paced_and_refusals_remembered() {
        let now = Instant::now();
        let wanted = vec!["19:meeting_new@thread.v2".to_string()];
        let mut s = SyncState::default();
        // Never synced: due.
        assert!(due(&s, &wanted, now));
        // Everything wanted known: nothing asked.
        s.kinds.insert(wanted[0].clone(), String::new());
        assert!(!due(&s, &wanted, now));
        s.kinds.clear();
        // A chat a sync was asked about and left out: not asked again.
        s.asked.insert(wanted[0].clone());
        s.synced_at = Some(now);
        assert!(!due(&s, &wanted, now + DELTA_EVERY * 10));
        s.asked.clear();
        // Synced moments ago: the next sync waits a minute (with a token
        // or without one, so a clean sync that named no token isn't asked
        // again on every list read).
        assert!(!due(&s, &wanted, now + Duration::from_secs(10)));
        s.token = Some("t".into());
        assert!(!due(&s, &wanted, now + Duration::from_secs(10)));
        assert!(due(&s, &wanted, now + DELTA_EVERY));
        // A meeting chat's roster changed since its members were kept: a
        // sync is due again (paced the same way).
        s.retry_at = None;
        s.asked.insert(wanted[0].clone());
        s.members
            .insert("19:meeting_m@thread.v2".into(), vec!["8:orgid:a".into()]);
        note_rosters(
            &mut s,
            [("19:meeting_m@thread.v2".to_string(), "1".to_string())],
        );
        assert!(!due(&s, &wanted, now + DELTA_EVERY));
        note_rosters(
            &mut s,
            [("19:meeting_m@thread.v2".to_string(), "2".to_string())],
        );
        assert!(due(&s, &wanted, now + DELTA_EVERY));
        assert!(!due(&s, &wanted, now + Duration::from_secs(10)));
        s.stale_rosters.clear();
        s.asked.clear();
        // A refused sync: nothing before its wait.
        s.retry_at = Some(now + DELTA_EVERY + Duration::from_secs(30));
        assert!(!due(&s, &wanted, now + DELTA_EVERY));
        assert!(due(
            &s,
            &wanted,
            now + DELTA_EVERY + Duration::from_secs(30)
        ));
    }

    #[test]
    fn refusals_back_off_unless_told_how_long() {
        assert_eq!(backoff(1, None), Duration::from_secs(5));
        assert_eq!(backoff(2, None), Duration::from_secs(10));
        assert_eq!(backoff(4, None), Duration::from_secs(40));
        assert_eq!(backoff(30, None), BACKOFF_MAX);
        assert_eq!(
            backoff(3, Some(Duration::from_secs(7))),
            Duration::from_secs(7)
        );
    }
}

#[cfg(test)]
#[path = "chat_sync_net_tests.rs"]
pub(super) mod net_tests;
