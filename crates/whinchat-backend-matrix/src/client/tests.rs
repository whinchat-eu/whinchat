// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The transport checks against local TLS servers with their own authority.

use std::sync::Arc;

use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use whinchat_protocol::{ErrorKind, SecurityPolicy};
use whinchat_tls::test_server::{Authority, Offer, server_config};

use super::*;
use crate::secret::MemoryStore;

const PQ: SecurityPolicy = SecurityPolicy {
    allow_unprotected: false,
    require_quantum_safe: true,
};

/// A TLS server on 127.0.0.1 that reads what the client sends and counts the
/// connections; returns its address, the authority's root and the counter.
async fn serve(offer: Offer) -> (String, Vec<u8>, Arc<std::sync::atomic::AtomicUsize>) {
    let authority = Authority::new();
    let acceptor = TlsAcceptor::from(server_config(&authority, offer));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = accepted.clone();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(mut tls) = acceptor.accept(tcp).await {
                    let mut buf = [0u8; 64];
                    let _ = tls.read(&mut buf).await;
                }
            });
        }
    });
    (
        format!("https://127.0.0.1:{port}"),
        authority.ca_der(),
        accepted,
    )
}

fn inner(url: &str, roots: Vec<Vec<u8>>, policy: SecurityPolicy) -> Inner {
    let env = Env {
        secrets: Arc::new(MemoryStore::default()),
        state_dir: None,
        data_dir: None,
        extra_roots: roots,
        direct: true,
        timing: Timing::default(),
    };
    let server = Server::parse(url, SecurityPolicy::default()).unwrap();
    let i = Inner::new("p", env, Some(server)).unwrap();
    lock(&i.state).policy = policy;
    i
}

#[tokio::test]
async fn the_handshake_is_read_from_a_connection_that_sends_nothing() {
    let (url, ca, accepted) = serve(Offer::HybridOnly).await;
    let i = inner(&url, vec![ca], SecurityPolicy::default());
    let server = i.server().unwrap();
    let hs = i.handshake(&server).await.unwrap();
    assert_eq!(
        (hs.version.as_str(), hs.group.as_str()),
        ("TLS 1.3", "X25519MLKEM768")
    );
    assert!(hs.post_quantum());
    // Kept: asking again makes no connection.
    i.handshake(&server).await.unwrap();
    assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_classical_server_is_reported_and_refused_when_post_quantum_is_required() {
    let (url, ca, _) = serve(Offer::ClassicalOnly).await;
    let i = inner(&url, vec![ca.clone()], SecurityPolicy::default());
    let hs = i.handshake(&i.server().unwrap()).await.unwrap();
    assert!(!hs.post_quantum() && hs.version == "TLS 1.3");
    // The same server with the requirement: refused on the connection, before
    // anything is written to it.
    let strict = inner(&url, vec![ca], PQ);
    let e = strict.http.get(&url).send().await.unwrap_err();
    assert_eq!(refused(&e), Some(&Refused::NotQuantumSafe));
    // The first handshake was still noted, so security() can say what it is.
    let hs = strict.handshake(&strict.server().unwrap()).await.unwrap();
    assert!(!hs.post_quantum());
}

#[tokio::test]
async fn the_hybrid_meets_the_requirement() {
    let (url, ca, _) = serve(Offer::Everything).await;
    let i = inner(&url, vec![ca], PQ);
    // The server closes after reading; the request itself fails, but not by
    // the policy.
    let e = i.http.get(&url).send().await.unwrap_err();
    assert!(refused(&e).is_none(), "{e}");
}

#[tokio::test]
async fn an_untrusted_certificate_gives_no_handshake_and_a_failure_is_not_repeated_at_once() {
    let (url, _ca, accepted) = serve(Offer::Everything).await;
    let i = inner(&url, vec![], SecurityPolicy::default());
    let server = i.server().unwrap();
    assert!(i.handshake(&server).await.is_none());
    let seen = accepted.load(std::sync::atomic::Ordering::SeqCst);
    assert!(i.handshake(&server).await.is_none());
    assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), seen);
}

