// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Teams' team list, team order and tags against the local test server
//! (`src/test_support.rs`).

use super::*;
use crate::test_support::{MockServer, Reply};
use serde_json::json;

const CHAT: &str = "https://amer.ng.msg.teams.microsoft.com";
const CSA: &str = "https://teams.microsoft.com/api/csa/amer/api";
const GRAPH: &str = "https://graph.microsoft.com/v1.0";

/// Azure AD's token endpoint, for the tokens minted for CSA.
fn mock_login(server: &MockServer) {
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({"access_token": "test-minted", "token_type": "Bearer", "expires_in": 3600}),
    );
}

fn bearer(r: &crate::test_support::Request) -> bool {
    r.header("authorization")
        .is_some_and(|a| a.starts_with("Bearer ") && a.len() > "Bearer ".len())
}

#[tokio::test]
async fn graph_teams_list_reads_each_teams_channels() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        &format!("{GRAPH}/me/joinedTeams"),
        200,
        json!({"value": [
            {"id": "g-1", "displayName": "OST Test Team"},
            {"id": "g 2"}
        ]}),
    );
    server.json(
        "GET",
        &format!("{GRAPH}/teams/g-1/channels"),
        200,
        json!({"value": [
            {"id": "19:a@thread.tacv2", "displayName": "General"},
            {"id": "19:b@thread.tacv2"}
        ]}),
    );
    // The second team's channels can't be read: it is listed without them.
    server.json(
        "GET",
        &format!("{GRAPH}/teams/g%202/channels"),
        500,
        json!({"error": "boom"}),
    );
    let teams = list_teams_data(&client).await.unwrap();
    assert_eq!(teams.len(), 2);
    assert_eq!(
        (teams[0].id.as_str(), teams[0].name.as_str()),
        ("g-1", "OST Test Team")
    );
    assert!(teams[0].expanded);
    let names: Vec<&str> = teams[0].channels.iter().map(|c| c.name.as_str()).collect();
    // A channel without a name shows its id.
    assert_eq!(names, vec!["General", "19:b@thread.tacv2"]);
    assert!(teams[0].channels.iter().all(|c| !c.unread));
    // A team without a name shows its id; its channels failed.
    assert_eq!(teams[1].name, "g 2");
    assert!(teams[1].channels.is_empty());
    let sent = server.requests_to(GRAPH);
    assert_eq!(sent.len(), 3);
    assert!(
        sent.iter()
            .all(|r| r.header("authorization") == Some("Bearer test-graph"))
    );
}

#[tokio::test]
async fn graph_teams_list_fails_on_an_unreadable_answer() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.on("GET", &format!("{GRAPH}/me/joinedTeams"), |_| {
        Reply::text(200, "not json")
    });
    let Err(e) = list_teams_data(&client).await else {
        panic!("an error expected")
    };
    assert!(format!("{e:#}").contains("joinedTeams"), "{e:#}");
    server.json("GET", &format!("{GRAPH}/me/joinedTeams"), 403, json!({}));
    let Err(e) = list_teams_data(&client).await else {
        panic!("an error expected")
    };
    assert!(format!("{e:#}").contains("HTTP 403"), "{e:#}");
}

#[tokio::test]
async fn the_cli_list_prints_from_graph() {
    let server = MockServer::start();
    server.sign_in();
    server.json(
        "GET",
        &format!("{GRAPH}/me/joinedTeams"),
        200,
        json!({"value": []}),
    );
    list_teams().await.unwrap();
    server.json(
        "GET",
        &format!("{GRAPH}/me/joinedTeams"),
        200,
        json!({"value": [{"id": "g1", "displayName": "T"}]}),
    );
    server.json(
        "GET",
        &format!("{GRAPH}/teams/g1/channels"),
        200,
        json!({"value": [{"id": "c1", "displayName": "General"}]}),
    );
    list_teams().await.unwrap();
    assert_eq!(
        server.requests_to(&format!("{GRAPH}/me/joinedTeams")).len(),
        2
    );
    assert_eq!(
        server
            .requests_to(&format!("{GRAPH}/teams/g1/channels"))
            .len(),
        1
    );
}

