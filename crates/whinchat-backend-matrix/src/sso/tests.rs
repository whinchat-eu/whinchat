use super::*;
use crate::server::Server;
use whinchat_protocol::SecurityPolicy;

fn server() -> Server {
    Server::parse("https://matrix.example.invalid", SecurityPolicy::default()).unwrap()
}

const FLOWS: &str = r#"{"flows":[
  {"type":"m.login.password"},
  {"type":"m.login.sso","identity_providers":[
    {"id":"oidc-demo","name":"Demo Login","brand":"github","icon":"mxc://example.invalid/x"},
    {"id":"saml","name":"  "},
    {"id":"bad id with blanks","name":"Bad"},
    {"id":"oidc-demo","name":"Duplicate"},
    {"name":"No id"},
    {"id":"ctl","name":"A\u0007B\nC"},
    {"id":"bidi","name":"Ok\u202eevil\u2066x\u200fy\u200bz"}
  ]},
  {"type":"m.login.token"},
  {"type":"m.login.application_service"}
]}"#;

#[test]
fn the_flows_name_password_sso_and_providers() {
    let o = parse_login_flows(FLOWS.as_bytes()).unwrap();
    assert!(o.password && o.sso);
    let got: Vec<(&str, &str)> = o
        .providers
        .iter()
        .map(|p| (p.id.as_str(), p.name.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("oidc-demo", "Demo Login"),
            ("saml", "saml"),
            ("ctl", "ABC"),
            ("bidi", "Okevilxyz")
        ]
    );
}

