// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The guard and the unread counts belong to an instance: two instances
//! with different rules behave differently in one process, also when a
//! connection is made by a task that carries no instance. A local test
//! server stands in for the services (nothing leaves the machine).

use whinchat_protocol::{PrivacySettings, SecurityPolicy};

use crate::auth::token_hosts::plain_client;
use crate::instance::Instance;
use crate::security::Guard;
use crate::test_support::MockServer;
use crate::unread::UnreadTracker;

/// A host of an optional flow (the GIF service).
const GIF_URL: &str = "https://media.giphy.com/media/demo.gif";

/// Whether a request error went down with a refusal of the guard.
fn refused_as(e: &reqwest::Error, what: &str) -> bool {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(err) = cur {
        if format!("{err:?}").contains(what) {
            return true;
        }
        cur = err.source();
    }
    false
}

fn gifs_off() -> PrivacySettings {
    PrivacySettings {
        disabled_features: ["gifs".to_string()].into(),
        ..PrivacySettings::default()
    }
}

#[tokio::test]
async fn two_instances_with_different_rules_behave_differently() {
    let server = MockServer::start();
    server.json("GET", GIF_URL, 200, serde_json::json!({}));
    let a = Instance::new(Some("guard-a")).unwrap();
    let b = Instance::new(Some("guard-b")).unwrap();
    a.run(|| Guard::current().set_privacy(gifs_off()));
    let (ca, cb) = (a.run(plain_client), b.run(plain_client));

    // A's switched-off feature is refused; B, with it on, connects.
    let e = ca.get(GIF_URL).send().await.unwrap_err();
    assert!(refused_as(&e, "FeatureOff"), "A: {e:?}");
    assert_eq!(cb.get(GIF_URL).send().await.unwrap().status(), 200);
    assert!(a.run(|| Guard::current().traffic().recent()).is_empty());
    let log = b.run(|| Guard::current().traffic().recent());
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].host, "media.giphy.com");

    // A client keeps the rules of the instance it was made for: used while
    // another instance is current, or by a task that has none (as hyper's
    // own tasks), it is A's still, and B's is B's.
    let again = b.run(|| ca.get(GIF_URL).send()).await.unwrap_err();
    assert!(
        refused_as(&again, "FeatureOff"),
        "A's client in B: {again:?}"
    );
    let (ca2, cb2) = (ca.clone(), cb.clone());
    let outside = tokio::spawn(async move { ca2.get(GIF_URL).send().await })
        .await
        .unwrap()
        .unwrap_err();
    assert!(
        refused_as(&outside, "FeatureOff"),
        "A's client outside: {outside:?}"
    );
    let outside = tokio::spawn(async move { cb2.get(GIF_URL).send().await })
        .await
        .unwrap();
    assert_eq!(outside.unwrap().status(), 200);

    // The policy is the instance's own too: plain http is refused for A
    // and let through (to the local server, which then fails the plain
    // request on its own) for B.
    b.run(|| {
        Guard::current().set_policy(SecurityPolicy {
            allow_unprotected: true,
            ..SecurityPolicy::default()
        });
    });
    let url = "http://media.giphy.com/media/demo.gif";
    let e = cb.get(url).send().await.unwrap_err();
    assert!(!refused_as(&e, "Unprotected"), "B: {e:?}");
    let e = ca.get(url).send().await.unwrap_err();
    assert!(refused_as(&e, "Unprotected"), "A: {e:?}");
}

#[test]
fn the_unread_counts_and_the_guard_are_the_instances_own() {
    let a = Instance::new(Some("own-a")).unwrap();
    let b = Instance::new(Some("own-b")).unwrap();
    a.run(|| UnreadTracker::current().replace_all([("19:x@thread.v2".to_string(), 3)]));
    assert_eq!(a.run(|| UnreadTracker::current().get("19:x@thread.v2")), 3);
    assert_eq!(b.run(|| UnreadTracker::current().get("19:x@thread.v2")), 0);
    a.run(|| Guard::current().set_privacy(gifs_off()));
    assert!(!a.run(|| Guard::current().feature_allowed("gifs")));
    assert!(b.run(|| Guard::current().feature_allowed("gifs")));
}