fn csa_teams() -> serde_json::Value {
    json!([
        {"id": "19:t1@thread.tacv2", "displayName": "First", "channels": [
            {"id": "19:t1@thread.tacv2", "displayName": "General", "isGeneral": true, "groupId": "g1", "isMessageRead": true},
            {"id": "19:h@thread.tacv2", "displayName": "Hidden", "isFavorite": false},
            {"id": "19:s@thread.tacv2", "displayName": "Shown", "isFavorite": true, "isMessageRead": false}
        ]},
        {"id": "19:t2@thread.tacv2", "displayName": "Second", "isCollapsed": true, "channels": [
            {"id": "19:t2@thread.tacv2", "displayName": "General", "isGeneral": true, "groupId": "g2"}
        ]},
        {"id": "19:gone@thread.tacv2", "displayName": "Deleted", "isDeleted": true, "channels": []}
    ])
}

#[tokio::test]
async fn tui_teams_come_from_csa_in_your_order() {
    let server = MockServer::start();
    let client = server.sign_in();
    mock_login(&server);
    server.json(
        "GET",
        &format!("{CSA}/v1/teams/users/me/teams"),
        200,
        csa_teams(),
    );
    // Your order, from your user properties (a JSON string).
    server.json(
        "GET",
        &format!("{CHAT}/v1/users/ME/properties"),
        200,
        json!({"teamsOrder": "[{\"teamId\":\"19:t2@thread.tacv2\",\"order\":0},{\"teamId\":\"19:t1@thread.tacv2\",\"order\":1}]"}),
    );
    let teams = tui_teams(&client).await.unwrap();
    let ids: Vec<&str> = teams.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["g2", "g1"]);
    assert!(!teams[0].expanded && teams[1].expanded);
    // Hidden channels aren't listed; unread is kept.
    let first: Vec<(&str, bool)> = teams[1]
        .channels
        .iter()
        .map(|c| (c.name.as_str(), c.unread))
        .collect();
    assert_eq!(first, vec![("General", false), ("Shown", true)]);
    let sent = server.requests_to(&format!("{CSA}/v1/teams/users/me/teams"));
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].query("enableMembershipSummary").as_deref(),
        Some("true")
    );
    assert!(bearer(&sent[0]));
    let props = server.requests_to(&format!("{CHAT}/v1/users/ME/properties"));
    assert_eq!(
        props[0].header("authentication"),
        Some("skypetoken=test-skype")
    );
    // The older copy isn't asked for when the properties have it.
    assert!(
        server
            .requests_to(&format!("{CSA}/v1/teams/users/me/discover"))
            .is_empty()
    );
}

#[tokio::test]
async fn the_team_order_falls_back_to_the_discover_preferences() {
    let server = MockServer::start();
    let client = server.sign_in();
    mock_login(&server);
    server.json(
        "GET",
        &format!("{CSA}/v1/teams/users/me/teams"),
        200,
        csa_teams(),
    );
    // No teamsOrder among the properties.
    server.json(
        "GET",
        &format!("{CHAT}/v1/users/ME/properties"),
        200,
        json!({"other": "x"}),
    );
    server.json(
        "GET",
        &format!("{CSA}/v1/teams/users/me/discover/preferences"),
        200,
        json!({"preferences": [{"category": "teamsOrder", "value": "[{\"teamId\":\"19:t2@thread.tacv2\",\"order\":0}]"}]}),
    );
    let teams = list_teams_csa(&client).await.unwrap();
    assert_eq!(
        teams
            .iter()
            .map(|t| t.thread_id.as_str())
            .collect::<Vec<_>>(),
        vec!["19:t2@thread.tacv2", "19:t1@thread.tacv2"]
    );
    assert_eq!(
        server
            .requests_to(&format!("{CSA}/v1/teams/users/me/discover/preferences"))
            .len(),
        1
    );

    // Neither readable: the service's order.
    server.json(
        "GET",
        &format!("{CHAT}/v1/users/ME/properties"),
        500,
        json!({}),
    );
    server.json(
        "GET",
        &format!("{CSA}/v1/teams/users/me/discover/preferences"),
        503,
        json!({}),
    );
    let teams = list_teams_csa(&client).await.unwrap();
    assert_eq!(
        teams
            .iter()
            .map(|t| t.thread_id.as_str())
            .collect::<Vec<_>>(),
        vec!["19:t1@thread.tacv2", "19:t2@thread.tacv2"]
    );
}

