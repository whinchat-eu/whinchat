// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fault table of `docs/backend-contract.md` ("Faults") against Teams: a fault proxy
//! (`whinchat_tls::test_faults`) between the backend and the local test server
//! ([`crate::test_support::MockServer`]).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::json;
use whinchat_protocol::{AccountId, Backend, ConversationId, ErrorKind};
use whinchat_tls::test_faults::{Fault, FaultProxy, table};

use crate::corp_backend::CorpBackend;
use crate::test_support::MockServer;

const CONV: &str = "19:a@thread.v2";
const CONV_URL: &str =
    "https://amer.ng.msg.teams.microsoft.com/v1/users/ME/conversations/19%3Aa%40thread.v2";
const MESSAGES: &str = "/v1/users/ME/conversations/19%3Aa%40thread.v2/messages";

fn backend() -> CorpBackend {
    static N: AtomicU64 = AtomicU64::new(0);
    let b = CorpBackend::with_profile(&format!("faults-{}", N.fetch_add(1, Ordering::Relaxed)))
        .unwrap();
    b.instance().run(|| {
        crate::config::test_config::set(Some(crate::test_support::signed_in_config()));
    });
    b
}

fn me() -> AccountId {
    AccountId(crate::test_support::ME_OID.into())
}

/// The test server, and a fault proxy in front of it that this thread's clients talk to.
fn rig() -> (MockServer, FaultProxy) {
    let server = MockServer::start();
    let ca = whinchat_tls::pem_to_der(server.ca_pem()).unwrap();
    let proxy = FaultProxy::https_to_https(server.address(), &ca);
    let addr: std::net::SocketAddr = format!("127.0.0.1:{}", proxy.port()).parse().unwrap();
    crate::auth::token_hosts::test_route::set(Some((
        addr,
        reqwest::Certificate::from_der(&proxy.root_der()).unwrap(),
    )));
    (server, proxy)
}

fn kind(r: whinchat_protocol::Result<impl Sized>) -> Result<(), String> {
    r.map(|_| ()).map_err(|e| format!("{:?}", e.kind()))
}

#[tokio::test]
async fn the_fault_table_holds_for_reading_a_conversation() {
    let (server, proxy) = rig();
    server.json(
        "GET",
        &format!("{CONV_URL}/messages"),
        200,
        json!({ "messages": [] }),
    );
    let b = backend();
    let c = ConversationId(CONV.into());
    kind(b.messages(&me(), &c, 10).await).expect("the history without a fault");
    let gate: std::net::SocketAddr = format!("127.0.0.1:{}", proxy.port()).parse().unwrap();
    let mut failed = Vec::new();
    // (The read timeout of the clients is 60 s between two bytes.)
    for case in &table(|_| "{}".into(), Duration::from_secs(60)) {
        // A 429 closes the host's gate for its wait; each case starts with it open.
        b.instance()
            .run(|| crate::api::client::chat_gate::forget_test_server(gate));
        let o = proxy
            .run(case, MESSAGES, || async {
                kind(b.messages(&me(), &c, 10).await)
            })
            .await;
        eprintln!("teams {o}");
        if !o.pass {
            failed.push(o.to_string());
        }
    }
    b.instance()
        .run(|| crate::api::client::chat_gate::forget_test_server(gate));
    assert!(failed.is_empty(), "{failed:#?}");
}

/// A send under a fault goes out once: nothing retries what may have reached the service.
#[tokio::test]
async fn a_send_under_a_fault_is_never_doubled() {
    let (server, proxy) = rig();
    server.json("POST", CONV_URL, 201, json!({}));
    let b = backend();
    let c = ConversationId(CONV.into());
    let gate: std::net::SocketAddr = format!("127.0.0.1:{}", proxy.port()).parse().unwrap();
    for (fault, want) in [
        (Fault::status(500), ErrorKind::Network),
        (Fault::status(503), ErrorKind::Network),
        (Fault::Drop, ErrorKind::Network),
        (Fault::status(401), ErrorKind::SessionExpired),
    ] {
        b.instance()
            .run(|| crate::api::client::chat_gate::forget_test_server(gate));
        let pattern = "POST /v1/users/ME/conversations/19%3Aa%40thread.v2/messages";
        let before = proxy.hits(pattern);
        proxy.inject(pattern, fault.clone(), usize::MAX);
        let e = b.send_message(&me(), &c, "Hello").await.unwrap_err();
        proxy.clear();
        assert_eq!(e.kind(), want, "{fault:?}");
        assert_eq!(proxy.hits(pattern) - before, 1, "{fault:?}: sent once");
    }
    b.send_message(&me(), &c, "Hello").await.unwrap();
}
