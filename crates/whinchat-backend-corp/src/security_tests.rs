// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The guard against a local TLS server with a throwaway certificate that
//! only these tests trust.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use openssl::pkey::{PKey, Private};
use openssl::ssl::{SslAcceptor, SslAcceptorBuilder, SslMethod, SslVersion};
use openssl::x509::X509;
use whinchat_protocol::DataFlow;

use super::*;
use crate::net::GuardLayer;
use crate::tls::throwaway_identity;

const HOST: &str = "localhost";

/// Whether this OpenSSL has ML-KEM (3.5 and later).
fn has_ml_kem() -> bool {
    openssl::version::number() >= 0x3050_0000
}

struct Server {
    port: u16,
    cert: X509,
    /// Connections whose handshake finished.
    handshakes: Arc<AtomicUsize>,
    /// Requests that arrived (a connection that sends nothing is not one).
    requests: Arc<AtomicUsize>,
}

impl Server {
    /// The finished handshakes, once the server thread has counted the first
    /// (the client is done a moment before the server's `accept` returns).
    async fn handshakes_seen(&self) -> usize {
        for _ in 0..200 {
            if self.handshakes.load(Ordering::SeqCst) > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        self.handshakes.load(Ordering::SeqCst)
    }
}

/// An HTTPS server on 127.0.0.1 that answers every request with 200
/// (keeping the connection), set up by `setup`.
fn serve(setup: impl FnOnce(&mut SslAcceptorBuilder)) -> Server {
    serve_as(throwaway_identity(HOST).unwrap(), setup)
}

fn serve_as(
    (cert, key): (X509, PKey<Private>),
    setup: impl FnOnce(&mut SslAcceptorBuilder),
) -> Server {
    let mut b = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls()).unwrap();
    b.set_certificate(&cert).unwrap();
    b.set_private_key(&key).unwrap();
    setup(&mut b);
    let acceptor = Arc::new(b.build());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (handshakes, requests) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (h, r) = (handshakes.clone(), requests.clone());
    std::thread::spawn(move || {
        while let Ok((tcp, _)) = listener.accept() {
            let (acceptor, h, r) = (acceptor.clone(), h.clone(), r.clone());
            std::thread::spawn(move || {
                let Ok(mut s) = acceptor.accept(tcp) else {
                    return;
                };
                h.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                // (A connection that sends nothing, as a probe's, is no request.)
                while s.read(&mut buf).is_ok_and(|n| n > 0) {
                    r.fetch_add(1, Ordering::SeqCst);
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
                }
                let _ = s.shutdown();
            });
        }
    });
    Server {
        port,
        cert,
        handshakes,
        requests,
    }
}

/// A sheet that lists `hosts` under one optional or plain flow.
fn sheet(feature: &str, optional: bool, hosts: &[&str]) -> DataSheet {
    DataSheet {
        backend: "test".into(),
        flows: vec![DataFlow {
            feature: feature.into(),
            hosts: hosts.iter().map(|h| (*h).to_string()).collect(),
            categories: vec![DataCategory::Messages],
            third_party: false,
            optional,
        }],
    }
}

/// A guard for `sheet` that trusts the test server's certificate.
fn guard(sheet: DataSheet, server: &Server) -> Guard {
    let g = Guard::new(sheet, TrafficLog::new());
    g.trust_for_tests(server.cert.clone());
    g
}

/// A client with the guard's layer, trusting the test server and sending
/// `HOST` to it.
fn client(g: &Guard, server: &Server) -> reqwest::Client {
    reqwest::Client::builder()
        .add_root_certificate(
            reqwest::Certificate::from_der(&server.cert.to_der().unwrap()).unwrap(),
        )
        .resolve(HOST, SocketAddr::from(([127, 0, 0, 1], server.port)))
        .no_proxy()
        .connector_layer(GuardLayer::fixed(g.clone()))
        .build()
        .unwrap()
}

/// The refusal an error went down with, if it did.
fn refusal(e: &reqwest::Error) -> Option<Refusal> {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(err) = cur {
        if let Some(r) = err.downcast_ref::<Refusal>() {
            return Some(r.clone());
        }
        cur = err.source();
    }
    None
}

async fn get(c: &reqwest::Client, port: u16) -> reqwest::Result<String> {
    c.get(format!("https://{HOST}:{port}/some/path?q=1"))
        .send()
        .await?
        .text()
        .await
}