#[tokio::test]
async fn tui_teams_use_graph_when_csa_fails() {
    let server = MockServer::start();
    let client = server.sign_in();
    mock_login(&server);
    server.json(
        "GET",
        &format!("{CSA}/v1/teams/users/me/teams"),
        500,
        json!({}),
    );
    server.json(
        "GET",
        &format!("{GRAPH}/me/joinedTeams"),
        200,
        json!({"value": [{"id": "g9", "displayName": "From Graph"}]}),
    );
    server.json(
        "GET",
        &format!("{GRAPH}/teams/g9/channels"),
        200,
        json!({"value": [{"id": "c1", "displayName": "General"}]}),
    );
    let teams = tui_teams(&client).await.unwrap();
    assert_eq!(teams.len(), 1);
    assert_eq!(teams[0].name, "From Graph");
    assert_eq!(teams[0].channels[0].name, "General");
    // (the CSA failure is an error of its own)
    let e = list_teams_csa(&client).await.unwrap_err();
    assert!(format!("{e:#}").contains("Teams list"), "{e:#}");
}

#[tokio::test]
async fn your_team_order_is_saved_as_teams_does() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "PUT",
        &format!("{CHAT}/v1/users/ME/properties"),
        200,
        json!({}),
    );
    set_teams_order(
        &client,
        &["19:b@thread.tacv2".into(), "19:a@thread.tacv2".into()],
    )
    .await
    .unwrap();
    let sent = server.requests_to(&format!("{CHAT}/v1/users/ME/properties"));
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].query("name").as_deref(), Some("teamsOrder"));
    assert_eq!(
        sent[0].header("authentication"),
        Some("skypetoken=test-skype")
    );
    let list: serde_json::Value =
        serde_json::from_str(sent[0].json()["teamsOrder"].as_str().unwrap()).unwrap();
    assert_eq!(
        list,
        json!([{"teamId": "19:b@thread.tacv2", "order": 0}, {"teamId": "19:a@thread.tacv2", "order": 1}])
    );
    server.json(
        "PUT",
        &format!("{CHAT}/v1/users/ME/properties"),
        500,
        json!({"message": "no"}),
    );
    let e = set_teams_order(&client, &[]).await.unwrap_err();
    assert!(format!("{e:#}").contains("HTTP 500"), "{e:#}");
}

#[tokio::test]
async fn team_tags_are_read_for_the_picker_and_remembered() {
    let server = MockServer::start();
    let client = server.sign_in();
    mock_login(&server);
    let url = format!("{CSA}/v1/teams/19%3Atagteam%40thread.tacv2/tagCards");
    server.json(
        "GET",
        &url,
        200,
        json!({"tagCards": [
            {"tagId": "netTagMine", "tagName": "Mine", "memberCount": 2, "currentMemberIsPartOfTag": true},
            {"tagId": "netTagOther", "tagName": "Other"},
            {"tagName": "no id"}
        ]}),
    );
    let tags = team_tags(&client, "19:tagteam@thread.tacv2").await.unwrap();
    assert_eq!(tags.len(), 2);
    assert_eq!((tags[0].count, tags[0].mine), (2, true));
    assert_eq!((tags[1].count, tags[1].mine), (0, false));
    assert!(is_my_tag("netTagMine") && !is_my_tag("netTagOther"));
    let sent = server.requests_to(&url);
    assert_eq!(sent[0].query("tagType").as_deref(), Some("any"));
    assert!(bearer(&sent[0]));

    server.json("GET", &url, 403, json!({}));
    let e = team_tags(&client, "19:tagteam@thread.tacv2")
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("Team tags"), "{e:#}");
}

