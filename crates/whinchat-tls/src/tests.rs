// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::Arc;

use rustls::pki_types::ServerName;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use super::*;
use crate::test_server::{Authority, Offer, server_config, server_config_for};

const HOST: &str = "tls-test.invalid";

/// A one-connection server on 127.0.0.1; its port.
async fn serve(authority: &Arc<Authority>, offer: Offer) -> u16 {
    let acceptor = TlsAcceptor::from(server_config(authority, offer));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        if let Ok(mut tls) = acceptor.accept(tcp).await {
            let mut b = [0u8; 4];
            let _ = tls.read(&mut b).await;
            let _ = tls.write_all(b"ok").await;
            let _ = tls.shutdown().await;
        }
    });
    port
}

/// The handshake with `port` for `host`, read from the connection.
async fn connect(
    config: Arc<ClientConfig>,
    port: u16,
    host: &'static str,
) -> std::io::Result<(Option<Handshake>, Vec<u8>)> {
    let tcp = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut tls = TlsConnector::from(config)
        .connect(ServerName::try_from(host).unwrap(), tcp)
        .await?;
    tls.write_all(b"ping").await?;
    let mut reply = Vec::new();
    let _ = tls.read_to_end(&mut reply).await;
    Ok((handshake_of(tls.get_ref().1), reply))
}

fn config_for(authority: &Authority) -> Arc<ClientConfig> {
    client_config(&[authority.ca_der()]).unwrap()
}

#[tokio::test]
async fn the_hybrid_group_is_offered_and_negotiated() {
    let ca = Authority::new();
    // The server takes nothing else, so this only works if the client
    // offers X25519MLKEM768.
    let port = serve(&ca, Offer::HybridOnly).await;
    let (hs, reply) = connect(config_for(&ca), port, HOST).await.unwrap();
    let hs = hs.unwrap();
    assert_eq!(reply, b"ok");
    assert_eq!(hs.version, "TLS 1.3");
    assert_eq!(hs.group, HYBRID_GROUP);
    assert!(hs.post_quantum());
    assert!(hs.cipher.is_some_and(|c| c.starts_with("TLS13_")));
}

#[tokio::test]
async fn a_server_that_offers_everything_gets_the_hybrid() {
    let ca = Authority::new();
    let port = serve(&ca, Offer::Everything).await;
    let (hs, _) = connect(config_for(&ca), port, HOST).await.unwrap();
    assert_eq!(hs.unwrap().group, HYBRID_GROUP);
}

#[tokio::test]
async fn a_server_without_the_hybrid_gets_a_classical_group() {
    let ca = Authority::new();
    let port = serve(&ca, Offer::ClassicalOnly).await;
    let (hs, _) = connect(config_for(&ca), port, HOST).await.unwrap();
    let hs = hs.unwrap();
    assert_eq!(hs.version, "TLS 1.3");
    assert!(!hs.post_quantum(), "{hs}");
    assert_eq!(hs.group, "X25519");
}

#[tokio::test]
async fn tls_1_2_is_still_accepted() {
    let ca = Authority::new();
    let port = serve(&ca, Offer::Tls12Only).await;
    let (hs, reply) = connect(config_for(&ca), port, HOST).await.unwrap();
    let hs = hs.unwrap();
    assert_eq!(reply, b"ok");
    assert_eq!(hs.version, "TLS 1.2");
    assert!(!hs.post_quantum());
}

#[tokio::test]
async fn the_observed_handshake_is_the_one_of_the_connection() {
    let ca = Authority::new();
    for (offer, version, group) in [
        (Offer::HybridOnly, "TLS 1.3", HYBRID_GROUP),
        (Offer::ClassicalOnly, "TLS 1.3", "X25519"),
        (Offer::Tls12Only, "TLS 1.2", "X25519"),
    ] {
        let port = serve(&ca, offer).await;
        let (result, seen) = observed(connect(config_for(&ca), port, HOST)).await;
        let (direct, _) = result.unwrap();
        let seen = seen.unwrap_or_else(|| panic!("{offer:?}: nothing observed"));
        assert_eq!(
            (seen.version.as_str(), seen.group.as_str()),
            (version, group)
        );
        // The same as what the rustls connection says.
        let direct = direct.unwrap();
        assert_eq!((seen.version, seen.group), (direct.version, direct.group));
    }
    // Outside a scope nothing is kept.
    let port = serve(&ca, Offer::Everything).await;
    connect(config_for(&ca), port, HOST).await.unwrap();
    let ((), seen) = observed(async {}).await;
    assert_eq!(seen, None);
}

#[tokio::test]
async fn the_last_handshake_in_a_scope_wins() {
    let ca = Authority::new();
    let (first, second) = (
        serve(&ca, Offer::ClassicalOnly).await,
        serve(&ca, Offer::HybridOnly).await,
    );
    let ((), seen) = observed(async {
        connect(config_for(&ca), first, HOST).await.unwrap();
        connect(config_for(&ca), second, HOST).await.unwrap();
    })
    .await;
    assert_eq!(seen.unwrap().group, HYBRID_GROUP);
}

