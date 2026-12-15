// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Creating and joining teams against the local test server
//! (`src/test_support.rs`).

use super::*;
use crate::test_support::{MockServer, Reply, signed_in_config};
use serde_json::json;

const PROV: &str = "https://templates.teams.microsoft.com/api";
const MT: &str = "https://teams.microsoft.com/api/mt/amer";

/// A signed-in client whose region has the provisioning service, and
/// Azure AD's token endpoint for the tokens minted for it.
fn setup(server: &MockServer) -> TeamsClient {
    let mut c = signed_in_config();
    let mut g = c.get_region_gtms().unwrap();
    g["teamsAndChannelsProvisioningService"] = json!(format!("{PROV}/"));
    c.set_region_gtms(g);
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({"access_token": "test-minted", "token_type": "Bearer", "expires_in": 3600}),
    );
    server.sign_in_with(c)
}

fn has_bearer(r: &crate::test_support::Request) -> bool {
    r.header("authorization")
        .is_some_and(|a| a.starts_with("Bearer ") && a.len() > 7)
}

#[tokio::test]
async fn a_team_is_created_from_scratch() {
    let server = MockServer::start();
    let client = setup(&server);
    let gid = "0d6a7c4e-1111-2222-3333-444455556666";
    server.json(
        "POST",
        &format!("{PROV}/team/v2"),
        200,
        json!({"id": gid, "threadId": "19:new@thread.tacv2"}),
    );
    let body = scratch_body(" Team ", "about", true, " General ");
    let c = create_from_scratch(&client, &body).await.unwrap();
    assert_eq!(
        c,
        Created {
            group_id: gid.into(),
            thread_id: "19:new@thread.tacv2".into()
        }
    );
    let sent = server.requests_to(&format!("{PROV}/team/v2"));
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].query("async").as_deref(), Some("false"));
    assert_eq!(sent[0].json(), body);
    assert!(has_bearer(&sent[0]));

    // A refusal is an error naming the step and the service's words.
    server.on("POST", &format!("{PROV}/team/v2"), |_| {
        Reply::text(400, &format!("bad name {}", "y".repeat(400)))
    });
    let e = create_from_scratch(&client, &body).await.unwrap_err();
    let msg = format!("{e:#}");
    assert!(msg.starts_with("Create team: 400"), "{msg}");
    assert!(msg.contains("bad name") && msg.len() < 240, "{msg}");
    // An answer that isn't JSON: nothing known yet.
    server.on("POST", &format!("{PROV}/team/v2"), |_| {
        Reply::text(202, "accepted")
    });
    assert_eq!(
        create_from_scratch(&client, &body).await.unwrap(),
        Created::default()
    );
}

#[tokio::test]
async fn no_provisioning_service_is_an_error() {
    let server = MockServer::start();
    let client = server.sign_in();
    let e = templates(&client, "en-US").await.unwrap_err();
    assert!(format!("{e:#}").contains("provisioning"), "{e:#}");
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn templates_and_their_details_are_read() {
    let server = MockServer::start();
    let client = setup(&server);
    server.json(
        "GET",
        &format!("{PROV}/teamtemplates/v1.0/en-us"),
        200,
        json!({"value": [{"id": "com.microsoft.teams.template.ManageAProject", "name": "Manage a project",
            "shortDescription": "s", "description": "d", "iconUri": "https://x/i.svg", "categories": ["Project"],
            "channelCount": 4, "appCount": 3, "@odata.id": "/api/teamtemplates/v1.0/x/en-US/Public", "visibility": "Public"}]}),
    );
    let list = templates(&client, "en-US").await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        (list[0].category.as_str(), list[0].channels, list[0].apps),
        ("Project", 4, 3)
    );

    server.json(
        "GET",
        &format!("{PROV}/teamtemplates/v1.0/x/en-US/Public"),
        200,
        json!({"value": {"templateId": "x", "displayName": "Manage a project", "description": "d",
            "teamDefinition": {"visibility": "Public",
                "channels": [{"id": "Planning", "displayName": "Planning"}, {"id": "General", "displayName": "General"}],
                "apps": [{"id": "APP-A"}, {"id": "app-b"}, {"id": "app-unknown"}]},
            "extendedProperties": {"sharePointTemplateInfo": {"sharePointAssets": [
                {"sharePointAssetList": [{"sharePointAssetAppId": "APP-A", "sharePointAssetName": "Issues"}]}]}}}}),
    );
    server.json(
        "POST",
        &format!("{MT}/beta/users/apps/batchedDefinitions"),
        200,
        json!({"value": [
            {"id": "app-a", "name": "Lists", "largeImageUrl": "", "smallImageUrl": "https://x/small.png"},
            {"id": "app-b", "name": "Approvals", "largeImageUrl": "https://x/large.png"}
        ]}),
    );
    let d = template_details(&client, "/api/teamtemplates/v1.0/x/en-US/Public", "en-US")
        .await
        .unwrap();
    assert_eq!(d.id, "x");
    assert_eq!(d.visibility, "Public");
    assert_eq!(d.listed_channels[0]["id"], "General");
    assert_eq!(d.app_ids, vec!["APP-A", "app-b", "app-unknown"]);
    // Named from the definitions, by name; the unknown app left out.
    let apps: Vec<(&str, &str)> = d
        .apps
        .iter()
        .map(|a| (a["name"].as_str().unwrap(), a["icon"].as_str().unwrap()))
        .collect();
    assert_eq!(
        apps,
        vec![
            ("Approvals", "https://x/large.png"),
            ("Lists", "https://x/small.png")
        ]
    );
    assert_eq!(d.apps[1]["items"], json!(["Issues"]));
    let defs = server.requests_to(&format!("{MT}/beta/users/apps/batchedDefinitions"));
    assert_eq!(defs[0].json(), json!(["APP-A", "app-b", "app-unknown"]));
    assert!(has_bearer(&defs[0]));

    // Definitions that can't be read: the apps keep their ids, unnamed.
    server.json(
        "POST",
        &format!("{MT}/beta/users/apps/batchedDefinitions"),
        500,
        json!({}),
    );
    let d = template_details(&client, "teamtemplates/v1.0/x/en-US/Public", "en-US")
        .await
        .unwrap();
    assert_eq!(d.apps.len(), 3);
    assert!(d.apps.iter().all(|a| a["name"] == ""));

    // The template itself failing is an error.
    server.json(
        "GET",
        &format!("{PROV}/teamtemplates/v1.0/x/en-US/Public"),
        404,
        json!({}),
    );
    let e = template_details(&client, "/api/teamtemplates/v1.0/x/en-US/Public", "en-US")
        .await
        .unwrap_err();
    assert!(format!("{e:#}").starts_with("Template: 404"), "{e:#}");
}

