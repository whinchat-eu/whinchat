// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The chat sync against the local test server: the clean sync, the delta
//! with its token, refusals and their waits, and the communities.
//!
//! The sync state is the process's, so these tests take turns and start
//! from an empty state.

use super::*;
use crate::test_support::{MockServer, Reply};
use serde_json::json;

const CLEAN: &str = "https://teams.microsoft.com/api/csa/amer/api/v3/teams/users/me?";
const DELTA: &str = "https://teams.microsoft.com/api/csa/amer/api/v3/teams/users/me/updates?";
const MARK: &str =
    "https://teams.microsoft.com/api/csa/amer/api/v1/teams/users/me/EngageCommunity/MarkAsRead";

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Takes this module's turn and empties the sync state. The chat list's test
/// (`chat::net_tests`) takes it too: listing chats runs the sync.
pub(in crate::api) async fn turn() -> tokio::sync::MutexGuard<'static, ()> {
    let g = SERIAL.lock().await;
    *STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    g
}

fn start() -> (MockServer, TeamsClient) {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({"access_token": "test-csa", "expires_in": 3600}),
    );
    (server, client)
}

/// A minted bearer token (the token cache is the process's, so which
/// test's mint it was isn't known).
fn bearer(req: &crate::test_support::Request) -> bool {
    req.header("authorization")
        .is_some_and(|a| a.starts_with("Bearer ") && a.len() > 7)
}

/// Pretends the last sync answered `ago` before now.
fn synced_ago(ago: Duration) {
    with_state(|s| s.synced_at = Instant::now().checked_sub(ago));
}

fn community(id: &str, name: &str, last: &str) -> serde_json::Value {
    json!({"id": id, "displayName": name, "communityId": "",
           "lastMessage": {"originalArrivalTime": last},
           "picture": "https://www.yammer.com/mugshot/images/48x48/x.png"})
}

/// Signing out or in forgets the sync state (its chats, members and delta
/// token are the account's).
#[tokio::test]
async fn the_sync_state_goes_with_the_sign_in() {
    let _turn = turn().await;
    with_state(|s| {
        s.token = Some("t".into());
        s.members
            .insert("19:a@thread.v2".into(), vec!["8:orgid:x".into()]);
    });
    forget();
    assert!(
        STATE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_none()
    );
    assert_eq!(with_state(|s| s.token.clone()), None);
    assert!(with_state(|s| s.members.is_empty()));
}

#[tokio::test]
async fn a_clean_sync_then_a_delta_with_its_token() {
    let _turn = turn().await;
    let (server, client) = start();
    let a = "19:meeting_a@thread.v2".to_string();
    let b = "19:meeting_b@thread.v2".to_string();
    server.json(
        "GET",
        CLEAN,
        200,
        json!({
            "chats": [
                {"id": a, "chatType": "meeting", "meetingChatType": "backroom",
                 "meetingInformation": {"subject": "Plan"},
                 "members": [{"mri": "8:orgid:ONE"}, {"id": "8:orgid:two"}]},
                {"id": "19:other@thread.v2", "chatType": "chat"}
            ],
            "engageCommunities": [community("19:c1@EngageCommunity", "Club", "2026-11-01T00:00:00Z")],
            "metadata": {"syncToken": "token-1", "hasMoreChats": true}
        }),
    );
    let got = meeting_kinds(&client, std::slice::from_ref(&a)).await;
    assert_eq!(got, HashMap::from([(a.clone(), "meeting".to_string())]));
    let sent = server.requests_to(CLEAN);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].path(), "/api/csa/amer/api/v3/teams/users/me");
    assert_eq!(sent[0].query("isPrefetch").as_deref(), Some("false"));
    assert_eq!(
        sent[0].query("enableEngageCommunities").as_deref(),
        Some("true")
    );
    assert!(bearer(&sent[0]));
    assert_eq!(sent[0].header("x-ms-synctoken"), None);
    // What the sync said is kept: members and communities.
    assert_eq!(
        synced_members([a.as_str(), "19:unknown@thread.v2"]),
        HashMap::from([(
            a.clone(),
            vec!["8:orgid:one".to_string(), "8:orgid:two".to_string()]
        )])
    );
    assert_eq!(
        known_communities()
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["Club"]
    );

    // Known chats aren't asked about again, even a minute later.
    synced_ago(DELTA_EVERY);
    assert_eq!(
        meeting_kinds(&client, std::slice::from_ref(&a)).await[&a],
        "meeting"
    );
    assert_eq!(server.requests_to(CLEAN).len(), 1);
    assert!(server.requests_to(DELTA).is_empty());

    // A new chat within the minute waits; after it, a delta with the token.
    synced_ago(Duration::from_secs(1));
    assert!(
        meeting_kinds(&client, std::slice::from_ref(&b))
            .await
            .is_empty()
    );
    assert!(server.requests_to(DELTA).is_empty());
    synced_ago(DELTA_EVERY);
    server.json(
        "GET",
        DELTA,
        200,
        json!({
            "chats": [{"id": b, "chatType": "meeting", "meetingChatType": "lobby"}],
            "engageCommunities": [community("19:c2@EngageCommunity", "Newer", "2026-11-02T00:00:00Z")],
            "metadata": {"syncToken": ""}
        }),
    );
    let got = meeting_kinds(&client, &[a.clone(), b.clone()]).await;
    assert_eq!(got[&a], "meeting");
    assert_eq!(got[&b], "");
    let delta = server.requests_to(DELTA);
    assert_eq!(delta.len(), 1);
    assert_eq!(delta[0].header("x-ms-synctoken"), Some("token-1"));
    // A delta adds communities; an empty token keeps the last one.
    assert_eq!(
        known_communities()
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["Newer", "Club"]
    );
    assert_eq!(with_state(|s| s.token.clone()).as_deref(), Some("token-1"));

    // A chat the sync left out isn't asked about again.
    let c = "19:meeting_c@thread.v2".to_string();
    synced_ago(DELTA_EVERY);
    assert!(
        meeting_kinds(&client, std::slice::from_ref(&c))
            .await
            .is_empty()
    );
    synced_ago(DELTA_EVERY);
    let before = server.requests_to(DELTA).len();
    meeting_kinds(&client, std::slice::from_ref(&c)).await;
    assert_eq!(server.requests_to(DELTA).len(), before);
    assert_eq!(with_state(|s| s.requests), 3);
}

