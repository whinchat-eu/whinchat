// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The guard against local TLS servers with a certificate authority that
//! only these tests trust.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use whinchat_protocol::DataFlow;
use whinchat_tls::test_server::{Authority, Offer, rustls, server_config};

use super::*;
use crate::net::GuardLayer;

const HOST: &str = "localhost";

struct Server {
    port: u16,
    ca: Arc<Authority>,
    /// Connections whose handshake finished.
    handshakes: Arc<AtomicUsize>,
    /// Requests that arrived (a connection that sends nothing is not one).
    requests: Arc<AtomicUsize>,
}

impl Server {
    /// The finished handshakes, once the server thread has counted the first
    /// (the client is done a moment before the server's handshake returns).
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
/// (keeping the connection) and offers `offer`.
fn serve(offer: Offer) -> Server {
    let ca = Authority::new();
    let config = server_config(&ca, offer);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (handshakes, requests) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (h, r) = (handshakes.clone(), requests.clone());
    std::thread::spawn(move || {
        while let Ok((tcp, _)) = listener.accept() {
            let (config, h, r) = (config.clone(), h.clone(), r.clone());
            std::thread::spawn(move || {
                let Ok(conn) = rustls::ServerConnection::new(config) else {
                    return;
                };
                let mut s = rustls::StreamOwned::new(conn, tcp);
                while s.conn.is_handshaking() {
                    if s.conn.complete_io(&mut s.sock).is_err() {
                        return;
                    }
                }
                h.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                // (A connection that sends nothing, as a handshake-only one, is no request.)
                while s.read(&mut buf).is_ok_and(|n| n > 0) {
                    r.fetch_add(1, Ordering::SeqCst);
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
                }
                s.conn.send_close_notify();
                let _ = s.flush();
            });
        }
    });
    Server {
        port,
        ca,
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

/// A guard for `sheet` that trusts the test server's authority.
fn guard(sheet: DataSheet, server: &Server) -> Guard {
    let g = Guard::new(sheet, TrafficLog::new());
    g.trust_for_tests(server.ca.ca_der());
    g
}

/// A client with the guard's layer, trusting the test server and sending
/// `HOST` to it.
fn client(g: &Guard, server: &Server) -> reqwest::Client {
    client_with(g, server, reqwest::Client::builder().no_proxy())
}

fn client_with(g: &Guard, server: &Server, b: reqwest::ClientBuilder) -> reqwest::Client {
    assert!(whinchat_tls::install_default());
    b.add_root_certificate(reqwest::Certificate::from_der(&server.ca.ca_der()).unwrap())
        .resolve(HOST, SocketAddr::from(([127, 0, 0, 1], server.port)))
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

#[tokio::test]
async fn a_real_connection_reports_what_it_negotiated_and_security_uses_it() {
    let server = serve(Offer::Tls12Only);
    let g = guard(sheet("messages", false, &[HOST]), &server);
    assert_eq!(g.latest_handshake(HOST, server.port), None);
    assert_eq!(get(&client(&g, &server), server.port).await.unwrap(), "ok");
    let h = g.latest_handshake(HOST, server.port).unwrap();
    assert_eq!((h.version.as_str(), h.post_quantum()), ("TLS 1.2", false));
    // security() reads it: no connection of its own.
    let info = g
        .security_info(&[(HOST.into(), server.port)])
        .await
        .unwrap();
    assert_eq!(info.transport.tls_version.as_deref(), Some("TLS 1.2"));
    assert_eq!(
        info.transport.key_exchange.as_deref(),
        Some(h.group.as_str())
    );
    assert_eq!(server.handshakes_seen().await, 1);
    assert_eq!(server.requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn without_a_connection_yet_one_handshake_is_made_and_kept() {
    let server = serve(Offer::Tls12Only);
    let g = guard(sheet("messages", false, &[HOST]), &server);
    let hosts = [(HOST.to_string(), server.port)];
    let ask = || g.security_info(&hosts);
    let first = ask().await.unwrap();
    assert_eq!(first.transport.tls_version.as_deref(), Some("TLS 1.2"));
    assert!(!first.transport.post_quantum);
    assert_eq!(ask().await.unwrap(), first);
    assert_eq!(server.handshakes_seen().await, 1, "the result is kept");
    // The connection carried no request.
    assert_eq!(server.requests.load(Ordering::SeqCst), 0);
    // (One record of the connection, none of the kept answer.)
    assert_eq!(g.traffic().recent().len(), 1);
}

#[tokio::test]
async fn a_handshake_only_connection_is_checked_like_any_other() {
    let server = serve(Offer::Tls12Only);
    let g = guard(sheet("messages", false, &[HOST]), &server);
    // A host the sheet does not list (the service's settings named it) is
    // not connected to, and nothing is logged for it.
    let e = g
        .security_info(&[("other.example.invalid".into(), 443)])
        .await
        .unwrap_err();
    assert!(e.contains("no TLS handshake"), "{e}");
    assert!(g.traffic().recent().is_empty());
    // A switched-off feature's host neither.
    let off = guard(sheet("gifs", true, &[HOST]), &server);
    off.set_privacy(PrivacySettings {
        disabled_features: ["gifs".to_string()].into(),
        ..PrivacySettings::default()
    });
    assert!(
        off.security_info(&[(HOST.into(), server.port)])
            .await
            .is_err()
    );
    assert_eq!(server.handshakes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_proxy_tunnel_carries_the_handshake_with_the_origin() {
    // The origin offers the hybrid; the client reaches it through an
    // HTTP CONNECT proxy, so the TLS session is the origin's.
    let server = serve(Offer::HybridOnly);
    let (proxy, connects) = connect_proxy();
    let g = guard(sheet("messages", false, &[HOST]), &server);
    g.set_policy(SecurityPolicy {
        require_quantum_safe: true,
        ..SecurityPolicy::default()
    });
    let via =
        reqwest::Client::builder().proxy(reqwest::Proxy::all(format!("http://{proxy}")).unwrap());
    let c = client_with(&g, &server, via);
    assert_eq!(get(&c, server.port).await.unwrap(), "ok");
    assert_eq!(
        connects.load(Ordering::SeqCst),
        1,
        "it went through the proxy"
    );
    let h = g.latest_handshake(HOST, server.port).unwrap();
    assert_eq!(h.group, "X25519MLKEM768");
    // A classical-only origin behind the same proxy is refused, before a request.
    let classical = serve(Offer::ClassicalOnly);
    let g = guard(sheet("messages", false, &[HOST]), &classical);
    g.set_policy(SecurityPolicy {
        require_quantum_safe: true,
        ..SecurityPolicy::default()
    });
    let via =
        reqwest::Client::builder().proxy(reqwest::Proxy::all(format!("http://{proxy}")).unwrap());
    let e = get(&client_with(&g, &classical, via), classical.port)
        .await
        .unwrap_err();
    assert_eq!(refusal(&e), Some(Refusal::NotQuantumSafe(HOST.into())));
    assert_eq!(classical.requests.load(Ordering::SeqCst), 0);
    assert_eq!(connects.load(Ordering::SeqCst), 2);
}

/// A minimal HTTP CONNECT proxy on 127.0.0.1: the address and how many
/// tunnels it made.
fn connect_proxy() -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let n = count.clone();
    std::thread::spawn(move || {
        while let Ok((mut client, _)) = listener.accept() {
            let n = n.clone();
            std::thread::spawn(move || {
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if client.read(&mut b).unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(b[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let Some(target) = head
                    .strip_prefix("CONNECT ")
                    .and_then(|r| r.split_whitespace().next())
                else {
                    return;
                };
                // (The test servers listen on IPv4 loopback; `localhost` may be ::1.)
                let port = target.rsplit(':').next().unwrap_or_default();
                let Ok(mut origin) = TcpStream::connect(format!("127.0.0.1:{port}")) else {
                    return;
                };
                n.fetch_add(1, Ordering::SeqCst);
                let _ = client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
                let (mut c2, mut o2) = (client.try_clone().unwrap(), origin.try_clone().unwrap());
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut c2, &mut o2);
                });
                let _ = std::io::copy(&mut origin, &mut client);
            });
        }
    });
    (addr, count)
}

#[test]
fn a_handshake_that_was_not_seen_refuses_only_when_the_policy_needs_it() {
    let g = Guard::new(sheet("messages", false, &[HOST]), TrafficLog::new());
    assert_eq!(g.connected("https", HOST, 443, None), Ok(()));
    assert_eq!(g.latest_handshake(HOST, 443), None);
    g.set_policy(SecurityPolicy {
        require_quantum_safe: true,
        ..SecurityPolicy::default()
    });
    assert_eq!(
        g.connected("https", HOST, 443, None),
        Err(Refusal::KeyExchangeUnknown(HOST.into()))
    );
    // A connection without TLS is not asked about here (check_connect refuses it).
    assert_eq!(g.connected("http", HOST, 80, None), Ok(()));
    assert_eq!(
        g.check_connect("http", HOST),
        Err(Refusal::Unprotected(HOST.into()))
    );
    g.set_policy(SecurityPolicy {
        allow_unprotected: true,
        require_quantum_safe: true,
    });
    assert_eq!(
        g.check_connect("http", HOST),
        Err(Refusal::NotQuantumSafe(HOST.into()))
    );
}

#[tokio::test]
async fn the_hybrid_group_is_reported_as_post_quantum() {
    let server = serve(Offer::HybridOnly);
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
    let server = serve(Offer::Tls12Only);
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
    let old = serve(Offer::Tls12Only);
    let new = serve(Offer::HybridOnly);
    let g = Guard::new(sheet("messages", false, &[HOST]), TrafficLog::new());
    g.trust_for_tests(old.ca.ca_der());
    g.trust_for_tests(new.ca.ca_der());
    let info = g
        .security_info(&[(HOST.into(), new.port), (HOST.into(), old.port)])
        .await
        .unwrap();
    assert_eq!(info.transport.tls_version.as_deref(), Some("TLS 1.2"));
    assert!(!info.transport.post_quantum);
}

#[tokio::test]
async fn an_unreachable_host_is_an_error_not_a_guess() {
    let server = serve(Offer::Tls12Only);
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
    let server = serve(Offer::Everything);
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
    let server = serve(Offer::Everything);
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
    let server = serve(Offer::Everything);
    let g = guard(sheet("messages", false, &[HOST]), &server);
    let clients: Vec<_> = (0..6).map(|_| client(&g, &server)).collect();
    for c in &clients {
        assert_eq!(get(c, server.port).await.unwrap(), "ok");
    }
    // (A connection that closes before the watcher's first look has no counts.)
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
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
    let server = serve(Offer::Everything);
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
    let server = serve(Offer::Everything);
    let g = guard(sheet("messages", false, &[HOST]), &server);
    let url = format!("http://{HOST}).evil.example:{}/x", server.port);
    let e = client(&g, &server).get(url).send().await.unwrap_err();
    assert_eq!(refusal(&e), Some(Refusal::Unreadable));
    assert_eq!(server.handshakes.load(Ordering::SeqCst), 0);
    assert!(g.traffic().recent().is_empty());
}

#[tokio::test]
async fn a_switched_off_feature_does_not_contact_its_hosts() {
    let server = serve(Offer::Everything);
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
    let server = serve(Offer::Everything);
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
    let classical = serve(Offer::ClassicalOnly);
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
    // The real connection's handshake was seen and refused: not a byte of
    // the request went out, and the connection is not logged as used.
    assert_eq!(classical.handshakes_seen().await, 1);
    assert_eq!(classical.requests.load(Ordering::SeqCst), 0);
    assert!(g.traffic().recent().is_empty());
    // Not required: the same host works.
    g.set_policy(SecurityPolicy::default());
    assert_eq!(
        get(&client(&g, &classical), classical.port).await.unwrap(),
        "ok"
    );
    assert_eq!(classical.requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_post_quantum_server_passes_the_quantum_safe_policy() {
    let server = serve(Offer::HybridOnly);
    let g = guard(sheet("messages", false, &[HOST]), &server);
    g.set_policy(SecurityPolicy {
        allow_unprotected: false,
        require_quantum_safe: true,
    });
    assert_eq!(get(&client(&g, &server), server.port).await.unwrap(), "ok");
    assert_eq!(server.requests.load(Ordering::SeqCst), 1);
    assert_eq!(
        g.latest_handshake(HOST, server.port).unwrap().group,
        "X25519MLKEM768"
    );
}

/// A server that offers both gets the hybrid: it is the client's first choice.
#[tokio::test]
async fn a_server_with_every_group_negotiates_the_hybrid() {
    let server = serve(Offer::Everything);
    let g = guard(sheet("messages", false, &[HOST]), &server);
    assert_eq!(get(&client(&g, &server), server.port).await.unwrap(), "ok");
    let h = g.latest_handshake(HOST, server.port).unwrap();
    assert_eq!(
        (h.version.as_str(), h.group.as_str()),
        ("TLS 1.3", "X25519MLKEM768")
    );
}

/// A WebSocket server over TLS on 127.0.0.1: it sends "hi" to each client
/// that gets as far as the upgrade, and counts them.
fn ws_server(offer: Offer) -> (Server, Arc<AtomicUsize>) {
    let ca = Authority::new();
    let config = server_config(&ca, offer);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let upgrades = Arc::new(AtomicUsize::new(0));
    let u = upgrades.clone();
    std::thread::spawn(move || {
        while let Ok((tcp, _)) = listener.accept() {
            let (config, u) = (config.clone(), u.clone());
            std::thread::spawn(move || {
                let Ok(conn) = rustls::ServerConnection::new(config) else {
                    return;
                };
                let tls = rustls::StreamOwned::new(conn, tcp);
                if let Ok(mut ws) = tokio_tungstenite::tungstenite::accept(tls) {
                    u.fetch_add(1, Ordering::SeqCst);
                    let _ = ws.send(tokio_tungstenite::tungstenite::Message::text("hi"));
                    let _ = ws.read();
                }
            });
        }
    });
    (
        Server {
            port,
            ca,
            handshakes: Arc::new(AtomicUsize::new(0)),
            requests: Arc::new(AtomicUsize::new(0)),
        },
        upgrades,
    )
}

async fn ws_connect(
    g: &Guard,
    server: &Server,
) -> anyhow::Result<crate::trouter::websocket::WsStream> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let request = format!("wss://{HOST}:{}/socket", server.port)
        .into_client_request()
        .unwrap();
    Ok(crate::trouter::websocket::open(request, g).await?.0)
}

#[tokio::test]
async fn a_websocket_reports_its_handshake_and_is_refused_before_the_upgrade() {
    use futures::StreamExt;
    let (hybrid, upgrades) = ws_server(Offer::HybridOnly);
    let g = guard(sheet("messages", false, &[HOST]), &hybrid);
    g.set_policy(SecurityPolicy {
        require_quantum_safe: true,
        ..SecurityPolicy::default()
    });
    let mut ws = ws_connect(&g, &hybrid).await.unwrap();
    assert_eq!(
        ws.next()
            .await
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap()
            .as_str(),
        "hi"
    );
    assert_eq!(upgrades.load(Ordering::SeqCst), 1);
    let h = g.latest_handshake(HOST, hybrid.port).unwrap();
    assert_eq!(
        (h.version.as_str(), h.group.as_str()),
        ("TLS 1.3", "X25519MLKEM768")
    );

    let (classical, upgrades) = ws_server(Offer::ClassicalOnly);
    let g = guard(sheet("messages", false, &[HOST]), &classical);
    g.set_policy(SecurityPolicy {
        require_quantum_safe: true,
        ..SecurityPolicy::default()
    });
    let e = ws_connect(&g, &classical).await.err().unwrap();
    assert_eq!(
        e.downcast_ref::<Refusal>(),
        Some(&Refusal::NotQuantumSafe(HOST.into())),
        "{e:#}"
    );
    // The upgrade request was never written.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(upgrades.load(Ordering::SeqCst), 0);
    // Not required: it connects.
    g.set_policy(SecurityPolicy::default());
    ws_connect(&g, &classical).await.unwrap();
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
        cipher: None,
    };
    let w = weakest(vec![
        ("a".into(), hs("TLS 1.3", "X25519MLKEM768")),
        ("b".into(), hs("TLS 1.3", "x25519")),
        ("c".into(), hs("TLS 1.2", "secp384r1")),
    ])
    .unwrap();
    assert_eq!(
        (w.host.as_str(), w.tls_version.as_deref()),
        ("c", Some("TLS 1.2"))
    );
    let w = weakest(vec![
        ("a".into(), hs("TLS 1.3", "X25519MLKEM768")),
        ("b".into(), hs("TLS 1.3", "x25519")),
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

    let server = serve(Offer::Tls12Only);
    let b = crate::corp_backend::CorpBackend::with_profile("security-test").unwrap();
    let mut config = crate::test_support::signed_in_config();
    config.set_region_gtms(serde_json::json!({
        "chatService": format!("https://{HOST}:{}", server.port),
    }));
    b.instance().run(|| {
        crate::config::test_config::set(Some(config));
        Guard::current().trust_for_tests(server.ca.ca_der());
    });
    let me = AccountId(crate::test_support::ME_OID.into());
    let info = b.security(&me, None).await.unwrap();
    assert_eq!(info.transport.host, HOST);
    assert_eq!(info.transport.tls_version.as_deref(), Some("TLS 1.2"));
    assert!(info.transport.key_exchange.is_some());
    assert!(!info.transport.post_quantum && !info.end_to_end.enabled);
    // Another account is not this backend's to describe.
    let other = AccountId("8:orgid:99999999-0000-0000-0000-000000000009".into());
    assert_eq!(
        b.security(&other, None).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
}
