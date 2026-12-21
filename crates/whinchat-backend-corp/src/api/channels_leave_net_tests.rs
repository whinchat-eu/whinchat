// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Leaving a channel and a channel meeting's People suggestions against
//! the local test server (`src/test_support.rs`).

use super::*;
use crate::test_support::{self as ts, MockServer, Reply, signed_in_config};
use serde_json::json;

const CHAT: &str = "https://amer.ng.msg.teams.microsoft.com";
const MT: &str = "https://teams.microsoft.com/api/mt/amer";
const PROV: &str = "https://teams.microsoft.com/fabric/amer/templates/api";
const TEAM: &str = "19:leave-team@thread.tacv2";
const GROUP: &str = "00000000-0000-4000-8000-000000000016";

/// A signed-in client whose region has the provisioning service, and a
/// token endpoint that mints any audience's token.
fn start() -> (MockServer, TeamsClient) {
    let server = MockServer::start();
    let mut c = signed_in_config();
    let mut g = c.get_region_gtms().expect("regions");
    g["teamsAndChannelsProvisioningService"] = json!(format!("{PROV}/"));
    c.set_region_gtms(g);
    let client = server.sign_in_with(c);
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({"access_token": "minted", "token_type": "Bearer", "expires_in": 3600}),
    );
    (server, client)
}

fn thread(id: &str) -> String {
    format!("{CHAT}/v1/threads/{}", enc(id))
}

fn deletes(server: &MockServer) -> Vec<crate::test_support::Request> {
    server
        .requests()
        .into_iter()
        .filter(|r| r.method == "DELETE")
        .collect()
}

#[tokio::test]
async fn a_shared_channel_is_left_through_the_middle_tier() {
    let (server, client) = start();
    let ch = "19:leave-shared@thread.tacv2";
    server.json(
        "GET",
        &thread(ch),
        200,
        json!({"properties": {"threadSubType": "Standard"}}),
    );
    server.json("DELETE", &format!("{MT}/beta/teams/"), 200, json!({}));
    leave_channel(&client, TEAM, GROUP, ch).await.unwrap();
    let d = deletes(&server);
    assert_eq!(d.len(), 1);
    let me = format!("8:orgid:{}", ts::ME_OID);
    assert_eq!(
        d[0].url,
        format!(
            "{MT}/beta/teams/{}/channels/{}/members/{}",
            enc(TEAM),
            enc(ch),
            enc(&me)
        )
    );
    assert!(d[0].header("authorization").unwrap().starts_with("Bearer "));
    let t = &server.requests_to(&thread(ch))[0];
    assert_eq!(t.query("view").as_deref(), Some("msnp24Equivalent"));
}

#[tokio::test]
async fn a_private_channel_is_left_through_provisioning() {
    let (server, client) = start();
    let ch = "19:leave-private@thread.tacv2";
    server.json(
        "GET",
        &thread(ch),
        200,
        json!({"properties": {"threadSubType": "PrivateChannel", "substrateGroupId": "sub-g", "tenantid": "t1"}}),
    );
    server.json("DELETE", &format!("{PROV}/teams/"), 200, json!({}));
    leave_channel(&client, TEAM, GROUP, ch).await.unwrap();
    let d = deletes(&server);
    assert_eq!(d.len(), 1);
    assert!(
        d[0].url.starts_with(&format!(
            "{PROV}/teams/{GROUP}/channels/{}/users/{}",
            enc("OID:sub-g@t1"),
            enc(&format!("OID:{}@{}", ts::ME_OID, ts::TENANT))
        )),
        "{}",
        d[0].url
    );
    assert_eq!(d[0].query("forceSync").as_deref(), Some("false"));

    // Refused: said, as Teams' Leave channel.
    server.on("DELETE", &format!("{PROV}/teams/"), |_| Reply::status(403));
    let e = leave_channel(&client, TEAM, GROUP, ch).await.unwrap_err();
    assert!(format!("{e:#}").contains("Leave channel"), "{e:#}");
    // The channel unreadable: nothing is left.
    let gone = "19:leave-gone@thread.tacv2";
    server.json("GET", &thread(gone), 404, json!({}));
    assert!(leave_channel(&client, TEAM, GROUP, gone).await.is_err());
    assert_eq!(deletes(&server).len(), 2);
}

fn message(id: &str, from: &str, time: &str) -> serde_json::Value {
    json!({
        "id": id,
        "rootMessageId": id,
        "messagetype": "RichText/Html",
        "content": "<p>hi</p>",
        "from": format!("{CHAT}/v1/users/ME/contacts/{from}"),
        "imdisplayname": "Someone",
        "originalarrivaltime": time,
        "composetime": time,
    })
}

#[tokio::test]
async fn a_channel_meetings_suggestions_are_contributors_then_members() {
    let (server, client) = start();
    let ch = "19:first-people@thread.tacv2";
    server.json(
        "GET",
        &format!("{CHAT}/v1/users/ME/conversations/{}/messages", enc(ch)),
        200,
        json!({"messages": [
            message("100", "8:orgid:p1", "2026-01-01T10:00:00.000Z"),
            message("200", "8:orgid:p2", "2026-01-02T10:00:00.000Z"),
        ]}),
    );
    server.json(
        "GET",
        &format!("{}/members", thread(ch)),
        200,
        json!({"members": [{"id": "8:orgid:P1"}, {"id": "28:bot"}, {"id": "8:orgid:m1"}, {"id": "8:orgid:m2"}]}),
    );
    let profiles = format!("{MT}/beta/users/fetchShortProfile");
    server.json(
        "POST",
        &profiles,
        200,
        json!({"value": [
            {"mri": "8:orgid:p1", "displayName": "Pat"},
            {"mri": "8:orgid:p2", "displayName": "Pia"},
            {"mri": "8:orgid:m1", "displayName": "Max"},
        ]}),
    );
    let got = channel_people_first(&client, ch, 3).await.unwrap();
    assert_eq!(
        got,
        [
            ("8:orgid:p2".to_string(), "Pia".to_string()),
            ("8:orgid:p1".to_string(), "Pat".to_string()),
            ("8:orgid:m1".to_string(), "Max".to_string()),
        ]
    );
    // Contributors enough: the members aren't asked; someone without a
    // name has none.
    let before = server.requests_to(&format!("{}/members", thread(ch))).len();
    let one = channel_people_first(&client, ch, 1).await.unwrap();
    assert_eq!(one, [("8:orgid:p2".to_string(), "Pia".to_string())]);
    assert_eq!(
        server.requests_to(&format!("{}/members", thread(ch))).len(),
        before
    );
    let five = channel_people_first(&client, ch, 5).await.unwrap();
    assert_eq!(five.len(), 4);
    assert_eq!(five[3], ("8:orgid:m2".to_string(), String::new()));
}