#[tokio::test]
async fn a_changed_meeting_roster_makes_a_sync_due() {
    let _turn = turn().await;
    let (server, client) = start();
    let m = "19:meeting_roster@thread.v2".to_string();
    server.json(
        "GET",
        CLEAN,
        200,
        json!({"chats": [{"id": m, "chatType": "meeting", "members": [{"mri": "8:orgid:a"}]}],
               "metadata": {"syncToken": "t"}}),
    );
    meeting_kinds(&client, std::slice::from_ref(&m)).await;
    // The chat list's roster version is noted, then it moves on.
    note_meeting_rosters([(m.clone(), "1".to_string())]);
    // (A chat no sync named is ignored.)
    note_meeting_rosters([("19:nobody@thread.v2".to_string(), "9".to_string())]);
    synced_ago(DELTA_EVERY);
    meeting_kinds(&client, std::slice::from_ref(&m)).await;
    assert!(server.requests_to(DELTA).is_empty());
    note_meeting_rosters([(m.clone(), "2".to_string())]);
    server.json(
        "GET",
        DELTA,
        200,
        json!({"chats": [{"id": m, "chatType": "meeting",
                          "members": [{"mri": "8:orgid:a"}, {"mri": "8:orgid:B"}]}]}),
    );
    meeting_kinds(&client, std::slice::from_ref(&m)).await;
    assert_eq!(server.requests_to(DELTA).len(), 1);
    assert_eq!(synced_members([m.as_str()])[&m], ["8:orgid:a", "8:orgid:b"]);
    // The new version is the roster's now: no more syncs for it.
    assert!(with_state(|s| s.stale_rosters.is_empty()));
    assert_eq!(
        with_state(|s| s.member_versions.get(&m).cloned()).as_deref(),
        Some("2")
    );
}