#[tokio::test]
async fn manage_team_reads_live_and_deleted_tags() {
    let server = MockServer::start();
    let client = server.sign_in();
    mock_login(&server);
    let team = "19%3Amanage%40thread.tacv2";
    server.json(
        "GET",
        &format!("{CSA}/v1/teams/{team}/tagCards"),
        200,
        json!({"tagCards": [
            {"tagId": "netListTag", "tagName": "Leads", "tagDescription": "d", "memberIds": ["8:orgid:a", "8:orgid:b"],
             "currentMemberIsPartOfTag": true, "version": 3, "tagSource": "aad"}
        ], "teamTagSettings": {"onlyOwnersCanUpdate": true}}),
    );
    server.json(
        "GET",
        &format!("{CSA}/v1/teams/{team}/deletedTags"),
        200,
        json!([{"tagId": "old", "tagName": "Old"}]),
    );
    let list = tag_list(&client, "19:manage@thread.tacv2").await.unwrap();
    assert!(list.only_owners);
    let t = &list.tags[0];
    assert_eq!(
        (
            t.name.as_str(),
            t.description.as_str(),
            t.count,
            t.version,
            t.source.as_str()
        ),
        ("Leads", "d", 2, 3, "aad")
    );
    assert_eq!(t.member_ids, vec!["8:orgid:a", "8:orgid:b"]);
    assert_eq!(list.deleted.len(), 1);
    assert_eq!(list.deleted[0].name, "Old");
    assert!(is_my_tag("netListTag"));

    // Deleted tags that can't be read leave that list empty.
    server.json(
        "GET",
        &format!("{CSA}/v1/teams/{team}/deletedTags"),
        500,
        json!({}),
    );
    let list = tag_list(&client, "19:manage@thread.tacv2").await.unwrap();
    assert_eq!(list.tags.len(), 1);
    assert!(list.deleted.is_empty());

    // The tags themselves failing is an error, with the service's words.
    server.on("GET", &format!("{CSA}/v1/teams/{team}/tagCards"), |_| {
        Reply::text(404, &"x".repeat(300))
    });
    let e = tag_list(&client, "19:manage@thread.tacv2")
        .await
        .unwrap_err();
    let msg = format!("{e:#}");
    assert!(msg.starts_with("Tags: 404"), "{msg}");
    // (the body is cut to 200 characters)
    assert!(msg.len() < 260, "{msg}");
}

