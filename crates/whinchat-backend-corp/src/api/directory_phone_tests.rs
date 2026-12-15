// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! A phone number picked in a call's People picker, looked up as Teams
//! does (its pstnAssignment, then the person's profile) against the local
//! test server: the Teams user it belongs to, shown by name; a number
//! that's no one's, or not a number, rung as it is.

use super::*;
use crate::test_support::{MockServer, Reply};
use serde_json::json;

const MT: &str = "https://teams.microsoft.com/api/mt/amer";

#[tokio::test]
async fn a_number_finds_its_teams_user() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.mint_tokens();
    let oid = "00000000-0000-4000-8000-000000000028";
    server.json(
        "GET",
        &format!("{MT}/beta/phone/numbers/+15550101/teamsidentity"),
        200,
        json!({"objectId": oid}),
    );
    server.json(
        "POST",
        &format!("{MT}/beta/users/fetchShortProfile"),
        200,
        json!({"value": [{"mri": format!("8:orgid:{oid}"), "displayName": "Pat Phone",
                          "email": "pat.phone@contoso.test", "userPrincipalName": "pat@contoso.test"}]}),
    );
    let p = phone_person(&client, "+15550101").await.unwrap().unwrap();
    assert_eq!(p.mri, format!("8:orgid:{oid}"));
    assert_eq!(p.object_id, oid);
    assert_eq!(p.name, "Pat Phone");
    assert_eq!(p.mail, "pat.phone@contoso.test");
    assert_eq!(p.detail, "PAT.PHONE");
    assert_eq!(p.upn, "pat@contoso.test");
    let asked = &server.requests_to(&format!("{MT}/beta/phone/numbers/"))[0];
    assert!(
        asked
            .header("authorization")
            .is_some_and(|a| a.starts_with("Bearer ")),
        "{:?}",
        asked.header("authorization")
    );
}

#[tokio::test]
async fn a_number_no_one_has_or_not_a_number() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.mint_tokens();
    server.on(
        "GET",
        &format!("{MT}/beta/phone/numbers/+15550102/"),
        |_| Reply::json(404, json!({"message": "Phone is not found"})),
    );
    server.json(
        "GET",
        &format!("{MT}/beta/phone/numbers/+15550103/"),
        503,
        json!({}),
    );
    // A personal account's id isn't a work user: rung as a number.
    server.json(
        "GET",
        &format!("{MT}/beta/phone/numbers/+15550104/"),
        200,
        json!({"mri": "8:live:.cid.1"}),
    );
    assert!(phone_person(&client, "+15550102").await.unwrap().is_none());
    assert!(phone_person(&client, "+15550104").await.unwrap().is_none());
    let e = phone_teams_identity(&client, "+15550103")
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "Phone number lookup: HTTP 503");
    for bad in ["15550100", "+", "+1555x", "+123456789012345678901"] {
        let e = phone_teams_identity(&client, bad).await.unwrap_err();
        assert_eq!(e.to_string(), "Not an E.164 number", "{bad}");
    }
    // A known number whose profile has no name: the number stays.
    let oid = "00000000-0000-4000-8000-000000000029";
    server.json(
        "GET",
        &format!("{MT}/beta/phone/numbers/+15550105/"),
        200,
        json!({"mri": format!("8:orgid:{oid}")}),
    );
    server.json(
        "POST",
        &format!("{MT}/beta/users/fetchShortProfile"),
        200,
        json!({"value": [{"mri": format!("8:orgid:{oid}"), "displayName": ""}]}),
    );
    assert!(phone_person(&client, "+15550105").await.unwrap().is_none());
}