#[tokio::test]
async fn a_refused_sync_waits_as_told_or_backs_off() {
    let _turn = turn().await;
    let (server, client) = start();
    let a = "19:meeting_refused@thread.v2".to_string();
    server.on("GET", CLEAN, |_| {
        Reply::text(429, "slow down").header("retry-after", "120")
    });
    let started = Instant::now();
    assert!(
        meeting_kinds(&client, std::slice::from_ref(&a))
            .await
            .is_empty()
    );
    let (failures, retry_at) = with_state(|s| (s.failures, s.retry_at));
    assert_eq!(failures, 1);
    let wait = retry_at.unwrap() - started;
    assert!(
        wait >= Duration::from_secs(119) && wait <= Duration::from_secs(125),
        "{wait:?}"
    );
    // Nothing is asked during the wait.
    meeting_kinds(&client, std::slice::from_ref(&a)).await;
    assert_eq!(server.requests_to(CLEAN).len(), 1);

    // Without a Retry-After: 5 s, then 10 s.
    server.on("GET", CLEAN, |_| Reply::status(500));
    with_state(|s| s.retry_at = None);
    meeting_kinds(&client, std::slice::from_ref(&a)).await;
    let wait = with_state(|s| s.retry_at).unwrap() - Instant::now();
    assert!(
        wait > Duration::from_secs(8) && wait <= Duration::from_secs(10),
        "{wait:?}"
    );
    assert_eq!(with_state(|s| s.failures), 2);

    // An answer clears the failures.
    server.json(
        "GET",
        CLEAN,
        200,
        json!({"chats": [{"id": a, "chatType": "meeting"}]}),
    );
    with_state(|s| s.retry_at = None);
    assert_eq!(
        meeting_kinds(&client, std::slice::from_ref(&a)).await[&a],
        ""
    );
    assert_eq!(
        with_state(|s| (s.failures, s.retry_at.is_none())),
        (0, true)
    );
    // No token was handed out: the next sync is a clean one again.
    assert_eq!(with_state(|s| s.token.clone()), None);
}

#[tokio::test]
async fn communities_come_with_the_sync_and_are_kept_between() {
    let _turn = turn().await;
    let (server, client) = start();
    // A refused first sync has nothing to fall back on.
    server.on("GET", CLEAN, |_| Reply::text(503, "down"));
    let e = engage_communities(&client).await.unwrap_err();
    let http = e
        .chain()
        .find_map(|c| c.downcast_ref::<crate::api::client::HttpError>())
        .unwrap();
    assert_eq!(http.status, 503);
    assert_eq!(http.body, "down");
    // The error names the address without its query.
    assert!(!http.url.contains('?'));
    // Not asked again during the backoff: the (empty) list as known.
    assert!(engage_communities(&client).await.unwrap().is_empty());
    assert_eq!(server.requests_to(CLEAN).len(), 1);

    with_state(|s| s.retry_at = None);
    server.json(
        "GET",
        CLEAN,
        200,
        json!({
            "engageCommunities": [
                {"id": "19:old@EngageCommunity", "displayName": "Old",
                 "lastMessage": {"originalArrivalTime": "2026-10-01T00:00:00Z"},
                 "consumptionHorizon": {"originalArrivalTime": 9_999_999_999_999_i64}},
                {"id": "19:new@EngageCommunity", "displayName": "New",
                 "lastMessage": {"originalArrivalTime": "2026-11-01T00:00:00Z"}}
            ],
            "metadata": {"syncToken": "ct"}
        }),
    );
    let list = engage_communities(&client).await.unwrap();
    assert_eq!(
        list.iter()
            .map(|c| (c.name.as_str(), c.unread))
            .collect::<Vec<_>>(),
        [("New", true), ("Old", false)]
    );
    assert_eq!(list[0].community_id, "new");
    // Within ten minutes: as kept, no request.
    assert_eq!(engage_communities(&client).await.unwrap(), list);
    assert_eq!(server.requests_to(CLEAN).len(), 2);

    // Later: a delta with the token; a refused delta keeps what's known.
    with_state(|s| s.communities_at = Instant::now().checked_sub(COMMUNITIES_EVERY));
    server.on("GET", DELTA, |_| Reply::status(500));
    assert_eq!(engage_communities(&client).await.unwrap(), list);
    assert_eq!(
        server.requests_to(DELTA)[0].header("x-ms-synctoken"),
        Some("ct")
    );

    // Picking one marks it read at once, then tells the service.
    server.on("POST", MARK, |_| Reply::status(200));
    let after = mark_community_read(&client, "19:new@EngageCommunity")
        .await
        .unwrap();
    assert!(after.iter().all(|c| !c.unread));
    let sent = server.requests_to(MARK);
    assert_eq!(
        sent[0].query("communityId").as_deref(),
        Some("19:new@EngageCommunity")
    );
    assert!(bearer(&sent[0]));
    assert_eq!(sent[0].header("content-type"), Some("application/json"));
    assert!(sent[0].body.is_empty());

    server.on("POST", MARK, |_| Reply::status(500));
    let e = mark_community_read(&client, "19:old@EngageCommunity")
        .await
        .unwrap_err();
    assert!(e.to_string().contains("HTTP 500"), "{e}");
}