#[tokio::test]
async fn plain_http_needs_the_policy_and_never_meets_post_quantum() {
    let http = Server::parse(
        "http://127.0.0.1:1",
        SecurityPolicy {
            allow_unprotected: true,
            ..SecurityPolicy::default()
        },
    )
    .unwrap();
    let i = inner("https://127.0.0.1:1", vec![], SecurityPolicy::default());
    let lax = SecurityPolicy {
        allow_unprotected: true,
        require_quantum_safe: false,
    };
    let both = SecurityPolicy {
        allow_unprotected: true,
        require_quantum_safe: true,
    };
    assert_eq!(
        i.check_transport(&http, SecurityPolicy::default())
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InsecureConnection
    );
    assert!(i.check_transport(&http, lax).await.is_ok());
    assert_eq!(
        i.check_transport(&http, both).await.unwrap_err().kind(),
        ErrorKind::InsecureConnection
    );
    assert!(i.handshake(&http).await.is_none());
}

/// A server that answers every request with a server error: the SDK on its own repeats such a
/// request for a quarter of an hour (and waits as long as a rate limit asks); ours sends it once,
/// like the other backends, and leaves the retry to the caller.
#[tokio::test]
async fn a_server_error_is_not_repeated_by_the_sdk() {
    use whinchat_tls::test_faults::{Fault, FaultProxy};
    let unused: std::net::SocketAddr = "127.0.0.1:9".parse().unwrap();
    let proxy = FaultProxy::https(unused);
    proxy.inject("", Fault::status(502), usize::MAX);
    let i = inner(
        &proxy.url(),
        vec![proxy.root_der()],
        SecurityPolicy::default(),
    );
    let server = i.server().unwrap();
    let client = i.build_client(&server, None).await.unwrap();
    let r = tokio::time::timeout(
        Duration::from_secs(20),
        client.matrix_auth().get_login_types(),
    )
    .await;
    assert!(r.expect("the request ends").is_err());
    assert_eq!(proxy.hits(""), 1);
}

/// A gateway in front of the homeserver answers 502, 503 or 504 when it cannot reach it: that
/// is a server out of reach (with or without a Matrix error body), not an error of the service.
#[tokio::test]
async fn a_gateway_error_is_a_network_error() {
    use whinchat_tls::test_faults::{Fault, FaultProxy};
    let unused: std::net::SocketAddr = "127.0.0.1:9".parse().unwrap();
    let proxy = FaultProxy::https(unused);
    let i = inner(
        &proxy.url(),
        vec![proxy.root_der()],
        SecurityPolicy::default(),
    );
    let server = i.server().unwrap();
    let client = i.build_client(&server, None).await.unwrap();
    for code in [502, 503, 504] {
        for body in [
            "<html>Bad Gateway</html>",
            r#"{"errcode":"M_UNKNOWN","error":"x"}"#,
        ] {
            proxy.clear();
            proxy.inject(
                "",
                Fault::Status {
                    code,
                    headers: Vec::new(),
                    body: body.into(),
                },
                usize::MAX,
            );
            let e = client.matrix_auth().get_login_types().await.unwrap_err();
            assert_eq!(map_http(&e).kind(), ErrorKind::Network, "{code} {body}");
        }
    }
    // A server error of the homeserver itself stays one.
    proxy.clear();
    proxy.inject("", Fault::status(500), usize::MAX);
    let e = client.matrix_auth().get_login_types().await.unwrap_err();
    assert_eq!(map_http(&e).kind(), ErrorKind::Service);
}

