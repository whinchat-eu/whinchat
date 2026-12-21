//! The connection through a proxy: a mock `CONNECT` proxy on 127.0.0.1 that bridges to the
//! local TLS server, with hostile behaviours; the table of address spellings; fail closed.

use std::net::SocketAddr;

use url::Url;
use whinchat_tls::netconf::{NetConf, ProxyMode};
use whinchat_tls::test_server::{MockProxy, ProxyBehaviour};

use super::*;
use crate::egress::{HostError, Refusal, check_host, check_target, denied};

fn manual(proxy: &MockProxy, no_proxy: &str, auth: bool) -> NetConf {
    NetConf {
        proxy: ProxyMode::Manual {
            url: proxy.url(),
            no_proxy: no_proxy.into(),
            auth,
        },
        ..NetConf::default()
    }
}

fn target(server: &Server) -> SocketAddr {
    SocketAddr::new(ip("127.0.0.1"), server.port)
}

/// A provider that goes through `proxy`; the resolver knows no name at all (a lookup would
/// fail the request), so a passing request proves that the name was not resolved here.
fn through(
    proxy: &MockProxy,
    server: &Server,
    conf: impl FnOnce(NetConf) -> NetConf,
) -> PluginHttp {
    let net = conf(manual(proxy, "", false));
    let mut p = PluginHttp::for_tests(Fake::new(&[]), Limits::default(), server)
        .with_egress(Egress::new(net, None, Vec::new()));
    p.total = Duration::from_secs(5);
    p
}

fn ok_server() -> Server {
    plain(|_| respond("200 OK", "", b"hello"))
}

#[tokio::test]
async fn a_request_goes_through_the_proxy_with_the_name_and_without_a_local_lookup() {
    let server = ok_server();
    let proxy = MockProxy::start(ProxyBehaviour::Tunnel, target(&server));
    let fake = Fake::new(&[]);
    let mut p = through(&proxy, &server, |c| c);
    p.resolver = fake.clone();
    assert_eq!(
        get(&p, "https://a.example.invalid/v1/x", 100).await,
        Ok(b"hello".to_vec())
    );
    // The proxy was asked for the NAME (it resolves it), never for an address.
    assert_eq!(
        proxy.connects(),
        vec![format!("{A}:{}", server.port)],
        "{:?}",
        proxy.requests()
    );
    assert_eq!(fake.lookups(A), 0);
    // TLS runs end to end: the server saw the name as SNI and the certificate was checked.
    let seen = lock(&server.seen).clone();
    assert_eq!(seen[0].sni.as_deref(), Some(A));
    // No login was set, so none is sent.
    assert!(
        !proxy.requests()[0]
            .to_ascii_lowercase()
            .contains("proxy-authorization")
    );
}

#[tokio::test]
async fn the_proxy_login_is_sent_to_the_proxy_only() {
    let server = ok_server();
    let proxy = MockProxy::start(ProxyBehaviour::Tunnel, target(&server));
    let net = manual(&proxy, "", true);
    let p = PluginHttp::for_tests(Fake::new(&[]), Limits::default(), &server)
        .with_egress(Egress::new(net, Some("alice:s3cret".into()), Vec::new()));
    assert_eq!(
        get(&p, "https://a.example.invalid/", 100).await,
        Ok(b"hello".to_vec())
    );
    let head = proxy.requests()[0].to_ascii_lowercase();
    // "alice:s3cret" in base64.
    assert!(
        head.contains("proxy-authorization: basic ywxpy2u6cznjcmv0"),
        "{head}"
    );
    // Nothing of it reached the server.
    let seen = lock(&server.seen).clone();
    assert!(!seen[0].head.to_ascii_lowercase().contains("authorization"));
}