#[test]
fn a_server_with_password_only_offers_no_sso() {
    let o = parse_login_flows(br#"{"flows":[{"type":"m.login.password"}]}"#).unwrap();
    assert!(o.password && !o.sso && o.providers.is_empty());
}

#[test]
fn sso_without_providers_lets_the_server_choose() {
    let o = parse_login_flows(br#"{"flows":[{"type":"m.login.sso"}]}"#).unwrap();
    assert!(o.sso && !o.password && o.providers.is_empty());
}

#[test]
fn hostile_flow_documents_are_errors_or_bounded() {
    for bad in [
        &b""[..],
        b"null",
        b"[]",
        b"{}",
        b"{\"flows\":3}",
        b"\xff\xfe",
    ] {
        assert!(parse_login_flows(bad).is_err(), "{bad:?}");
    }
    // Odd members are skipped, not trusted.
    let o = parse_login_flows(
        br#"{"flows":[1,null,"x",{"type":5},{"type":"m.login.sso","identity_providers":"no"}]}"#,
    )
    .unwrap();
    assert!(o.sso && o.providers.is_empty());
    // Thousands of providers and a very long name stay within the caps.
    let many: Vec<String> = (0..5000)
        .map(|i| format!(r#"{{"id":"p{i}","name":"{}"}}"#, "n".repeat(1000)))
        .collect();
    let doc = format!(
        r#"{{"flows":[{{"type":"m.login.sso","identity_providers":[{}]}}]}}"#,
        many.join(",")
    );
    let o = parse_login_flows(doc.as_bytes()).unwrap();
    assert_eq!(o.providers.len(), MAX_PROVIDERS);
    assert!(o.providers.iter().all(|p| p.name.chars().count() <= 100));
    // A provider id that is not a path segment is never listed.
    let o = parse_login_flows(
        br#"{"flows":[{"type":"m.login.sso","identity_providers":[{"id":"../../x","name":"a"},{"id":"a/b","name":"b"},{"id":"a?b","name":"c"},{"id":"..","name":"d"},{"id":".","name":"e"}]}]}"#,
    )
    .unwrap();
    assert!(o.providers.is_empty());
}

#[test]
fn the_redirect_must_be_the_ipv4_loopback_over_http() {
    assert!(check_redirect("http://127.0.0.1:41234/sso/abc").is_ok());
    for bad in [
        "",
        "https://127.0.0.1:1/x",
        "http://localhost:1/x",
        "http://127.0.0.1/x",
        "http://127.0.0.1:0/x",
        "http://[::1]:1/x",
        "http://evil.example.invalid:1/x",
        "http://127.0.0.1.evil.example.invalid:1/x",
        "http://user@127.0.0.1:1/x",
        "http://127.0.0.1:1/x#frag",
        "http://127.0.0.1:1/x?loginToken=t",
        "javascript:alert(1)",
        "//127.0.0.1:1/x",
        // The URL parser drops tabs and line breaks inside the text; such an
        // address is not the one that was checked.
        "http://127.0.\t0.1:4000/sso/n",
        "http://127.0.0.1:4000/ss\no/n",
        "http://127.0.0.1:4000/\rsso/n",
        "http://127.0.0.1:4000/sso/n ",
        " http://127.0.0.1:4000/sso/n",
        "http://127.0.0.1:4000/sso/n\u{7f}",
        "http://127.0.0.1:4000/sso/n\u{a0}",
    ] {
        assert_eq!(
            check_redirect(bad).unwrap_err().kind(),
            ErrorKind::InvalidInput,
            "{bad}"
        );
    }
}

#[test]
fn the_crash_of_the_fuzz_target_is_rejected() {
    // Found by the `matrix_sso` target: TABs inside the host.
    let text = include_str!("../../../../fuzz/seeds/matrix_sso/tabs_inside_host.txt");
    let redirect = check_redirect("http://127.0.0.1:4000/sso/n").unwrap();
    assert!(login_token(text, &redirect).is_err());
    assert!(check_redirect(text).is_err());
}

#[test]
fn the_page_carries_the_redirect_as_one_encoded_parameter() {
    let redirect = check_redirect("http://127.0.0.1:4000/sso/n0nce").unwrap();
    let page = sso_page(&server(), None, &redirect).unwrap();
    assert_eq!(
        page,
        "https://matrix.example.invalid/_matrix/client/v3/login/sso/redirect?redirectUrl=http%3A%2F%2F127.0.0.1%3A4000%2Fsso%2Fn0nce"
    );
    let page = sso_page(&server(), Some("oidc-demo"), &redirect).unwrap();
    assert!(page.contains("/login/sso/redirect/oidc-demo?redirectUrl="));
    // A server under a path keeps its path.
    let base = Server::parse("https://example.invalid/mx/", SecurityPolicy::default()).unwrap();
    assert!(
        sso_page(&base, None, &redirect)
            .unwrap()
            .starts_with("https://example.invalid/mx/_matrix/client/v3/login/sso/redirect?")
    );
    for bad in ["a/b", "..", "a?b", "a b", ""] {
        assert!(sso_page(&server(), Some(bad), &redirect).is_err(), "{bad}");
    }
}

#[test]
fn the_token_is_taken_only_from_the_address_that_was_given() {
    let redirect = check_redirect("http://127.0.0.1:4000/sso/n0nce").unwrap();
    let t = login_token(
        "http://127.0.0.1:4000/sso/n0nce?loginToken=syt_a%2Bb",
        &redirect,
    )
    .unwrap();
    assert_eq!(t.expose(), "syt_a+b");
    // Whitespace around the address (a pasted line) is still dropped.
    assert!(login_token(" http://127.0.0.1:4000/sso/n0nce?loginToken=t\n", &redirect).is_ok());
    for bad in [
        "http://127.0.0.1:4001/sso/n0nce?loginToken=t",
        "http://127.0.0.1:4000/sso/other?loginToken=t",
        "http://127.0.0.1:4000/sso/n0nce",
        "http://127.0.0.1:4000/sso/n0nce?loginToken=",
        "http://127.0.0.1:4000/sso/n0nce?loginToken=a&loginToken=b",
        "https://127.0.0.1:4000/sso/n0nce?loginToken=t",
        "http://evil.example.invalid:4000/sso/n0nce?loginToken=t",
        "http://u@127.0.0.1:4000/sso/n0nce?loginToken=t",
        "http://127.0.0.1:4000/sso/n0nce?loginToken=a%00b",
        // Tabs and line breaks the URL parser would silently remove.
        "http://127.0.\t0.1:4000/sso/n0nce?loginToken=t",
        "http://127.0.0.1:4000/sso/n0\nnce?loginToken=t",
        "http://127.0.0.1:4000/sso/n0nce?login\rToken=t",
        "http://127.0.0.1:4000/sso/n0nce?loginToken=a\tb",
        "http://127.0.0.1:4000/sso/n0nce?loginToken=a b",
        // The same host in another spelling (found by the fuzzer).
        "http://127.1:4000/sso/n0nce?loginToken=t",
        "http://0x7f.0.0.1:4000/sso/n0nce?loginToken=t",
        "http://2130706433:4000/sso/n0nce?loginToken=t",
        "http://127.0.0.1:4000/sso/n0nceX?loginToken=t",
        "not an address",
        "",
    ] {
        assert!(login_token(bad, &redirect).is_err(), "{bad}");
    }
    let long = format!(
        "http://127.0.0.1:4000/sso/n0nce?loginToken={}",
        "a".repeat(5000)
    );
    assert!(login_token(&long, &redirect).is_err());
}

#[test]
fn the_token_never_shows_in_an_error() {
    let redirect = check_redirect("http://127.0.0.1:4000/sso/n0nce").unwrap();
    let e = login_token("http://127.0.0.1:9/x?loginToken=SECRETTOKEN", &redirect).unwrap_err();
    assert!(!e.message().contains("SECRETTOKEN"));
    assert!(!format!("{:?}", Secret::new("SECRETTOKEN")).contains("SECRETTOKEN"));
}

// ---- against a local TLS server -------------------------------------------

mod served {
    use std::sync::Arc;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;
    use whinchat_protocol::{ErrorKind, SecurityPolicy, SignInMethod};
    use whinchat_tls::test_server::{Authority, Offer, server_config};

    use super::*;
    use crate::client::{Env, Timing};
    use crate::secret::MemoryStore;

    /// Answers every request with `status` and `body`; returns the address
    /// and the root certificate of its authority.
    async fn serve(status: &'static str, body: Vec<u8>) -> (String, Vec<u8>) {
        let authority = Authority::new();
        let acceptor = TlsAcceptor::from(server_config(&authority, Offer::Everything));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let body = body.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut buf = [0u8; 2048];
                    let _ = tls.read(&mut buf).await;
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = tls.write_all(head.as_bytes()).await;
                    let _ = tls.write_all(&body).await;
                    let _ = tls.shutdown().await;
                });
            }
        });
        (format!("https://127.0.0.1:{port}"), authority.ca_der())
    }

    fn inner(url: &str, ca: Vec<u8>) -> Inner {
        let env = Env {
            secrets: Arc::new(MemoryStore::default()),
            state_dir: None,
            data_dir: None,
            extra_roots: vec![ca],
            direct: true,
            timing: Timing::default(),
        };
        let server = Server::parse(url, SecurityPolicy::default()).unwrap();
        Inner::new("p", env, Some(server)).unwrap()
    }

    #[tokio::test]
    async fn the_options_come_from_the_login_flows_of_the_server() {
        let (url, ca) = serve("200 OK", super::FLOWS.as_bytes().to_vec()).await;
        let o = inner(&url, ca).sso_options().await.unwrap();
        assert!(o.password && o.sso);
        assert_eq!(
            o.providers.first().map(|p| p.id.as_str()),
            Some("oidc-demo")
        );
    }

    #[tokio::test]
    async fn a_server_without_sso_offers_the_password_only() {
        let (url, ca) = serve(
            "200 OK",
            br#"{"flows":[{"type":"m.login.password"}]}"#.to_vec(),
        )
        .await;
        let o = inner(&url, ca).sso_options().await.unwrap();
        assert!(o.password && !o.sso && o.providers.is_empty());
    }

    #[tokio::test]
    async fn a_failing_or_hostile_server_gives_an_error_not_options() {
        let (url, ca) = serve("500 Internal Server Error", b"{}".to_vec()).await;
        assert_eq!(
            inner(&url, ca).sso_options().await.unwrap_err().kind(),
            ErrorKind::Service
        );
        let (url, ca) = serve("200 OK", b"not json".to_vec()).await;
        assert_eq!(
            inner(&url, ca).sso_options().await.unwrap_err().kind(),
            ErrorKind::Service
        );
        // An answer far beyond any real one is cut off, not buffered.
        let (url, ca) = serve("200 OK", vec![b' '; MAX_LOGIN_BODY + 4096]).await;
        assert_eq!(
            inner(&url, ca).sso_options().await.unwrap_err().kind(),
            ErrorKind::Service
        );
    }

    #[tokio::test]
    async fn only_the_started_sign_in_can_be_completed_and_only_once() {
        let (url, ca) = serve("200 OK", b"{}".to_vec()).await;
        // The loopback rule is checked at the start, not only at the end.
        let i = Arc::new(inner(&url, ca));
        assert_eq!(
            i.begin_sso(None, "https://127.0.0.1:1/sso/x")
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
        let redirect = "http://127.0.0.1:39001/sso/abc";
        let p = i.begin_sso(None, redirect).unwrap();
        assert!(p.needs_response && p.method == SignInMethod::Browser);
        // Another prompt id (a stale one) finds nothing and leaves the start alone.
        let mut stale = p.clone();
        stale.id += 1;
        let e = i
            .complete_sso(&stale, &format!("{redirect}?loginToken=t"))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        // A wrong address ends the attempt; a repeat finds it used up.
        let e = i
            .complete_sso(&p, "http://127.0.0.1:39001/sso/zzz?loginToken=t")
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::SignInDeclined);
        let e = i
            .complete_sso(&p, &format!("{redirect}?loginToken=t"))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        // The token is in no message.
        assert!(!format!("{e:?}{}", e.message()).contains("loginToken=t"));
    }
}