#[tokio::test]
async fn the_certificate_and_the_name_are_checked() {
    let ca = Authority::new();
    // Another authority's certificates are not trusted.
    let port = serve(&Authority::new(), Offer::Everything).await;
    assert!(connect(config_for(&ca), port, HOST).await.is_err());
    // A certificate of the trusted authority for another name is refused.
    let acceptor = TlsAcceptor::from(server_config_for(&ca, &["other.invalid"]));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let _ = acceptor.accept(tcp).await;
    });
    assert!(connect(config_for(&ca), port, HOST).await.is_err());
    // The right name works.
    let port = serve(&ca, Offer::Everything).await;
    assert!(connect(config_for(&ca), port, HOST).await.is_ok());
}

#[test]
fn the_wrapped_provider_leads_with_the_hybrid() {
    let p = provider();
    assert_eq!(format!("{:?}", p.kx_groups[0].name()), HYBRID_GROUP);
    assert!(p.kx_groups.len() > 1, "classical groups follow");
}

/// A proxy on 127.0.0.1 that answers `CONNECT` and then passes the bytes on. Returns its
/// port, the request line it saw and everything the client sent after it.
async fn proxy() -> (u16, tokio::sync::oneshot::Receiver<(String, Vec<u8>)>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (done, seen) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            client.read_exact(&mut b).await.unwrap();
            head.push(b[0]);
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        let target = head.split_whitespace().nth(1).unwrap_or("").to_string();
        let mut upstream = TcpStream::connect(target.replace("tls-test.invalid", "127.0.0.1"))
            .await
            .unwrap();
        client
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .await
            .unwrap();
        // Copy both ways, keeping what the client sent.
        let (mut cr, mut cw) = client.split();
        let (mut ur, mut uw) = upstream.split();
        let mut sent = Vec::new();
        let up = async {
            let mut buf = [0u8; 4096];
            loop {
                match cr.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        sent.extend_from_slice(&buf[..n]);
                        if uw.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                }
            }
            let _ = uw.shutdown().await;
        };
        let down = async {
            let _ = tokio::io::copy(&mut ur, &mut cw).await;
            let _ = cw.shutdown().await;
        };
        tokio::join!(up, down);
        let _ = done.send((head, sent));
    });
    (port, seen)
}

#[tokio::test]
async fn through_a_connect_proxy_tls_stays_end_to_end_and_checked() {
    let ca = Authority::new();
    let server = serve(&ca, Offer::Everything).await;
    let (proxy_port, seen) = proxy().await;

    // The client connects to the proxy, asks for the server, then runs TLS over it.
    let mut tcp = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    tcp.write_all(
        format!(
            "CONNECT tls-test.invalid:{server} HTTP/1.1\r\nHost: tls-test.invalid:{server}\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut answer = Vec::new();
    let mut b = [0u8; 1];
    while !answer.ends_with(b"\r\n\r\n") {
        tcp.read_exact(&mut b).await.unwrap();
        answer.push(b[0]);
    }
    assert!(answer.starts_with(b"HTTP/1.1 200"));
    let mut tls = TlsConnector::from(config_for(&ca))
        .connect(ServerName::try_from(HOST).unwrap(), tcp)
        .await
        .unwrap();
    tls.write_all(b"ping").await.unwrap();
    let mut reply = Vec::new();
    let _ = tls.read_to_end(&mut reply).await;
    assert_eq!(reply, b"ok");
    // The hybrid exchange and the certificate check happened with the server, not the proxy.
    assert!(handshake_of(tls.get_ref().1).unwrap().post_quantum());
    drop(tls);

    let (head, sent) = seen.await.unwrap();
    assert!(head.starts_with("CONNECT tls-test.invalid:"), "{head}");
    assert!(!head.to_ascii_lowercase().contains("authorization"));
    // What the proxy could read is a TLS handshake and ciphertext, not the request.
    assert_eq!(sent[0], 0x16, "not a TLS handshake record");
    assert!(!sent.windows(4).any(|w| w == b"ping"));
}

#[tokio::test]
async fn a_certificate_of_another_authority_is_refused_through_a_proxy_too() {
    let ca = Authority::new();
    let other = Authority::new();
    let server = serve(&ca, Offer::Everything).await;
    let (proxy_port, _seen) = proxy().await;
    let mut tcp = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    tcp.write_all(format!("CONNECT tls-test.invalid:{server} HTTP/1.1\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut answer = Vec::new();
    let mut b = [0u8; 1];
    while !answer.ends_with(b"\r\n\r\n") {
        tcp.read_exact(&mut b).await.unwrap();
        answer.push(b[0]);
    }
    let result = TlsConnector::from(config_for(&other))
        .connect(ServerName::try_from(HOST).unwrap(), tcp)
        .await;
    assert!(result.is_err(), "an unknown authority must be refused");
}