/// A login answer's `well_known` names another homeserver (here plain http): the client keeps
/// the address that was set and checked, so the token (and the password the cross-signing setup
/// sends next) never goes to a host the policy did not see.
#[tokio::test]
async fn a_login_answer_cannot_move_the_client_to_another_server() {
    use whinchat_tls::test_faults::{Fault, FaultProxy};
    let unused: std::net::SocketAddr = "127.0.0.1:9".parse().unwrap();
    let proxy = FaultProxy::https(unused);
    let json = |body: &str| Fault::Status {
        code: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.into(),
    };
    proxy.inject("/versions", json(r#"{"versions":["v1.11"]}"#), usize::MAX);
    proxy.inject(
        "/login",
        Fault::Status {
            code: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: r#"{"user_id":"@u:example.invalid","access_token":"dummy","device_id":"DUMMY",
                "well_known":{"m.homeserver":{"base_url":"http://127.0.0.1:9/"}}}"#
                .into(),
        },
        usize::MAX,
    );
    let i = inner(
        &proxy.url(),
        vec![proxy.root_der()],
        SecurityPolicy::default(),
    );
    let server = i.server().unwrap();
    let client = i.build_client(&server, None).await.unwrap();
    client
        .matrix_auth()
        .login_username("u", "dummy")
        .send()
        .await
        .unwrap();
    assert_eq!(
        client.homeserver().origin(),
        url::Url::parse(&proxy.url()).unwrap().origin()
    );
}

/// The homeserver learns the program's name, not its version: every request of the client
/// carries `User-Agent: Whinchat`.
#[tokio::test]
async fn the_user_agent_names_the_program_without_its_version() {
    use tokio::io::AsyncWriteExt;
    let authority = Authority::new();
    let acceptor = TlsAcceptor::from(server_config(&authority, Offer::Everything));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "https://127.0.0.1:{}",
        listener.local_addr().unwrap().port()
    );
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut tls = acceptor.accept(tcp).await.unwrap();
        let mut head = Vec::new();
        let mut buf = [0u8; 1024];
        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = tls.read(&mut buf).await.unwrap();
            assert!(n > 0, "the request ends early");
            head.extend_from_slice(&buf[..n]);
        }
        tls.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .await
            .unwrap();
        String::from_utf8(head).unwrap()
    });
    let i = inner(&url, vec![authority.ca_der()], SecurityPolicy::default());
    i.http.get(&url).send().await.unwrap();
    let head = server.await.unwrap();
    let agents: Vec<&str> = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
        .map(|(_, v)| v.trim())
        .collect();
    assert_eq!(agents, ["Whinchat"], "{head}");
}

/// Without the keyring (it was locked at start, so the account looks signed out) a new sign-in
/// keeps its store in memory: the store on disk may still belong to the session in the keyring
/// and is left alone, by the password and by the browser sign-in.
#[tokio::test]
async fn a_sign_in_without_the_keyring_leaves_the_store_on_disk() {
    use whinchat_tls::test_faults::{Fault, FaultProxy};
    let unused: std::net::SocketAddr = "127.0.0.1:9".parse().unwrap();
    let proxy = FaultProxy::https(unused);
    proxy.inject("", Fault::status(403), usize::MAX);
    let data =
        std::env::temp_dir().join(format!("whinchat-matrix-keep-store-{}", std::process::id()));
    let kept = profile::store_dir(&data, "p").join("matrix-sdk-crypto.sqlite3");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(&kept, b"old session").unwrap();
    let env = Env {
        secrets: Arc::new(MemoryStore::default()),
        state_dir: None,
        data_dir: Some(data.clone()),
        extra_roots: vec![proxy.root_der()],
        direct: true,
        timing: Timing::default(),
    };
    let server = Server::parse(&proxy.url(), SecurityPolicy::default()).unwrap();
    let i = Arc::new(Inner::new("p", env, Some(server)).unwrap());
    i.sign_in_password("u", "pw", AccountKind::Personal)
        .await
        .unwrap_err();
    assert!(kept.exists(), "the password sign-in removed the store");
    let redirect = "http://127.0.0.1:39001/sso/abc";
    let p = i.begin_sso(None, redirect).unwrap();
    i.complete_sso(&p, &format!("{redirect}?loginToken=t"))
        .await
        .unwrap_err();
    assert!(kept.exists(), "the browser sign-in removed the store");
    let _ = std::fs::remove_dir_all(&data);
}
