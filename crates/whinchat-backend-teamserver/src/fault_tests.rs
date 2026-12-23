// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fault table of `docs/backend-contract.md` ("Faults") against Mattermost: a fault proxy
//! (`whinchat_tls::test_faults`) between the backend and the scripted server.

use std::sync::Arc;
use std::time::Duration;

use whinchat_protocol::{AccountId, Backend, ConversationId, ErrorKind};
use whinchat_tls::test_faults::{Fault, FaultProxy, table};

use crate::backend::TeamserverBackend;
use crate::client::Timing;
use crate::mock::{Mock, resp};
use crate::secret::{MemoryStore, SecretStore};
use crate::tests::{LAX, TOKEN, account, env, post_json, script, stored, town};

fn upstream(mock: &Mock) -> std::net::SocketAddr {
    mock.url()
        .trim_start_matches("http://")
        .parse()
        .expect("the mock's address")
}

/// A backend signed in on the HTTPS proxy, with the waits of a release.
fn through(proxy: &FaultProxy) -> (TeamserverBackend, AccountId) {
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&proxy.url(), TOKEN)).unwrap();
    let mut e = env(&secrets, None, vec![proxy.root_der()]);
    e.timing = Timing::default();
    let b = TeamserverBackend::build("p", e, Some(&proxy.url()), LAX).unwrap();
    (b, account())
}

fn kind(r: whinchat_protocol::Result<impl Sized>) -> Result<(), String> {
    r.map(|_| ()).map_err(|e| format!("{:?}", e.kind()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fault_table_holds_for_reading_the_list() {
    let mock = Mock::http().await;
    script(&mock);
    let proxy = FaultProxy::https(upstream(&mock));
    let (b, me) = through(&proxy);
    kind(b.conversations(&me, 5).await).expect("the list without a fault");
    let body =
        |code: u16| format!(r#"{{"id":"api.fault","message":"fault","status_code":{code}}}"#);
    let mut failed = Vec::new();
    for case in &table(body, Duration::from_secs(60)) {
        let o = proxy
            .run(case, "/api/v4/users/me/channels", || async {
                kind(b.conversations(&me, 5).await)
            })
            .await;
        eprintln!("mattermost {o}");
        if !o.pass {
            failed.push(o.to_string());
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// A send under a fault is tried a bounded number of times (the retries of a lost connection
/// carry the same `pending_post_id`, which the server keeps one post for).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_send_under_a_fault_is_never_doubled() {
    let mock = Mock::http().await;
    script(&mock);
    mock.on(
        "POST",
        "/posts",
        vec![resp(201, &post_json("p1", &town(), "me", "Hello", 5000))],
    );
    let proxy = FaultProxy::https(upstream(&mock));
    let (b, me) = through(&proxy);
    let c = ConversationId(town());
    for (fault, want) in [
        (Fault::status(500), ErrorKind::Network),
        (Fault::status(503), ErrorKind::Network),
        (Fault::Drop, ErrorKind::Network),
        (Fault::status(401), ErrorKind::SessionExpired),
    ] {
        let before = proxy.hits("POST /api/v4/posts");
        proxy.inject("POST /api/v4/posts", fault.clone(), usize::MAX);
        let e = b.send_message(&me, &c, "Hello").await.unwrap_err();
        proxy.clear();
        assert_eq!(e.kind(), want, "{fault:?}");
        let tries = proxy.hits("POST /api/v4/posts") - before;
        assert!((1..=3).contains(&tries), "{fault:?}: {tries} tries");
    }
    b.send_message(&me, &c, "Hello").await.unwrap();
}