#[tokio::test]
async fn a_proxy_that_refuses_fails_the_request_and_nothing_goes_direct() {
    for behaviour in [
        ProxyBehaviour::Status(407),
        ProxyBehaviour::Status(403),
        ProxyBehaviour::Status(502),
        ProxyBehaviour::Status(302),
    ] {
        let server = ok_server();
        let proxy = MockProxy::start(behaviour, target(&server));
        // The resolver would answer a public address and the dial map would reach the server
        // directly: a fallback would succeed. It must not.
        let mut p = through(&proxy, &server, |c| c);
        p.resolver = public_fake();
        assert_eq!(
            get(&p, "https://a.example.invalid/", 100).await,
            Err(Fail::Failed),
            "{behaviour:?}"
        );
        assert_eq!(proxy.connects().len(), 1, "{behaviour:?}");
        assert_eq!(
            server.connections.load(Ordering::SeqCst),
            0,
            "{behaviour:?}"
        );
    }
}

#[tokio::test]
async fn a_proxy_that_never_answers_ends_with_the_time_limit() {
    let server = ok_server();
    let proxy = MockProxy::start(ProxyBehaviour::Hang, target(&server));
    let mut p = through(&proxy, &server, |c| c);
    p.total = Duration::from_millis(600);
    let started = std::time::Instant::now();
    assert_eq!(
        get(&p, "https://a.example.invalid/", 100).await,
        Err(Fail::Failed)
    );
    assert!(started.elapsed() < Duration::from_secs(4));
    assert_eq!(server.connections.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_proxy_answer_that_is_too_big_is_refused() {
    let server = ok_server();
    let proxy = MockProxy::start(ProxyBehaviour::Oversize, target(&server));
    let p = through(&proxy, &server, |c| c);
    assert_eq!(
        get(&p, "https://a.example.invalid/", 100).await,
        Err(Fail::Failed)
    );
    assert_eq!(server.connections.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_broken_setting_or_a_demanded_proxy_connects_to_nothing() {
    let server = ok_server();
    let proxy = MockProxy::start(ProxyBehaviour::Tunnel, target(&server));
    for conf in [
        NetConf {
            proxy: ProxyMode::Blocked,
            ..NetConf::default()
        },
        // The policy demands a proxy, the setting says direct.
        NetConf {
            proxy: ProxyMode::Direct,
            require_proxy: true,
            ..NetConf::default()
        },
    ] {
        let mut p = PluginHttp::for_tests(public_fake(), Limits::default(), &server)
            .with_egress(Egress::new(conf, None, Vec::new()));
        p.total = Duration::from_secs(5);
        assert_eq!(
            get(&p, "https://a.example.invalid/", 100).await,
            Err(Fail::Proxy)
        );
        assert_eq!(
            open(&p, "https://news.example.com/", Kind::Page).await,
            Err(Fail::Proxy)
        );
    }
    assert!(proxy.connects().is_empty());
    assert_eq!(server.connections.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_exception_list_goes_direct_with_the_pin() {
    let server = ok_server();
    let proxy = MockProxy::start(ProxyBehaviour::Status(500), target(&server));
    let mut p = PluginHttp::for_tests(public_fake(), Limits::default(), &server).with_egress(
        Egress::new(manual(&proxy, ".example.invalid", false), None, Vec::new()),
    );
    p.total = Duration::from_secs(5);
    assert_eq!(
        get(&p, "https://a.example.invalid/", 100).await,
        Ok(b"hello".to_vec())
    );
    assert!(proxy.connects().is_empty());
}

#[tokio::test]
async fn the_deny_list_of_the_policy_stops_a_host_on_either_route() {
    let server = ok_server();
    let proxy = MockProxy::start(ProxyBehaviour::Tunnel, target(&server));
    for net in [
        manual(&proxy, "", false),
        NetConf {
            proxy: ProxyMode::Direct,
            ..NetConf::default()
        },
    ] {
        let p = PluginHttp::for_tests(public_fake(), Limits::default(), &server)
            .with_egress(Egress::new(net, None, vec!["*.example.invalid".into()]));
        assert_eq!(
            get(&p, "https://a.example.invalid/", 100).await,
            Err(Fail::Blocked)
        );
    }
    assert!(proxy.connects().is_empty());
    assert_eq!(server.connections.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_redirect_to_an_internal_name_is_refused_on_every_hop_through_the_proxy() {
    for location in [
        "https://127.0.0.1/",
        "https://localhost/",
        "https://intranet/",
        "https://wiki.corp/",
        "https://printer.local/",
        "https://metadata.internal/",
        "https://0x7f.1/",
        "https://2130706433/",
        "https://[::ffff:7f00:1]/",
        "https://10.0.0.1.nip.io/",
        "https://a-169-254-169-254.sslip.io/",
        "http://news.example.com/",
        "https://news.example.com:8443/",
        "https://user:pw@news.example.com/",
    ] {
        let loc = location.to_string();
        let server = plain(move |_| respond("302 Found", &format!("location: {loc}\r\n"), b""));
        let proxy = MockProxy::start(ProxyBehaviour::Tunnel, target(&server));
        let p = through(&proxy, &server, |c| c);
        assert_eq!(
            open(&p, "https://news.example.com/go", Kind::Page).await,
            Err(Fail::Url),
            "{location}"
        );
        // Only the first hop was connected; the hop to the internal name never was.
        assert_eq!(proxy.connects().len(), 1, "{location}");
    }
}

#[tokio::test]
async fn the_open_mode_reaches_a_public_name_through_the_proxy_and_follows_a_good_redirect() {
    let server = plain(|seen| {
        if seen.path() == "/go" {
            respond(
                "302 Found",
                "location: https://other.example.com/page\r\n",
                b"",
            )
        } else {
            respond("200 OK", "content-type: text/html\r\n", b"<html></html>")
        }
    });
    let proxy = MockProxy::start(ProxyBehaviour::Tunnel, target(&server));
    let p = through(&proxy, &server, |c| c);
    let got = open(&p, "https://news.example.com/go", Kind::Page)
        .await
        .unwrap();
    assert_eq!(got.host, "other.example.com");
    let hosts: Vec<String> = proxy
        .connects()
        .iter()
        .map(|c| c.rsplit_once(':').unwrap().0.to_string())
        .collect();
    assert_eq!(hosts, ["news.example.com", "other.example.com"]);
}

#[tokio::test]
async fn the_answer_limits_hold_through_the_proxy() {
    let server = plain(|seen| match seen.path() {
        "/big" => respond(
            "200 OK",
            "content-type: image/png\r\n",
            &vec![0u8; 2 * 1024 * 1024 + 1],
        ),
        "/text" => respond("200 OK", "content-type: text/plain\r\n", b"x"),
        _ => respond(
            "200 OK",
            "content-type: text/html\r\n",
            &vec![b'a'; 300 * 1024],
        ),
    });
    let proxy = MockProxy::start(ProxyBehaviour::Tunnel, target(&server));
    let p = through(&proxy, &server, |c| c);
    assert_eq!(
        open(&p, "https://news.example.com/big", Kind::Picture).await,
        Err(Fail::TooLarge)
    );
    // The wrong type for what was asked.
    assert_eq!(
        open(&p, "https://news.example.com/text", Kind::Page).await,
        Err(Fail::Failed)
    );
    // A page is cut at the cap, not refused.
    let page = open(&p, "https://news.example.com/page", Kind::Page)
        .await
        .unwrap();
    assert_eq!(page.body.len(), MAX_PAGE_BYTES);
}

// ---- the table of spellings ----

fn url_ok(s: &str) -> Result<String, Refusal> {
    check_target(&Url::parse(s).unwrap_or_else(|_| panic!("{s}")))
}

#[test]
fn address_spellings_and_internal_names_never_pass_the_proxy_check() {
    for s in [
        // IPv4 in every spelling the URL parser normalises to an address
        "https://127.0.0.1/",
        "https://127.1/",
        "https://2130706433/",
        "https://0x7f000001/",
        "https://0x7f.0.0.1/",
        "https://0177.0.0.1/",
        "https://017700000001/",
        "https://10.0.0.1/",
        "https://169.254.169.254/",
        "https://0/",
        "https://0.0.0.0/",
        "https://8.8.8.8/",
        // IPv6
        "https://[::1]/",
        "https://[::]/",
        "https://[::ffff:127.0.0.1]/",
        "https://[::ffff:7f00:1]/",
        "https://[fe80::1]/",
        "https://[fd00::1]/",
        "https://[64:ff9b::7f00:1]/",
        "https://[2606:4700::1111]/",
        // names that mean "inside"
        "https://localhost/",
        "https://LOCALHOST/",
        "https://localhost./",
        "https://a.localhost/",
        "https://printer.local/",
        "https://metadata.internal/",
        "https://router.home.arpa/",
        "https://x.lan/",
        "https://intranet/",
        "https://wiki.corp/",
        "https://1.0.0.127.in-addr.arpa/",
        // an address inside a name (wildcard DNS)
        "https://127.0.0.1.nip.io/",
        "https://10.0.0.1.sslip.io/",
        "https://a-10-0-0-1.sslip.io/",
        "https://169-254-169-254.example.com/",
        // URL shapes
        "http://news.example.com/",
        "https://news.example.com:8443/",
        "https://user@news.example.com/",
        "https://user:pw@news.example.com/",
        "https://news.example.com@127.0.0.1/",
        "https://127.0.0.1#@news.example.com/",
        "ftp://news.example.com/",
    ] {
        let Ok(url) = Url::parse(s) else { continue };
        assert_eq!(check_target(&url), Err(Refusal::Name), "{s}");
    }
    for s in [
        "https://news.example.com/",
        "https://NEWS.Example.COM./a?b#c",
        "https://xn--bcher-kva.example/",
        "https://sub.example.co.uk:443/",
        "https://a.example.invalid/",
        // numbers inside a name are fine as long as they are not four in a row
        "https://cdn-1-2.example.com/",
        "https://v4.example.com/",
        "https://1password.example.com/",
    ] {
        assert!(url_ok(s).is_ok(), "{s}");
    }
    assert_eq!(
        url_ok("https://NEWS.Example.COM./a").unwrap(),
        "news.example.com"
    );
}

#[test]
fn the_host_check_is_total_and_names_the_reason() {
    for (host, why) in [
        ("", HostError::Empty),
        (".", HostError::Empty),
        ("[::1]", HostError::Literal),
        ("::1", HostError::Literal),
        ("fe80::1%eth0", HostError::Literal),
        ("127.0.0.1", HostError::Literal),
        ("0x7f.1", HostError::Literal),
        ("1.2.3.4.5", HostError::Literal),
        ("2130706433", HostError::Literal),
        ("example.123", HostError::Literal),
        ("example.0xff", HostError::Literal),
        ("localhost", HostError::Local),
        ("a.localhost", HostError::Local),
        ("printer.local", HostError::Local),
        ("single", HostError::Local),
        ("x.internal.", HostError::Local),
        ("a..b.example", HostError::Syntax),
        (".example.com", HostError::Syntax),
        ("-a.example.com", HostError::Syntax),
        ("a b.example.com", HostError::Syntax),
        ("a/b.example.com", HostError::Syntax),
        ("ä.example.com", HostError::Syntax),
        ("a\0.example.com", HostError::Syntax),
        ("10.0.0.1.nip.io", HostError::Embedded),
    ] {
        assert_eq!(check_host(host), Err(why), "{host:?}");
    }
    assert_eq!(
        check_host(&format!("{}.example.com", "a".repeat(64))),
        Err(HostError::Syntax)
    );
    assert_eq!(check_host(&"a.".repeat(130)), Err(HostError::Syntax));
}

#[test]
fn the_deny_list_has_the_meaning_of_the_server_lists() {
    let list: Vec<String> = vec!["*.corp.example".into(), "Tracker.Example.com".into()];
    for host in [
        "a.corp.example",
        "a.b.CORP.example",
        "tracker.example.com",
        "tracker.example.com.",
    ] {
        assert!(denied(&list, host), "{host}");
    }
    for host in [
        "corp.example",
        "evilcorp.example",
        "a.corp.example.evil.invalid",
        "x.tracker.example.com",
    ] {
        assert!(!denied(&list, host), "{host}");
    }
    assert!(!denied(&[], "a.example.com"));
}

#[test]
fn the_status_of_each_path_follows_the_setting() {
    let proxy = NetConf {
        proxy: ProxyMode::Manual {
            url: "http://p.example.invalid:3128".into(),
            no_proxy: String::new(),
            auth: false,
        },
        ..NetConf::default()
    };
    let of = |net: NetConf| Egress::new(net, None, Vec::new()).statuses();
    let key = |s: [(&str, PathStatus); 8], id: &str| s.iter().find(|(i, _)| *i == id).unwrap().1;
    let s = of(proxy);
    for id in [
        "plugins",
        "previews",
        "models",
        "keys",
        "crashreports",
        "updates",
    ] {
        assert_eq!(key(s, id), PathStatus::Proxy, "{id}");
    }
    // Telegram's library gets the proxy only once the backend applies it.
    assert_eq!(
        key(s, "telegram"),
        if whinchat_tls::route::TELEGRAM_APPLIES_PROXY {
            PathStatus::Proxy
        } else {
            PathStatus::Direct
        }
    );
    let demanded = of(NetConf {
        proxy: ProxyMode::Direct,
        require_proxy: true,
        ..NetConf::default()
    });
    assert_eq!(key(demanded, "telegram"), PathStatus::Refused);
    for id in ["plugins", "keys", "crashreports", "updates"] {
        assert_eq!(key(demanded, id), PathStatus::Refused, "{id}");
    }
    // The summary goes to a server on this machine or the local network, never to a proxy.
    assert_eq!(key(s, "summary"), PathStatus::Local);
    let s = of(NetConf {
        proxy: ProxyMode::Direct,
        ..NetConf::default()
    });
    assert_eq!(key(s, "plugins"), PathStatus::Direct);
    let s = of(NetConf {
        proxy: ProxyMode::Blocked,
        ..NetConf::default()
    });
    assert_eq!(key(s, "plugins"), PathStatus::Refused);
}

#[tokio::test]
async fn a_connect_to_an_address_or_an_internal_name_is_never_sent_to_the_proxy() {
    let server = ok_server();
    let proxy = MockProxy::start(ProxyBehaviour::Tunnel, target(&server));
    let p = through(&proxy, &server, |c| c);
    for url in [
        "https://127.0.0.1/",
        "https://[::1]/",
        "https://localhost/",
        "https://0x7f.1/",
        "https://2130706433/",
        "https://10.0.0.1.nip.io/",
        "https://intranet/",
        "https://printer.local/",
    ] {
        assert!(open(&p, url, Kind::Page).await.is_err(), "{url}");
    }
    // The plugin mode has its own host list on top: a name that is not granted never goes out.
    assert_eq!(get(&p, "https://127.0.0.1/", 100).await, Err(Fail::Url));
    assert!(proxy.requests().is_empty(), "{:?}", proxy.requests());
}

/// The connector alone, without the pre-checks of the callers: it refuses on its own.
#[tokio::test]
async fn the_connector_refuses_by_itself() {
    let server = ok_server();
    let proxy = MockProxy::start(ProxyBehaviour::Tunnel, target(&server));
    let egress = Egress::new(
        manual(&proxy, "", false),
        None,
        vec!["*.denied.example".into()],
    );
    let resolver = Fake::new(&[]);
    let dial = |ip: IpAddr| ip;
    for (url, want) in [
        ("https://127.0.0.1/", Refusal::Name),
        ("https://[::ffff:7f00:1]/", Refusal::Name),
        ("https://localhost/", Refusal::Name),
        ("https://wiki.corp/", Refusal::Name),
        ("https://10.0.0.1.nip.io/", Refusal::Name),
        ("http://news.example.com/", Refusal::Name),
        ("https://u:p@news.example.com/", Refusal::Name),
        ("https://news.example.com:8443/", Refusal::Name),
        ("https://a.denied.example/", Refusal::Denied),
    ] {
        let url = Url::parse(url).unwrap();
        let got = egress
            .connect(reqwest::Client::builder(), &url, &*resolver, &dial)
            .await;
        assert_eq!(got.err(), Some(want), "{url}");
    }
    assert!(proxy.requests().is_empty());
}

/// The invariants of the fuzz target `proxy_route`, over a deterministic spread of hostile text.
#[test]
fn what_passes_the_host_check_is_a_plain_name_whatever_the_input() {
    let alphabet: Vec<char> = "0123456789abcxfl.-:[]%@/ \\_é".chars().collect();
    let words = [
        "localhost",
        "local",
        "internal",
        "0x",
        "nip.io",
        "example",
        "com",
        "127",
        ".",
    ];
    let mut x: u32 = 0x00c0_ffee;
    let mut next = || {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (x >> 8) as usize
    };
    let mut passed = 0;
    for _ in 0..200_000 {
        let mut s = String::new();
        for _ in 0..(next() % 12) {
            if next() % 4 == 0 {
                s.push_str(words[next() % words.len()]);
            } else {
                s.push(alphabet[next() % alphabet.len()]);
            }
        }
        let Ok(name) = check_host(&s) else { continue };
        passed += 1;
        assert!(name.parse::<IpAddr>().is_err(), "{s:?}");
        let labels: Vec<&str> = name.split('.').collect();
        assert!(
            labels.len() >= 2 && labels.iter().all(|l| !l.is_empty()),
            "{s:?}"
        );
        let last = labels[labels.len() - 1];
        assert!(
            !last.bytes().all(|b| b.is_ascii_digit())
                && !last
                    .strip_prefix("0x")
                    .is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit())),
            "{s:?}"
        );
        assert_eq!(check_host(&name).as_deref(), Ok(name.as_str()), "{s:?}");
        if let Ok(u) = Url::parse(&format!("https://{name}/")) {
            assert!(matches!(u.host(), Some(url::Host::Domain(_))), "{s:?}");
        }
    }
    assert!(passed > 100, "the generator never made a name: {passed}");
}

#[tokio::test]
async fn a_direct_connection_checks_scheme_port_and_login_too() {
    // The callers check their URLs, but the one function every path goes through must not
    // depend on it: the same shape rules as through a proxy.
    let fake = Fake::new(&[(A, &[&[PUB]])]);
    for s in [
        "http://a.example.invalid/",
        "https://a.example.invalid:8443/",
        "https://user@a.example.invalid/",
        "ftp://a.example.invalid/",
    ] {
        let url = Url::parse(s).unwrap();
        let got = direct()
            .connect(reqwest::Client::builder(), &url, &*fake, &|ip| ip)
            .await
            .map(|(_, via)| via);
        assert_eq!(got, Err(Refusal::Name), "{s}");
    }
    assert_eq!(fake.lookups(A), 0, "refused before any lookup");
    let url = Url::parse("https://a.example.invalid:443/x").unwrap();
    assert!(
        direct()
            .connect(reqwest::Client::builder(), &url, &*fake, &|ip| ip)
            .await
            .is_ok()
    );
}

#[test]
fn names_that_only_exist_inside_a_network_are_refused_for_a_proxy() {
    for host in [
        "db.default.svc",
        "kube.cluster.local",
        "box.test",
        "x.intra",
        "dc.domain",
        "nas.localnet",
    ] {
        assert_eq!(check_host(host), Err(HostError::Local), "{host}");
    }
}
