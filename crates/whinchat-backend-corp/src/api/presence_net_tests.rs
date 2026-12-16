// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Presence requests against the test server.

use super::*;
use crate::config::Config;
use crate::identity::{AccountIdentity, AccountKind};
use crate::test_support::{MockServer, Reply, signed_in_config};
use serde_json::json;

const UPS: &str = "https://presence.teams.microsoft.com";
const LIVE_UPS: &str = "https://ups.teams.live.com/ups/emea";

/// Azure AD's answer to every token mint (the presence audience).
fn mint(server: &MockServer) {
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({"access_token": "test-minted", "token_type": "Bearer", "expires_in": 3600}),
    );
}

fn has_bearer(req: &crate::test_support::Request) {
    let auth = req.header("authorization").unwrap_or_default();
    assert!(
        auth.starts_with("Bearer ") && auth.len() > 7,
        "no bearer: {auth:?}"
    );
}

/// A Teams free account whose regional settings name its presence service.
fn personal_config(ups: Option<&str>) -> Config {
    let mut c = signed_in_config();
    c.set_identity(AccountIdentity {
        kind: AccountKind::Personal,
        mri: "8:live:.cid.1a2b3c4d5e6f7081".into(),
        object_id: "00000000-0000-0000-1a2b-3c4d5e6f7081".into(),
        tenant_id: None,
        display_name: Some("OST Personal 1".into()),
        upn: None,
    });
    c.tenant_id = None;
    c.auth_flow = Some(crate::auth::TEAMS_LIVE_FLOW.into());
    let mut gtms = json!({"chatService": "https://teams.live.com/api/chatsvc/consumer"});
    if let Some(u) = ups {
        gtms["presenceUPS"] = u.into();
    }
    c.set_region_gtms(gtms);
    c
}

fn http() -> reqwest::Client {
    crate::auth::token_hosts::http_client()
}

#[tokio::test]
async fn your_presence_from_graph_and_the_cli_status_choices() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        "https://graph.microsoft.com/v1.0/me/presence",
        200,
        json!({"availability": "Busy", "activity": "InAMeeting"}),
    );
    let p = get_presence_data(&client).await.unwrap();
    assert_eq!(
        (p.availability.as_str(), p.activity.as_str()),
        ("Busy", "InAMeeting")
    );
    assert_eq!(
        server
            .requests_to("https://graph.microsoft.com/v1.0/me/presence")
            .len(),
        1
    );
    server.json(
        "GET",
        "https://graph.microsoft.com/v1.0/me/presence",
        200,
        json!({"availability": "Busy"}),
    );
    assert!(get_presence_data(&client).await.is_err());

    let set = "https://graph.microsoft.com/v1.0/me/presence/setUserPreferredPresence";
    server.json("POST", set, 200, json!({}));
    for (status, availability, activity) in [
        ("available", "Available", "Available"),
        ("Busy", "Busy", "InACall"),
        ("dnd", "DoNotDisturb", "Presenting"),
        ("donotdisturb", "DoNotDisturb", "Presenting"),
        ("away", "Away", "Away"),
        ("offline", "Offline", "OffWork"),
    ] {
        set_presence(status).await.unwrap();
        let sent = server.requests_to(set);
        let body = sent.last().unwrap().json();
        assert_eq!(
            body,
            json!({"sessionId": "whinchat", "availability": availability,
                   "activity": activity, "expirationDuration": "PT1H"})
        );
    }
    let before = server.requests().len();
    let err = set_presence("sleepy").await.unwrap_err();
    assert!(format!("{err}").contains("Unknown status: sleepy"));
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn forcing_a_status_puts_teams_body_with_its_expiry() {
    let server = MockServer::start();
    server.sign_in();
    mint(&server);
    let url = format!("{UPS}/v1/me/forceavailability/");
    server.json("PUT", &url, 200, json!({}));
    let until = jiff::Timestamp::from_second(1_800_000_000)
        .unwrap()
        .to_zoned_datetime(jiff::tz::TimeZone::UTC);
    force_availability_until(&http(), Some("Offline"), Some(until))
        .await
        .unwrap();
    force_availability(&http(), Some("Busy")).await.unwrap();
    force_availability(&http(), None).await.unwrap();
    let sent = server.requests_to(&url);
    assert_eq!(sent.len(), 3);
    assert_eq!(
        sent[0].json(),
        json!({"availability": "Offline", "activity": "OffWork",
               "desiredExpirationTime": "2027-01-15T08:00:00.000Z"})
    );
    has_bearer(&sent[0]);
    assert_eq!(sent[0].header("x-skypetoken"), None);
    assert_eq!(sent[1].json(), json!({"availability": "Busy"}));
    assert!(sent[2].body.is_empty());
    assert_eq!(sent[2].header("content-length"), Some("0"));

    // Unknown statuses aren't sent; refusals are errors.
    let err = force_availability(&http(), Some("Sleeping"))
        .await
        .unwrap_err();
    assert!(format!("{err}").contains("Unknown status"));
    assert_eq!(server.requests_to(&url).len(), 3);
    server.json("PUT", &url, 403, json!({}));
    let err = force_availability(&http(), Some("Away")).await.unwrap_err();
    assert!(format!("{err}").contains("HTTP 403"));
}