#[tokio::test]
async fn tag_changes_are_sent_as_teams_sends_them() {
    let server = MockServer::start();
    let client = server.sign_in();
    mock_login(&server);
    let team = "19%3Achange%40thread.tacv2";
    let thread = "19:change@thread.tacv2";
    for m in ["GET", "POST", "PATCH", "DELETE", "PUT"] {
        server.on(m, &format!("{CSA}/"), |_| Reply::status(204));
    }
    server.json(
        "GET",
        &format!("{CSA}/v1/teams/{team}/tags/t%201/members"),
        200,
        json!({"members": [{"memberId": "8:orgid:a"}, {"memberId": "8:orgid:b"}, {"x": 1}]}),
    );
    assert_eq!(
        tag_members(&client, thread, "t 1").await.unwrap(),
        vec!["8:orgid:a", "8:orgid:b"]
    );
    let sent = server.requests_to(&format!("{CSA}/v1/teams/{team}/tags/t%201/members"));
    assert_eq!(sent[0].query("pageSize").as_deref(), Some("200"));

    create_tag(&client, thread, " New ", " about ", &["8:orgid:a".into()])
        .await
        .unwrap();
    update_tag(&client, thread, "tid", 7, " Renamed ", "desc ")
        .await
        .unwrap();
    delete_tag(&client, thread, "tid", false).await.unwrap();
    delete_tag(&client, thread, "tid", true).await.unwrap();
    change_tag_members(&client, thread, "tid", "Leads", &["8:orgid:c".into()], true)
        .await
        .unwrap();
    change_tag_members(
        &client,
        thread,
        "tid",
        "Leads",
        &["8:orgid:c".into()],
        false,
    )
    .await
    .unwrap();

    let reqs: Vec<_> = server
        .requests_to(CSA)
        .into_iter()
        .filter(|r| !r.url.contains("/members?"))
        .collect();
    let seen: Vec<(String, String)> = reqs
        .iter()
        .map(|r| (r.method.clone(), r.url.trim_start_matches(CSA).to_string()))
        .collect();
    assert_eq!(
        seen,
        vec![
            ("POST".to_string(), format!("/v1/teams/{team}/tags")),
            ("PATCH".to_string(), format!("/v2/teams/{team}/tags/tid")),
            ("DELETE".to_string(), format!("/v1/teams/{team}/tags/tid")),
            (
                "POST".to_string(),
                format!("/v1/teams/{team}/tags/tid/restore")
            ),
            (
                "POST".to_string(),
                format!("/v1/teams/{team}/memberTags?tagType=team&action=add")
            ),
            (
                "POST".to_string(),
                format!("/v1/teams/{team}/memberTags?tagType=team&action=delete")
            ),
        ]
    );
    assert_eq!(
        reqs[0].json(),
        json!({"threadId": thread, "tagName": "New", "tagDescription": "about", "memberIds": ["8:orgid:a"]})
    );
    assert_eq!(reqs[1].header("if-match"), Some("7"));
    assert_eq!(
        reqs[1].json(),
        json!({"tagName": "Renamed", "tagDescription": "desc"})
    );
    assert!(reqs[2].body.is_empty() && reqs[2].header("if-match").is_none());
    assert_eq!(
        reqs[4].json(),
        json!({"memberIds": ["8:orgid:c"], "tagNames": ["Leads"]})
    );
    assert_eq!(
        reqs[5].json(),
        json!({"memberIds": ["8:orgid:c"], "tagIds": ["tid"]})
    );
    assert!(reqs.iter().all(bearer));
}

#[tokio::test]
async fn member_tags_and_tag_settings() {
    let server = MockServer::start();
    let client = server.sign_in();
    mock_login(&server);
    let team = "19%3Asettings%40thread.tacv2";
    let thread = "19:settings@thread.tacv2";
    // Nobody to ask about: no request.
    assert!(member_tags(&client, thread, &[]).await.unwrap().is_empty());
    assert!(server.requests_to(CSA).is_empty());

    server.json(
        "POST",
        &format!("{CSA}/v1/teams/{team}/memberTags"),
        200,
        json!([{"memberId": "8:orgid:a", "tags": [{"tagName": "Leads"}, {"tagId": "x"}]}, {"tags": []}]),
    );
    let got = member_tags(&client, thread, &["8:orgid:a".into()])
        .await
        .unwrap();
    assert_eq!(
        got,
        vec![("8:orgid:a".to_string(), vec!["Leads".to_string()])]
    );
    let sent = server.requests_to(&format!("{CSA}/v1/teams/{team}/memberTags"));
    assert_eq!(sent[0].query("action").as_deref(), Some("get"));
    assert_eq!(sent[0].query("tagType").as_deref(), Some("any"));
    assert_eq!(sent[0].json(), json!({"memberIds": ["8:orgid:a"]}));

    server.json(
        "GET",
        &format!("{CSA}/v1/teams/{team}/tagSettings"),
        200,
        json!({"onlyOwnersCanUpdate": true, "disallowedSources": ["aad", 3], "version": 12}),
    );
    let s = tag_settings(&client, thread).await.unwrap();
    assert_eq!(
        s,
        TagSettings {
            only_owners: true,
            disallowed_sources: vec!["aad".into()],
            version: 12
        }
    );
    server.on("PUT", &format!("{CSA}/v1/teams/{team}/tagSettings"), |_| {
        Reply::status(200)
    });
    set_tag_settings(
        &client,
        thread,
        &TagSettings {
            only_owners: false,
            ..s
        },
    )
    .await
    .unwrap();
    let put = server
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.header("if-match"), Some("12"));
    assert_eq!(
        put.json(),
        json!({"onlyOwnersCanUpdate": false, "disallowedSources": ["aad"]})
    );
    // An empty settings answer reads as the defaults.
    server.on("GET", &format!("{CSA}/v1/teams/{team}/tagSettings"), |_| {
        Reply::status(200)
    });
    assert_eq!(
        tag_settings(&client, thread).await.unwrap(),
        TagSettings::default()
    );
}