#[tokio::test]
async fn definitions_of_no_apps_ask_nothing() {
    let server = MockServer::start();
    let client = setup(&server);
    assert!(definitions(&client, &[]).await.unwrap().is_empty());
    assert!(server.requests().is_empty());
    // A bare list answer.
    server.json(
        "POST",
        &format!("{MT}/beta/users/apps/batchedDefinitions"),
        200,
        json!([{"id": "a"}]),
    );
    assert_eq!(definitions(&client, &["a".into()]).await.unwrap().len(), 1);
}

#[tokio::test]
async fn teams_are_made_from_templates_copies_and_groups() {
    let server = MockServer::start();
    let client = setup(&server);
    let gid = "11111111-aaaa-bbbb-cccc-000000000001";
    server.json(
        "POST",
        &format!("{PROV}/team"),
        200,
        json!({"teamId": gid, "skypeThreadId": "19:tmpl@thread.tacv2"}),
    );
    let body = template_body("x", "en-US", "T", "d", false, &[], &["a".into()]);
    let c = create_from_template(&client, &body).await.unwrap();
    assert_eq!(
        (c.group_id.as_str(), c.thread_id.as_str()),
        (gid, "19:tmpl@thread.tacv2")
    );
    assert_eq!(server.requests_to(&format!("{PROV}/team"))[0].json(), body);

    server.json(
        "POST",
        &format!("{PROV}/groups/g%20one/clone/v2"),
        200,
        json!({"internalId": gid}),
    );
    let pick = ClonePick {
        tabs: true,
        settings: false,
        members: true,
    };
    let body = clone_body("g one", "me", "Copy", "", true, pick);
    let c = clone_team(&client, "g one", &body).await.unwrap();
    assert_eq!(c.group_id, gid);
    assert!(c.thread_id.is_empty());
    assert_eq!(
        server.requests_to(&format!("{PROV}/groups/"))[0].json()["includeTabs"],
        true
    );

    server.json(
        "GET",
        &format!("{MT}/beta/teams/usergroups"),
        200,
        json!([{"groupId": "grp-1", "displayName": "Group", "description": "d", "smtpAddress": "g@x.test", "memberCount": 5},
               {"id": "grp-2", "mail": "h@x.test"}]),
    );
    let groups = my_groups(&client).await.unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(
        (groups[1].id.as_str(), groups[1].mail.as_str()),
        ("grp-2", "h@x.test")
    );
    assert_eq!(
        server.requests_to(&format!("{MT}/beta/teams/usergroups"))[0]
            .query("teamType")
            .as_deref(),
        Some("undefined")
    );

    // Its answer doesn't name the group: it is the group's.
    server.json(
        "PUT",
        &format!("{MT}/beta/teams/migrateGroup/grp-1"),
        200,
        json!({"threadId": "19:grp@thread.tacv2"}),
    );
    let c = create_from_group(&client, &groups[0]).await.unwrap();
    assert_eq!(
        (c.group_id.as_str(), c.thread_id.as_str()),
        ("grp-1", "19:grp@thread.tacv2")
    );
    assert_eq!(
        server.requests_to(&format!("{MT}/beta/teams/migrateGroup/"))[0].json(),
        group_body(&groups[0])
    );
    server.json(
        "PUT",
        &format!("{MT}/beta/teams/migrateGroup/grp-1"),
        409,
        json!({"error": "exists"}),
    );
    let e = create_from_group(&client, &groups[0]).await.unwrap_err();
    assert!(format!("{e:#}").starts_with("Create team: 409"), "{e:#}");
}