fn tls12_only(b: &mut SslAcceptorBuilder) {
    b.set_max_proto_version(Some(SslVersion::TLS1_2)).unwrap();
    b.set_groups_list("secp384r1").unwrap();
}

#[tokio::test]
async fn a_handshake_reports_what_the_server_picked_and_is_cached() {
    let server = serve(tls12_only);
    let g = guard(sheet("messages", false, &[HOST]), &server);
    let h = g.handshake(HOST, server.port).await.unwrap();
    assert_eq!(
        (h.version_label().as_str(), h.group.as_str()),
        ("TLS 1.2", "secp384r1")
    );
    assert!(!h.post_quantum());
    assert_eq!(g.handshake(HOST, server.port).await.unwrap(), h);
    assert_eq!(
        server.handshakes_seen().await,
        1,
        "the second answer is cached"
    );
}

#[tokio::test]
async fn a_probe_is_checked_like_a_connection_and_logged() {
    let server = serve(tls12_only);
    let g = guard(sheet("messages", false, &[HOST]), &server);
    // A host the sheet does not list (the service's settings named it) is
    // not connected to, and nothing is logged for it.
    let e = g.handshake("other.example.invalid", 443).await.unwrap_err();
    assert!(e.contains("not a host of the data sheet"), "{e}");
    assert!(g.traffic().recent().is_empty());
    // A switched-off feature's host neither.
    let off = guard(sheet("gifs", true, &[HOST]), &server);
    off.set_privacy(PrivacySettings {
        disabled_features: ["gifs".to_string()].into(),
        ..PrivacySettings::default()
    });
    assert!(off.handshake(HOST, server.port).await.is_err());
    assert_eq!(server.handshakes.load(Ordering::SeqCst), 0);
    // A listed one is probed once and logged once, the cached answer not again.
    g.handshake(HOST, server.port).await.unwrap();
    g.handshake(HOST, server.port).await.unwrap();
    let log = g.traffic().recent();
    assert_eq!(log.len(), 1);
    assert_eq!(
        (log[0].host.as_str(), log[0].feature.as_str()),
        (HOST, "messages")
    );
}

#[tokio::test]
async fn connections_that_open_together_share_one_probe() {
    let server = serve(tls12_only);
    let g = guard(sheet("messages", false, &[HOST]), &server);
    let asked = (0..8).map(|_| g.handshake(HOST, server.port));
    let answers = futures::future::join_all(asked).await;
    assert!(
        answers
            .iter()
            .all(|a| a.as_ref().is_ok_and(|h| h.group == "secp384r1"))
    );
    assert_eq!(server.handshakes_seen().await, 1);
}

#[tokio::test]
async fn behind_a_proxy_the_key_exchange_is_unknown_and_not_vouched_for() {
    let server = serve(|b| {
        if has_ml_kem() {
            b.set_groups_list(crate::tls::HYBRID_GROUP).unwrap();
        }
    });
    let g = guard(sheet("messages", false, &[HOST]), &server);
    g.proxied_for_tests(true);
    // Reported as unknown, without a handshake of our own.
    let info = g
        .security_info(&[(HOST.into(), server.port)])
        .await
        .unwrap();
    let t = &info.transport;
    assert!(t.secure && t.tls_version.is_none() && t.key_exchange.is_none() && !t.post_quantum);
    assert_eq!(server.handshakes.load(Ordering::SeqCst), 0);
    // And a policy that wants a post-quantum exchange can't be met.
    g.set_policy(SecurityPolicy {
        require_quantum_safe: true,
        ..SecurityPolicy::default()
    });
    assert_eq!(
        g.check_connect("https", HOST, server.port).await,
        Err(Refusal::KeyExchangeUnknown(HOST.into()))
    );
    // Without the proxy the same policy is decided by the probe.
    g.proxied_for_tests(false);
    if has_ml_kem() {
        assert_eq!(g.check_connect("https", HOST, server.port).await, Ok(()));
    }
}

#[test]
fn a_proxy_is_read_from_the_environment_variables_that_name_one() {
    let env = |set: &'static [(&'static str, &'static str)]| {
        move |k: &str| {
            set.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_string())
        }
    };
    assert!(!proxy_in_environment(env(&[])));
    assert!(!proxy_in_environment(env(&[("HTTPS_PROXY", " ")])));
    assert!(proxy_in_environment(env(&[(
        "https_proxy",
        "http://proxy.invalid:3128"
    )])));
    assert!(proxy_in_environment(env(&[(
        "ALL_PROXY",
        "socks5://proxy.invalid:1080"
    )])));
}