#[tokio::test]
async fn work_locations_and_status_notes_go_to_the_presence_service() {
    let server = MockServer::start();
    server.sign_in();
    mint(&server);
    let loc = format!("{UPS}/v1/me/workLocation/");
    server.json("PUT", &loc, 200, json!({}));
    set_work_location(&http(), Some("Office")).await.unwrap();
    set_work_location(&http(), None).await.unwrap();
    let sent = server.requests_to(&loc);
    assert_eq!(sent[0].json()["location"], 1);
    assert!(
        sent[0].json()["expirationTime"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    assert_eq!(sent[1].json(), json!({"location": 0}));
    assert!(set_work_location(&http(), Some("Moon")).await.is_err());
    assert_eq!(server.requests_to(&loc).len(), 2);
    server.json("PUT", &loc, 500, json!({}));
    let err = set_work_location(&http(), Some("Remote"))
        .await
        .unwrap_err();
    assert!(format!("{err}").contains("HTTP 500"));

    let note = format!("{UPS}/v1/me/publishnote");
    server.json("PUT", &note, 200, json!({}));
    publish_note(&http(), "Back <soon> & later", true, None)
        .await
        .unwrap();
    let sent = server.requests_to(&note);
    let body = sent[0].json();
    assert_eq!(
        body["message"],
        "<p>Back &lt;soon&gt; &amp; later</p><pinnednote></pinnednote>"
    );
    assert!(body["expiry"].as_str().unwrap().starts_with("99"));
    assert_eq!(
        sent[0].header("x-ms-client-caller"),
        Some("set-status-note")
    );
    assert_eq!(sent[0].header("x-ms-endpoint-id"), None);
    assert_eq!(
        sent[0].header("x-ms-client-user-agent"),
        Some("Teams-V2-Desktop")
    );
    server.json("PUT", &note, 429, json!({}));
    let err = publish_note(&http(), "", false, None).await.unwrap_err();
    assert!(format!("{err}").contains("HTTP 429"));
}

#[tokio::test]
async fn teams_free_presence_goes_to_its_ups_with_the_skype_token() {
    let server = MockServer::start();
    server.sign_in_with(personal_config(Some(&format!("{LIVE_UPS}/"))));
    let force = format!("{LIVE_UPS}/v1/me/forceavailability/");
    server.json("PUT", &force, 200, json!({}));
    force_availability(&http(), Some("Away")).await.unwrap();
    let sent = server.requests_to(&force);
    assert_eq!(sent[0].header("authorization"), Some("Bearer test-access"));
    assert_eq!(sent[0].header("x-skypetoken"), Some("test-skype"));
    assert_eq!(
        sent[0].header("x-ms-client-consumer-type"),
        Some("teams4life")
    );

    // Its status message is plain text, at most 280 characters.
    let note = format!("{LIVE_UPS}/v1/me/publishnote");
    server.json("PUT", &note, 200, json!({}));
    let long = "x".repeat(300);
    publish_note(&http(), &long, true, None).await.unwrap();
    let body = server.requests_to(&note)[0].json();
    assert_eq!(body["message"].as_str().unwrap().len(), 280);

    // Lookups read its notes as typed.
    let get = format!("{LIVE_UPS}/v1/presence/getpresence/");
    server.json(
        "POST",
        &get,
        200,
        json!([{"mri": "8:live:.cid.1", "presence": {"availability": "Away",
                 "note": {"message": "a <b> & c"}}}]),
    );
    let got = get_presences(&http(), &["8:live:.cid.1".into()])
        .await
        .unwrap();
    assert_eq!(got[0].note_text, "a <b> & c");
    assert_eq!(got[0].availability, "Away");

    // Teams free reports activity over the socket: no heartbeat request.
    // (The endpoint state is shared, so it may have no epid here: either
    // way nothing is sent.)
    let before = server.requests().len();
    heartbeat(&http()).await.unwrap();
    assert!(
        server
            .requests()
            .iter()
            .skip(before)
            .all(|r| !r.url.contains("reportmyactivity"))
    );

    // Without (or with a foreign) regional address: Teams free's default.
    let default = "https://teams.live.com/ups/global/v1/me/forceavailability/";
    server.json("PUT", default, 200, json!({}));
    server.sign_in_with(personal_config(None));
    force_availability(&http(), None).await.unwrap();
    server.sign_in_with(personal_config(Some("https://evil.test/ups")));
    force_availability(&http(), None).await.unwrap();
    assert_eq!(server.requests_to(default).len(), 2);
}

#[tokio::test]
async fn presence_lookups_go_in_batches_and_survive_a_failed_one() {
    let server = MockServer::start();
    server.sign_in();
    mint(&server);
    assert!(get_presences(&http(), &[]).await.unwrap().is_empty());
    assert!(server.requests().is_empty());

    let url = format!("{UPS}/v1/presence/getpresence/");
    server.on("POST", &url, |req| {
        let asked = req.json();
        let list = asked.as_array().unwrap();
        if list.len() == PRESENCE_BATCH {
            return Reply::status(500);
        }
        Reply::json(
            200,
            serde_json::Value::Array(
                list.iter()
                    .map(|m| {
                        json!({"mri": m["mri"], "presence": {
                            "availability": "Available", "activity": "Available",
                            "note": {"message": "<p>hi</p><pinnednote></pinnednote>",
                                     "expiry": "9999-12-31T00:00:00.000Z"},
                            "workLocation": {"location": "Unknown"}}})
                    })
                    .collect(),
            ),
        )
    });
    let mris: Vec<String> = (0..PRESENCE_BATCH + 2)
        .map(|i| format!("8:orgid:{i}"))
        .collect();
    let got = get_presences(&http(), &mris).await.unwrap();
    assert_eq!(got.len(), 2, "the second batch's people");
    assert_eq!(got[0].mri, format!("8:orgid:{PRESENCE_BATCH}"));
    assert!(got[0].note_pinned);
    assert_eq!(got[0].note_text, "hi");
    assert_eq!(got[0].work_location, "");
    let sent = server.requests_to(&url);
    assert_eq!(sent.len(), 2);
    has_bearer(&sent[0]);

    // Every batch failing is an error.
    let err = get_presences(&http(), &mris[..PRESENCE_BATCH])
        .await
        .unwrap_err();
    assert!(format!("{err}").contains("HTTP 500"));
    server.on("POST", &url, |_| Reply::text(200, "nope"));
    assert!(get_presences(&http(), &mris[..1]).await.is_err());
}

/// The endpoint state is the process's, so its whole life runs in one test.
#[tokio::test]
async fn the_endpoint_is_published_kept_alive_and_removed_as_teams_does() {
    let server = MockServer::start();
    server.sign_in();
    mint(&server);
    let ep = format!("{UPS}/v1/me/endpoints/");
    let beat = format!("{UPS}/v1/me/reportmyactivity/");
    server.json("PUT", &ep, 200, json!({}));
    server.json("POST", &beat, 200, json!({}));
    set_machine_locked(false);
    let mut changes = changes();
    let epid = uuid::Uuid::new_v4().to_string();

    // A new epid: created as Teams creates it.
    publish_endpoint(&http(), &epid).await.unwrap();
    let sent = server.requests_to(&ep);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].text(),
        format!(
            r#"{{"id":"{epid}","availability":"Available","activity":"Available","activityReporting":"Transport","deviceType":"Desktop"}}"#
        )
    );
    assert_eq!(sent[0].header("x-ms-endpoint-id"), Some(epid.as_str()));
    assert_eq!(
        sent[0].header("x-ms-client-caller"),
        Some("presence-sync-strategy:TrouterStateChanged")
    );
    assert_eq!(sent[0].header("content-type"), Some("application/json"));
    assert!(sent[0].header("x-ms-correlation-id").is_some());
    has_bearer(&sent[0]);
    // The same epid soon after: not again.
    publish_endpoint(&http(), &epid).await.unwrap();
    assert_eq!(server.requests_to(&ep).len(), 1);

    // A call: published once per change.
    set_call_state(&http(), CallState::InCall).await;
    set_call_state(&http(), CallState::InCall).await;
    set_call_state(&http(), CallState::Presenting).await;
    set_call_state(&http(), CallState::NotInCall).await;
    let sent = server.requests_to(&ep);
    assert_eq!(sent.len(), 4);
    assert_eq!(
        sent[1].text(),
        format!(
            r#"{{"availability":"Busy","activity":"InACall","id":"{epid}","activityReporting":"Transport","deviceType":"Desktop"}}"#
        )
    );
    assert_eq!(
        sent[1].header("x-ms-client-caller"),
        Some("calling-state-changed")
    );
    assert!(
        sent[2]
            .text()
            .contains(r#""availability":"DoNotDisturb","activity":"Presenting""#)
    );
    assert!(sent[3].text().starts_with(r#"{"availability":"Available""#));

    // A state change publishes the pair, activity first.
    publish_state(&http()).await.unwrap();
    let sent = server.requests_to(&ep);
    assert_eq!(
        sent[4].text(),
        format!(
            r#"{{"id":"{epid}","activity":"Available","availability":"Available","activityReporting":"Transport","deviceType":"Desktop"}}"#
        )
    );
    assert_eq!(
        sent[4].header("x-ms-client-caller"),
        Some("presence-sync-strategy:AppStateChanged")
    );

    // Heartbeats while unlocked.
    heartbeat(&http()).await.unwrap();
    let sent = server.requests_to(&beat);
    assert_eq!(
        sent[0].json(),
        json!({"endpointId": epid, "isActive": true})
    );
    assert_eq!(
        sent[0].header("x-ms-client-caller"),
        Some("presence-heartbeat")
    );

    // Locked: nothing is published or reported.
    set_machine_locked(true);
    assert!(changes.has_changed().unwrap());
    assert!(changes.borrow_and_update().locked);
    publish_state(&http()).await.unwrap();
    heartbeat(&http()).await.unwrap();
    let other = uuid::Uuid::new_v4().to_string();
    publish_endpoint(&http(), &other).await.unwrap();
    assert_eq!(server.requests_to(&ep).len(), 5);
    assert_eq!(server.requests_to(&beat).len(), 1);
    set_machine_locked(false);
    publish_endpoint(&http(), &epid).await.unwrap();
    assert_eq!(server.requests_to(&ep).len(), 6, "a new epid again");

    // A heartbeat answered 404: the endpoint is created again.
    server.json("POST", &beat, 404, json!({}));
    heartbeat(&http()).await.unwrap();
    assert_eq!(server.requests_to(&ep).len(), 7);
    server.json("POST", &beat, 500, json!({}));
    assert!(heartbeat(&http()).await.is_err());

    // A refused publish is an error.
    server.json("PUT", &ep, 503, json!({}));
    let err = publish_state(&http()).await.unwrap_err();
    assert!(format!("{err}").contains("503"));
    // A refused call-state publish is only logged.
    set_call_state(&http(), CallState::InCall).await;
    set_call_state(&http(), CallState::NotInCall).await;

    // Sign-out removes the endpoint.
    let del = format!("{UPS}/v1/me/endpoints/{epid}");
    server.json("DELETE", &del, 200, json!({}));
    delete_endpoint(&http()).await.unwrap();
    let sent = server.requests_to(&del);
    assert_eq!(sent[0].header("x-ms-client-caller"), Some("sign-out"));
    assert_eq!(sent[0].header("x-ms-endpoint-id"), Some(epid.as_str()));
}

/// Switching presence off stops every request to the presence service, also
/// those of a push loop that is already running; a lookup, a status, a
/// heartbeat and a subscription all stay local.
#[tokio::test]
async fn switched_off_presence_sends_nothing_to_the_presence_service() {
    let server = MockServer::start();
    mint(&server);
    server.json("PUT", UPS, 200, json!({}));
    server.json("POST", UPS, 200, json!({}));
    server.json("DELETE", UPS, 200, json!({}));
    let instance = crate::instance::Instance::new(Some("presence-off")).unwrap();
    instance.run(|| server.sign_in());
    crate::instance::scope(instance.clone(), async {
        let epid = uuid::Uuid::new_v4().to_string();
        let mris = vec!["8:orgid:demo-user".to_string()];
        set_machine_locked(false);
        // On: the endpoint is published.
        publish_endpoint(&http(), &epid).await.unwrap();
        assert_eq!(server.requests_to(UPS).len(), 1);

        crate::security::Guard::current().set_privacy(whinchat_protocol::PrivacySettings {
            disabled_features: [whinchat_protocol::privacy::feature::PRESENCE.to_string()].into(),
            ..Default::default()
        });
        let sent = server.requests_to(UPS).len();
        publish_endpoint(&http(), &uuid::Uuid::new_v4().to_string())
            .await
            .unwrap();
        publish_state(&http()).await.unwrap();
        heartbeat(&http()).await.unwrap();
        set_call_state(&http(), CallState::InCall).await;
        pushes_started("https://trouter.example.invalid/v4/f/abc/", &epid);
        subscribe_pushes(
            &http(),
            "https://trouter.example.invalid/v4/f/abc/",
            &epid,
            Some("8:orgid:demo-me"),
        )
        .await;
        follow(&http(), mris.clone()).await;
        assert!(get_presences(&http(), &mris).await.is_err());
        assert!(force_availability(&http(), Some("Busy")).await.is_err());
        assert_eq!(server.requests_to(UPS).len(), sent, "nothing was sent");

        pushes_stopped();
    })
    .await;
}