#[tokio::test]
async fn teams_to_join_are_suggested_found_and_joined() {
    let server = MockServer::start();
    let client = setup(&server);
    server.json(
        "GET",
        &format!("{MT}/beta/teams/suggested"),
        200,
        json!({"value": [{"groupId": "g1", "displayName": "Open", "accessType": "Public", "memberCount": 9,
            "relevantUsers": [{"id": "u1", "displayName": "Ann", "email": "a@x.test"}]}]}),
    );
    let s = suggested(&client).await.unwrap();
    assert_eq!(s.len(), 1);
    assert!(!s[0].private);
    assert_eq!(s[0].status, "NotJoined");
    assert_eq!(s[0].people[0]["name"], "Ann");
    let sent = server.requests_to(&format!("{MT}/beta/teams/suggested"));
    assert_eq!(sent[0].query("accessType").as_deref(), Some("All"));
    assert_eq!(sent[0].query("enableFallback").as_deref(), Some("true"));

    server.json(
        "GET",
        &format!("{MT}/beta/teams/find"),
        200,
        json!({"value": [{"id": "g2", "displayName": "Closed", "accessType": 1, "joinStatus": "Pending"}], "skipToken": "next"}),
    );
    let (found, skip) = find(&client, "ost team", "tok&1").await.unwrap();
    assert_eq!(skip, "next");
    assert!(found[0].private);
    assert_eq!(found[0].status, "Pending");
    let sent = server.requests_to(&format!("{MT}/beta/teams/find"));
    assert!(
        sent[0].url.contains("keywords=ost%20team&"),
        "{}",
        sent[0].url
    );
    assert_eq!(sent[0].query("skipToken").as_deref(), Some("tok&1"));
    assert_eq!(sent[0].query("top").as_deref(), Some("100"));

    server.json(
        "POST",
        &format!("{MT}/beta/teams/joinRequest/g%202"),
        200,
        json!({"status": "Joined"}),
    );
    assert_eq!(join(&client, "g 2").await.unwrap()["status"], "Joined");
    let sent = server.requests_to(&format!("{MT}/beta/teams/joinRequest/"));
    assert_eq!(sent[0].header("content-type"), Some("application/json"));
    assert!(sent[0].body.is_empty());

    server.json(
        "POST",
        &format!("{MT}/beta/teams/joinByCode"),
        200,
        json!({"skypeThreadId": "19:c@thread.tacv2", "isTeamOwnerApprovalRequired": false}),
    );
    let v = join_by_code(&client, "  abc123 ").await.unwrap();
    assert_eq!(v["skypeThreadId"], "19:c@thread.tacv2");
    let sent = server.requests_to(&format!("{MT}/beta/teams/joinByCode"));
    assert_eq!(
        sent[0].query("restrictJoinToPublicTeam").as_deref(),
        Some("true")
    );
    assert_eq!(sent[0].json(), json!("abc123"));

    // Teams' reply today: the JoinTeamInfo in `value` (a private team's,
    // as Teams web got it on 2026-12-13), returned unwrapped.
    server.json(
        "POST",
        &format!("{MT}/beta/teams/joinByCode"),
        200,
        json!({"value": {"isTeamOwnerApprovalRequired": true, "objectId": "19:t@thread.tacv2", "displayName": "OST TEST private",
                         "accessType": "Private", "skypeThreadId": "19:t@thread.tacv2", "description": "d", "siteInfo": {"groupId": "g-p"}},
               "type": "Microsoft.Teams.MiddleTier.TeamsAndChannels.Contracts.Models.JoinTeamInfo"}),
    );
    let v = join_by_code(&client, "priv123").await.unwrap();
    assert_eq!(v["isTeamOwnerApprovalRequired"], true);
    assert_eq!(v["displayName"], "OST TEST private");
    assert_eq!(v["siteInfo"]["groupId"], "g-p");

    server.json(
        "POST",
        &format!("{MT}/beta/teams/joinByCode"),
        404,
        json!({"errorCode": "InvalidCode"}),
    );
    let e = join_by_code(&client, "zzz").await.unwrap_err();
    assert!(format!("{e:#}").contains("InvalidCode"), "{e:#}");
    server.json("GET", &format!("{MT}/beta/teams/suggested"), 503, json!({}));
    let e = suggested(&client).await.unwrap_err();
    assert!(format!("{e:#}").starts_with("Teams for you: 503"), "{e:#}");
}