#[tokio::test]
async fn the_hybrid_group_is_reported_as_post_quantum() {
    if !has_ml_kem() {
        eprintln!(
            "OpenSSL {} has no ML-KEM; skipped",
            openssl::version::version()
        );
        return;
    }
    let server = serve(|b| b.set_groups_list(crate::tls::HYBRID_GROUP).unwrap());
    let g = guard(sheet("messages", false, &[HOST]), &server);
    let info = g
        .security_info(&[(HOST.into(), server.port)])
        .await
        .unwrap();
    assert_eq!(info.transport.tls_version.as_deref(), Some("TLS 1.3"));
    assert_eq!(
        info.transport.key_exchange.as_deref(),
        Some("X25519MLKEM768")
    );
    assert!(info.transport.post_quantum && info.transport.secure);
    assert_eq!(info.transport.host, HOST);
}

#[tokio::test]
async fn teams_chats_are_not_end_to_end_encrypted() {
    let server = serve(tls12_only);
    let g = guard(sheet("messages", false, &[HOST]), &server);
    let info = g
        .security_info(&[(HOST.into(), server.port)])
        .await
        .unwrap();
    let e = &info.end_to_end;
    assert!(!e.enabled && e.method.is_none() && !e.post_quantum);
    assert_eq!(e.verification, Verification::NotApplicable);
    assert_eq!(info.level(), whinchat_protocol::ProtectionLevel::Encrypted);
}

#[tokio::test]
async fn the_weakest_host_decides_the_transport() {
    let (cert, key) = throwaway_identity(HOST).unwrap();
    let old = serve_as((cert.clone(), key.clone()), tls12_only);
    let new = serve_as((cert.clone(), key), |_| ());
    let g = Guard::new(sheet("messages", false, &[HOST]), TrafficLog::new());
    g.trust_for_tests(cert);
    let info = g
        .security_info(&[(HOST.into(), new.port), (HOST.into(), old.port)])
        .await
        .unwrap();
    assert_eq!(info.transport.tls_version.as_deref(), Some("TLS 1.2"));
    assert_eq!(info.transport.key_exchange.as_deref(), Some("secp384r1"));
}

#[tokio::test]
async fn an_unreachable_host_is_an_error_not_a_guess() {
    let server = serve(tls12_only);
    let g = guard(sheet("messages", false, &[HOST]), &server);
    let free = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    assert!(g.security_info(&[(HOST.into(), free)]).await.is_err());
}

#[tokio::test]
async fn a_listed_host_is_connected_and_logged_without_its_address() {
    let server = serve(|_| ());
    let g = guard(sheet("messages", false, &[HOST]), &server);
    let c = client(&g, &server);
    assert_eq!(get(&c, server.port).await.unwrap(), "ok");
    let log = g.traffic().recent();
    assert_eq!(log.len(), 1);
    assert_eq!(
        (log[0].host.as_str(), log[0].feature.as_str()),
        (HOST, "messages")
    );
    assert_eq!(log[0].category, DataCategory::Messages);
    assert!(log[0].time_ms > 0);
    let text = format!("{log:?}");
    assert!(!text.contains("some/path") && !text.contains("q=1"));
    // A second request goes over the kept connection: no new record.
    assert_eq!(get(&c, server.port).await.unwrap(), "ok");
    assert_eq!(g.traffic().recent().len(), 1);
}

/// The closing record carries what the connection carried.
#[tokio::test]
async fn a_closed_connection_logs_its_bytes() {
    let server = serve(|_| ());
    let g = guard(sheet("messages", false, &[HOST]), &server);
    let c = client(&g, &server);
    assert_eq!(get(&c, server.port).await.unwrap(), "ok");
    // (the watcher reads the counts every few milliseconds in tests)
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let open = g.traffic().recent();
    assert_eq!(open.len(), 1);
    assert_eq!((open[0].bytes_out, open[0].bytes_in), (0, 0));
    drop(c);
    let mut log = g.traffic().recent();
    for _ in 0..100 {
        if log.len() > 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        log = g.traffic().recent();
    }
    assert_eq!(log.len(), 2, "one record at open, one at close");
    let closing = &log[1];
    assert_eq!(
        (closing.host.as_str(), closing.feature.as_str()),
        (HOST, "messages")
    );
    // The request and the answer, TLS records and handshake included.
    assert!(closing.bytes_out > 100, "sent {}", closing.bytes_out);
    assert!(closing.bytes_in > 100, "received {}", closing.bytes_in);
}

