// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fault table of `docs/backend-contract.md` ("Faults") against Talk: a fault proxy
//! (`whinchat_tls::test_faults`) between the backend and the scripted server.

use std::sync::Arc;
use std::time::Duration;

use whinchat_protocol::{AccountId, Backend, ConversationId, ErrorKind, SecurityPolicy};
use whinchat_tls::test_faults::{Fault, FaultProxy, table};

use crate::backend::TalkBackend;
use crate::client::{Env, Timing};
use crate::mock::{Mock, ocs, resp};
use crate::secret::{MemoryStore, Secret, SecretStore, Stored};
use crate::server::Server;

const LAX: SecurityPolicy = SecurityPolicy {
    allow_unprotected: true,
    require_quantum_safe: false,
};
const ROOMS: &str = "/ocs/v2.php/apps/spreed/api/v4/room";
const CHAT: &str = "/ocs/v2.php/apps/spreed/api/v1/chat";

fn upstream(mock: &Mock) -> std::net::SocketAddr {
    mock.url()
        .trim_start_matches("http://")
        .parse()
        .expect("the mock's address")
}

/// A backend signed in on the HTTPS proxy in front of `mock`.
fn through(proxy: &FaultProxy) -> (TalkBackend, AccountId) {
    let secrets = Arc::new(MemoryStore::default());
    let stored = Stored {
        server: Server::parse(&proxy.url(), LAX)
            .unwrap()
            .as_str()
            .to_string(),
        user: "alice".into(),
        display_name: "Demo alice".into(),
        work: false,
        app_password: Secret::new("APP-SECRET-faults"),
    };
    secrets
        .set(&serde_json::to_string(&stored).unwrap())
        .unwrap();
    let env = Env {
        secrets,
        state_dir: None,
        extra_roots: vec![proxy.root_der()],
        direct: true,
        timing: Timing::default(),
    };
    let b = TalkBackend::build("p1", env, Some(&proxy.url()), LAX).unwrap();
    (b, AccountId("alice".into()))
}

fn kind(r: whinchat_protocol::Result<impl Sized>) -> Result<(), String> {
    r.map(|_| ()).map_err(|e| format!("{:?}", e.kind()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fault_table_holds_for_reading_the_list() {
    let mock = Mock::http();
    mock.on(
        "GET",
        ROOMS,
        vec![ocs(
            r#"[{"token":"r1","type":1,"displayName":"Demo Bob","unreadMessages":0,"lastActivity":300,"lastMessage":[]}]"#,
        )],
    );
    let proxy = FaultProxy::https(upstream(&mock));
    let (b, me) = through(&proxy);
    kind(b.conversations(&me, 5).await).expect("the list without a fault");
    // One case after the other; the one without an answer waits for the request timeout.
    let cases = table(|_| "{}".into(), Duration::from_secs(60));
    let mut results = Vec::new();
    for case in &cases {
        let o = proxy
            .run(case, "/apps/spreed/api/v4/room", || async {
                kind(b.conversations(&me, 5).await)
            })
            .await;
        eprintln!("talk {o}");
        results.push(o);
    }
    let failed: Vec<String> = results
        .iter()
        .filter(|o| !o.pass)
        .map(ToString::to_string)
        .collect();
    assert!(failed.is_empty(), "{failed:#?}");
}

/// A send under a fault goes out once at most: no retry that could double it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_send_under_a_fault_is_never_doubled() {
    let mock = Mock::http();
    mock.on("POST", &format!("{CHAT}/r1"), vec![resp(201, "{}")]);
    let proxy = FaultProxy::https(upstream(&mock));
    let (b, me) = through(&proxy);
    let c = ConversationId("r1".into());
    for (fault, want) in [
        (Fault::status(500), ErrorKind::Network),
        (Fault::status(503), ErrorKind::Network),
        (Fault::status_retry_after(429, "1"), ErrorKind::RateLimited),
        (Fault::Drop, ErrorKind::Network),
        (Fault::status(401), ErrorKind::SessionExpired),
    ] {
        let before = mock.requests_to(&format!("{CHAT}/r1")).len();
        let sent = proxy.hits("POST /ocs/v2.php/apps/spreed/api/v1/chat/r1");
        proxy.inject("POST", fault.clone(), usize::MAX);
        let e = b.send_message(&me, &c, "Hello").await.unwrap_err();
        proxy.clear();
        assert_eq!(e.kind(), want, "{fault:?}");
        assert_eq!(
            proxy.hits("POST /ocs/v2.php/apps/spreed/api/v1/chat/r1") - sent,
            1,
            "{fault:?}: sent once"
        );
        assert_eq!(mock.requests_to(&format!("{CHAT}/r1")).len(), before);
    }
    b.send_message(&me, &c, "Hello").await.unwrap();
}
