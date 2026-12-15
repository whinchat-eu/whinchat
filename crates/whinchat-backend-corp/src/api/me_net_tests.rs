// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! `/me` against the test server.

use super::*;
use crate::identity::{AccountIdentity, AccountKind};
use crate::test_support::{MockServer, signed_in_config};
use serde_json::json;

#[tokio::test]
async fn a_work_account_reads_graph_me() {
    let server = MockServer::start();
    let client = server.sign_in();
    let me = "https://graph.microsoft.com/v1.0/me";
    server.json(
        "GET",
        me,
        200,
        json!({"id": "u1", "displayName": "Ann Lee", "mail": "ann@x.test"}),
    );
    let info = whoami_data(&client).await.unwrap();
    assert_eq!(
        (
            info.id.as_str(),
            info.display_name.as_str(),
            info.mail.as_deref()
        ),
        ("u1", "Ann Lee", Some("ann@x.test"))
    );
    assert_eq!(
        server.requests_to(me)[0].header("authorization"),
        Some("Bearer test-graph")
    );
    assert_eq!(server.requests_to(me).len(), 1);

    // No name: "User"; no id: an error; a refusal: an error.
    server.json("GET", me, 200, json!({"id": "u1"}));
    let info = whoami_data(&client).await.unwrap();
    assert_eq!((info.display_name.as_str(), info.mail), ("User", None));
    server.json("GET", me, 200, json!({"displayName": "x"}));
    assert!(whoami_data(&client).await.is_err());
    server.json("GET", me, 403, json!({}));
    assert!(whoami_data(&client).await.is_err());
}

#[tokio::test]
async fn a_personal_account_is_read_from_its_sign_in() {
    let server = MockServer::start();
    let mut c = signed_in_config();
    let mut id = AccountIdentity {
        kind: AccountKind::Personal,
        mri: "8:live:.cid.1".into(),
        object_id: "00000000-0000-0000-0000-000000000001".into(),
        tenant_id: None,
        display_name: Some("OST Personal 1".into()),
        upn: Some("p1@outlook.test".into()),
    };
    c.set_identity(id.clone());
    let client = server.sign_in_with(c.clone());
    let info = whoami_data(&client).await.unwrap();
    assert_eq!(info.display_name, "OST Personal 1");
    assert_eq!(info.mail.as_deref(), Some("p1@outlook.test"));
    assert_eq!(info.id, id.object_id);
    // The sign-in name stands in for a missing name, then "User".
    id.display_name = None;
    c.set_identity(id.clone());
    let client = server.sign_in_with(c.clone());
    assert_eq!(
        whoami_data(&client).await.unwrap().display_name,
        "p1@outlook.test"
    );
    id.upn = None;
    c.set_identity(id);
    let client = server.sign_in_with(c);
    assert_eq!(whoami_data(&client).await.unwrap().display_name, "User");
    assert!(server.requests().is_empty(), "Graph's /me isn't asked");
}