/// Many open connections are looked at together, and each closes with its
/// own counts.
#[tokio::test]
async fn several_connections_close_with_their_own_bytes() {
    let server = serve(|_| ());
    let g = guard(sheet("messages", false, &[HOST]), &server);
    let clients: Vec<_> = (0..6).map(|_| client(&g, &server)).collect();
    for c in &clients {
        assert_eq!(get(c, server.port).await.unwrap(), "ok");
    }
    drop(clients);
    let mut log = g.traffic().recent();
    for _ in 0..100 {
        if log.len() >= 12 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        log = g.traffic().recent();
    }
    assert_eq!(log.len(), 12, "an opening and a closing record each");
    let closing: Vec<_> = log.iter().filter(|r| r.bytes_in > 0).collect();
    assert_eq!(closing.len(), 6);
    assert!(
        closing
            .iter()
            .all(|r| r.bytes_out > 100 && r.bytes_in > 100)
    );
}

#[tokio::test]
async fn a_host_that_the_sheet_rejects_is_never_connected() {
    let server = serve(|_| ());
    let g = guard(
        sheet("messages", false, &["other.example.invalid"]),
        &server,
    );
    let e = get(&client(&g, &server), server.port).await.unwrap_err();
    assert_eq!(refusal(&e), Some(Refusal::NotInSheet(HOST.into())));
    assert_eq!(server.handshakes.load(Ordering::SeqCst), 0);
    assert!(g.traffic().recent().is_empty());
}

#[tokio::test]
async fn a_parenthesis_in_the_host_does_not_hide_the_real_target() {
    // The sheet lists the host before `)`; the connector would dial the one
    // after it. The guard must not read the first one.
    let server = serve(|_| ());
    let g = guard(sheet("messages", false, &[HOST]), &server);
    let url = format!("http://{HOST}).evil.example:{}/x", server.port);
    let e = client(&g, &server).get(url).send().await.unwrap_err();
    assert_eq!(refusal(&e), Some(Refusal::Unreadable));
    assert_eq!(server.handshakes.load(Ordering::SeqCst), 0);
    assert!(g.traffic().recent().is_empty());
}

#[tokio::test]
async fn a_switched_off_feature_does_not_contact_its_hosts() {
    let server = serve(|_| ());
    let g = guard(sheet(feature::GIFS, true, &[HOST]), &server);
    let c = client(&g, &server);
    assert_eq!(get(&c, server.port).await.unwrap(), "ok");
    let mut p = PrivacySettings::default();
    p.disabled_features.insert(feature::GIFS.into());
    g.set_privacy(p);
    // (A new client: the kept connection of the first is not asked again.)
    let c = client(&g, &server);
    let e = get(&c, server.port).await.unwrap_err();
    assert_eq!(
        refusal(&e),
        Some(Refusal::FeatureOff(HOST.into(), feature::GIFS.into()))
    );
    assert_eq!(server.handshakes_seen().await, 1);
}

#[tokio::test]
async fn a_connection_without_tls_needs_the_policy_to_allow_it() {
    let server = serve(|_| ());
    let g = guard(sheet("messages", false, &[HOST, "127.0.0.1"]), &server);
    let c = client(&g, &server);
    let plain = crate::net::mock::serve(
        "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close",
        vec![b"ok".to_vec()],
        std::time::Duration::from_millis(1),
    )
    .await;
    let e = c.get(&plain).send().await.unwrap_err();
    let r = refusal(&e).unwrap();
    assert_eq!(r, Refusal::Unprotected("127.0.0.1".into()));
    assert_eq!(r.error_kind(), ErrorKind::InsecureConnection);
    assert!(g.traffic().recent().is_empty());
    g.set_policy(SecurityPolicy {
        allow_unprotected: true,
        require_quantum_safe: false,
    });
    assert_eq!(
        c.get(&plain).send().await.unwrap().text().await.unwrap(),
        "ok"
    );
    // Still not for a host outside the sheet.
    let g2 = guard(sheet("messages", false, &[HOST]), &server);
    g2.set_policy(g.policy());
    let e = client(&g2, &server).get(&plain).send().await.unwrap_err();
    assert_eq!(refusal(&e), Some(Refusal::NotInSheet("127.0.0.1".into())));
}