#[tokio::test]
async fn tag_people_are_read_from_graph() {
    let server = MockServer::start();
    let client = server.sign_in();
    let a = "aaaaaaaa-0000-0000-0000-000000000001";
    let b = "aaaaaaaa-0000-0000-0000-000000000002";
    let c = "aaaaaaaa-0000-0000-0000-000000000003";
    server.json(
        "GET",
        &format!("{GRAPH}/users/{a}"),
        200,
        json!({"displayName": "Ann", "jobTitle": "Lead", "officeLocation": "HQ", "department": "R&D", "mail": "ann@x.test"}),
    );
    // No mail: the sign-in name.
    server.json(
        "GET",
        &format!("{GRAPH}/users/{b}"),
        200,
        json!({"displayName": "Bob", "mail": null, "userPrincipalName": "bob@x.test"}),
    );
    server.json("GET", &format!("{GRAPH}/users/{c}"), 404, json!({}));
    let mris = vec![
        format!("8:orgid:{a}"),
        format!("8:orgid:{b}"),
        format!("8:orgid:{c}"),
        "8:orgid:not-a-guid".to_string(),
        "8:live:someone".to_string(),
    ];
    let people = tag_people(&client, &mris).await;
    assert_eq!(people.len(), 5);
    assert_eq!(
        people[0],
        TagPerson {
            mri: mris[0].clone(),
            name: "Ann".into(),
            title: "Lead".into(),
            location: "HQ".into(),
            organization: "R&D".into(),
            mail: "ann@x.test".into(),
        }
    );
    assert_eq!(
        (people[1].name.as_str(), people[1].mail.as_str()),
        ("Bob", "bob@x.test")
    );
    // Unknown, or not a person Graph can read: just the MRI.
    for p in &people[2..] {
        assert!(p.name.is_empty() && p.mail.is_empty(), "{p:?}");
    }
    let sent = server.requests_to(&format!("{GRAPH}/users/"));
    assert_eq!(sent.len(), 3);
    assert_eq!(
        sent[0].query("$select").as_deref(),
        Some("displayName,jobTitle,officeLocation,department,mail,userPrincipalName")
    );
}