#[tokio::test]
async fn post_quantum_key_exchange_is_checked_before_any_request_data() {
    let classical = serve(tls12_only);
    let g = guard(sheet("messages", false, &[HOST]), &classical);
    g.set_policy(SecurityPolicy {
        allow_unprotected: false,
        require_quantum_safe: true,
    });
    let e = get(&client(&g, &classical), classical.port)
        .await
        .unwrap_err();
    let r = refusal(&e).unwrap();
    assert_eq!(r, Refusal::NotQuantumSafe(HOST.into()));
    assert_eq!(r.error_kind(), ErrorKind::InsecureConnection);
    // The probe's handshake carried no request, and the real connection
    // was never opened.
    assert_eq!(classical.requests.load(Ordering::SeqCst), 0);
    assert_eq!(classical.handshakes_seen().await, 1);
    // (Only the probe is in the log.)
    assert_eq!(g.traffic().recent().len(), 1);
    // Not required: the same host works.
    g.set_policy(SecurityPolicy::default());
    assert_eq!(
        get(&client(&g, &classical), classical.port).await.unwrap(),
        "ok"
    );
}

#[tokio::test]
async fn a_post_quantum_server_passes_the_quantum_safe_policy() {
    if !has_ml_kem() {
        eprintln!(
            "OpenSSL {} has no ML-KEM; skipped",
            openssl::version::version()
        );
        return;
    }
    let server = serve(|b| b.set_groups_list(crate::tls::HYBRID_GROUP).unwrap());
    let g = guard(sheet("messages", false, &[HOST]), &server);
    g.set_policy(SecurityPolicy {
        allow_unprotected: false,
        require_quantum_safe: true,
    });
    assert_eq!(get(&client(&g, &server), server.port).await.unwrap(), "ok");
    assert_eq!(server.requests.load(Ordering::SeqCst), 1);
}

#[test]
fn the_guard_checks_scheme_sheet_and_features_in_one_place() {
    let g = Guard::new(
        sheet(feature::LINK_PREVIEWS, true, &["urlp.example.invalid"]),
        TrafficLog::new(),
    );
    assert_eq!(g.check_target("https", "urlp.example.invalid"), Ok(()));
    assert_eq!(g.check_target("wss", "urlp.example.invalid"), Ok(()));
    assert!(matches!(
        g.check_target("http", "urlp.example.invalid"),
        Err(Refusal::Unprotected(_))
    ));
    assert!(matches!(
        g.check_target("ws", "urlp.example.invalid"),
        Err(Refusal::Unprotected(_))
    ));
    assert!(matches!(
        g.check_target("https", "x.example.invalid"),
        Err(Refusal::NotInSheet(_))
    ));
    g.set_policy(SecurityPolicy {
        allow_unprotected: true,
        require_quantum_safe: false,
    });
    assert_eq!(g.check_target("http", "urlp.example.invalid"), Ok(()));
    // Allowing cleartext does not open the sheet.
    assert!(matches!(
        g.check_target("http", "x.example.invalid"),
        Err(Refusal::NotInSheet(_))
    ));
}

#[test]
fn privacy_switches_decide_what_is_sent() {
    let g = Guard::new(sheet("messages", false, &[HOST]), TrafficLog::new());
    assert!(g.sends_read_receipts() && g.sends_typing());
    let mut p = PrivacySettings {
        read_receipts: false,
        ..PrivacySettings::default()
    };
    g.set_privacy(p.clone());
    assert!(!g.sends_read_receipts() && g.sends_typing());
    p.read_receipts = true;
    p.typing_indicator = false;
    g.set_privacy(p.clone());
    assert!(g.sends_read_receipts() && !g.sends_typing());
    p.typing_indicator = true;
    p.disabled_features.insert(feature::READ_RECEIPTS.into());
    p.disabled_features.insert(feature::TYPING.into());
    g.set_privacy(p);
    assert!(!g.sends_read_receipts() && !g.sends_typing());
    assert!(g.feature_allowed(feature::GIFS) && g.feature_allowed(feature::LINK_PREVIEWS));
}

#[test]
fn a_new_instance_sends_nothing_optional_until_the_person_is_heard() {
    let g = instance_guard(true);
    assert!(!g.sends_read_receipts() && !g.sends_typing());
    for f in [
        feature::GIFS,
        feature::LINK_PREVIEWS,
        feature::EXTERNAL_IMAGES,
    ] {
        assert!(!g.feature_allowed(f), "{f}");
    }
    assert!(g.feature_allowed(feature::PRESENCE));
    assert!(g.check_target("https", "media.giphy.com").is_err());
    // The person's settings replace them whole.
    g.set_privacy(PrivacySettings::default());
    assert!(g.sends_read_receipts() && g.sends_typing() && g.feature_allowed(feature::GIFS));
    // Test builds start open, for the tests that don't set anything.
    assert!(instance_guard(false).sends_typing());
}

#[test]
fn changed_rules_are_counted_and_only_some_reach_a_socket() {
    let g = Guard::new(sheet("messages", false, &[HOST]), TrafficLog::new());
    let (mut socket, start) = (g.socket_rules(), g.generation());
    // The same rules again are no change.
    g.set_policy(g.policy());
    g.set_privacy(g.privacy());
    assert_eq!(g.generation(), start);
    assert!(!socket.has_changed().unwrap());
    // Typing is no concern of a socket, but of the kept connections.
    let mut p = g.privacy();
    p.typing_indicator = false;
    g.set_privacy(p.clone());
    assert_eq!(g.generation(), start + 1);
    assert!(!socket.has_changed().unwrap());
    // Presence and the policy end the socket's session.
    p.disabled_features.insert(feature::PRESENCE.into());
    g.set_privacy(p);
    assert_eq!(g.generation(), start + 2);
    assert!(socket.has_changed().unwrap());
    socket.borrow_and_update();
    g.set_policy(SecurityPolicy {
        require_quantum_safe: true,
        ..SecurityPolicy::default()
    });
    assert_eq!(g.generation(), start + 3);
    assert!(socket.has_changed().unwrap());
}

#[test]
fn the_weakest_transport_has_the_lowest_version_then_a_classical_exchange() {
    let hs = |v: &str, g: &str| Handshake {
        version: v.into(),
        group: g.into(),
        cipher: String::new(),
    };
    let w = weakest(vec![
        ("a".into(), hs("TLSv1.3", "X25519MLKEM768")),
        ("b".into(), hs("TLSv1.3", "x25519")),
        ("c".into(), hs("TLSv1.2", "secp384r1")),
    ])
    .unwrap();
    assert_eq!(
        (w.host.as_str(), w.tls_version.as_deref()),
        ("c", Some("TLS 1.2"))
    );
    let w = weakest(vec![
        ("a".into(), hs("TLSv1.3", "X25519MLKEM768")),
        ("b".into(), hs("TLSv1.3", "x25519")),
    ])
    .unwrap();
    assert_eq!((w.host.as_str(), w.post_quantum), ("b", false));
    assert!(weakest(Vec::new()).is_none());
}

/// `Backend::security` end to end: the stored sign-in names a chat service
/// (here the local test server, whose certificate the backend's guard
/// trusts), and the answer is what that server negotiated.
#[tokio::test]
async fn the_backend_reports_the_connection_to_its_chat_service() {
    use whinchat_protocol::{AccountId, Backend, ErrorKind};

    let server = serve(tls12_only);
    let b = crate::corp_backend::CorpBackend::with_profile("security-test").unwrap();
    let mut config = crate::test_support::signed_in_config();
    config.set_region_gtms(serde_json::json!({
        "chatService": format!("https://{HOST}:{}", server.port),
    }));
    b.instance().run(|| {
        crate::config::test_config::set(Some(config));
        Guard::current().trust_for_tests(server.cert.clone());
    });
    let me = AccountId(crate::test_support::ME_OID.into());
    let info = b.security(&me, None).await.unwrap();
    assert_eq!(info.transport.host, HOST);
    assert_eq!(info.transport.tls_version.as_deref(), Some("TLS 1.2"));
    assert_eq!(info.transport.key_exchange.as_deref(), Some("secp384r1"));
    assert!(!info.transport.post_quantum && !info.end_to_end.enabled);
    // Another account is not this backend's to describe.
    let other = AccountId("8:orgid:99999999-0000-0000-0000-000000000009".into());
    assert_eq!(
        b.security(&other, None).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
}