#[test]
fn csa_lists_read_every_channel_field() {
    let v = json!([{
        "id": "19:t@thread.tacv2", "displayName": "T", "description": "about", "accessType": 2,
        "teamSiteInformation": {"groupId": "g-site", "sharepointSiteUrl": "https://x.sharepoint.com/sites/T"},
        "pictureETag": "e1", "isFavorite": true, "teamType": 3,
        "teamSettings": {"installAndUninstallApps": false}, "teamGuestSettings": {"installAndUninstallApps": true},
        "channels": [
            {"id": "c-priv", "displayName": "Priv", "threadSubType": "PrivateChannel", "isMuted": true,
             "memberRoleString": "admin", "modality": "Conversational", "description": "p",
             "lastMessage": {"composeTime": "2026-11-01T00:00:00Z"}, "isArchived": true,
             "sharepointSiteUrl": "https://x.sharepoint.com/sites/T-Priv", "isFavoriteByDefault": true,
             "consumptionHorizon": {"timeStamp": "1700000000500", "originalArrivalTime": "1700000000400"}},
            {"id": "c-shared", "displayName": "shared", "threadSubType": "SharedChannel", "creationTime": "2026-10-01T00:00:00Z",
             "lastMessage": {"composeTime": ""}},
            {"id": "c-in", "displayName": "In", "isShared": true, "parentTeamId": "19:other@thread.tacv2"},
            {"id": "c-std", "displayName": "Std", "channelType": 5, "alerts": false,
             "consumptionHorizon": {"originalArrivalTime": 1700000000300i64}},
            {"id": "c-del", "displayName": "Gone", "isDeleted": true}
        ]
    }]);
    let t = &list_teams_from(&v)[0];
    // No channel names a group: the team site's.
    assert_eq!(t.id, "g-site");
    assert!(t.secret && !t.public && !t.owner && t.favorite);
    assert_eq!((t.team_type, t.picture_etag.as_str()), (3, "e1"));
    assert!(!t.member_apps && t.guest_apps);
    assert_eq!(t.site_url, "https://x.sharepoint.com/sites/T");
    assert_eq!(t.role, "user");
    assert_eq!(t.deleted_channels.len(), 1);
    assert_eq!(t.deleted_channels[0].id, "c-del");
    let by = |id: &str| t.channels.iter().find(|c| c.id == id).unwrap();
    let p = by("c-priv");
    assert_eq!(p.channel_type, 1);
    assert!(p.muted && p.owner && p.archived && p.recommended);
    assert_eq!(p.layout, "Conversational");
    assert_eq!(p.last_active, "2026-11-01T00:00:00Z");
    assert_eq!((p.read_ms, p.horizon_ms), (1700000000500, 1700000000400));
    let s = by("c-shared");
    assert_eq!(s.channel_type, 2);
    assert_eq!(s.layout, "PostReply");
    // An empty last message: when it was made.
    assert_eq!(s.last_active, "2026-10-01T00:00:00Z");
    let i = by("c-in");
    assert!(i.shared_in);
    assert_eq!(i.channel_type, 2);
    let d = by("c-std");
    assert_eq!(d.channel_type, 1);
    assert_eq!((d.read_ms, d.horizon_ms), (1700000000300, 1700000000300));
    // A horizon on one channel: the team isn't new.
    assert!(!t.new);
    // Not a list: nothing.
    assert!(list_teams_from(&json!({"value": 1})).is_empty());
}

#[test]
fn team_order_is_read_in_every_shape_teams_keeps_it() {
    // A bare teamsOrder list.
    let o =
        teams_order_from(&json!({"teamsOrder": [{"teamId": "a", "order": 2}, {"teamId": "b"}]}));
    assert_eq!(o.get("a"), Some(&2));
    assert!(!o.contains_key("b"));
    // A JSON string holding {"value": "<list>"}.
    let o = teams_order_from(
        &json!({"teamsOrder": "{\"value\":\"[{\\\"teamId\\\":\\\"c\\\",\\\"order\\\":4}]\"}"}),
    );
    assert_eq!(o.get("c"), Some(&4));
    // Found inside a list.
    let o = teams_order_from(
        &json!([1, {"x": {"category": "teamsOrder", "value": [{"teamId": "d", "order": 0}]}}]),
    );
    assert_eq!(o.get("d"), Some(&0));
    // A team ordered by its group id.
    let mut teams = vec![
        ListTeam {
            id: "g1".into(),
            thread_id: "t1".into(),
            ..Default::default()
        },
        ListTeam {
            id: "g2".into(),
            thread_id: "t2".into(),
            ..Default::default()
        },
    ];
    apply_teams_order(&mut teams, &[("g2".to_string(), 0)].into_iter().collect());
    assert_eq!(teams[0].id, "g2");
}
