//! The provider against a local TLS server (127.0.0.1, any free port). The names the
//! plugin uses (`*.example.invalid`) do not exist: the fake resolver answers "public"
//! addresses and the test-only `dial` map sends the pinned connection to the local server.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use whinchat_tls::test_server::{Authority, Offer, rustls, server_config, server_config_for};

use crate::provider::Knobs;
use crate::*;

const A: &str = "a.example.invalid";
const B: &str = "b.example.invalid";
const PUB: &str = "93.184.216.34";
const PUB2: &str = "1.1.1.1";

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Answers from a script per name; the last answer repeats. Counts the lookups.
#[derive(Default)]
struct Fake {
    script: Mutex<HashMap<String, VecDeque<Vec<IpAddr>>>>,
    asked: Mutex<Vec<String>>,
}

impl Fake {
    fn new(entries: &[(&str, &[&[&str]])]) -> Arc<Self> {
        let f = Fake::default();
        for (name, answers) in entries {
            lock(&f.script).insert(
                (*name).into(),
                answers
                    .iter()
                    .map(|a| a.iter().map(|s| ip(s)).collect())
                    .collect(),
            );
        }
        Arc::new(f)
    }

    fn lookups(&self, name: &str) -> usize {
        lock(&self.asked).iter().filter(|n| *n == name).count()
    }
}

impl Resolve for Fake {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = std::io::Result<Vec<IpAddr>>> + Send + 'a>,
    > {
        lock(&self.asked).push(host.to_string());
        let answer = {
            let mut s = lock(&self.script);
            match s.get_mut(host) {
                Some(q) if q.len() > 1 => q.pop_front(),
                Some(q) => q.front().cloned(),
                None => None,
            }
        };
        Box::pin(
            async move { answer.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound)) },
        )
    }
}

/// What the server saw of one request.
#[derive(Clone, Debug)]
struct Seen {
    sni: Option<String>,
    head: String,
}

impl Seen {
    fn path(&self) -> &str {
        self.head.split(' ').nth(1).unwrap_or("")
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then_some(v.trim())
        })
    }
}

struct Server {
    port: u16,
    ca: Arc<Authority>,
    seen: Arc<Mutex<Vec<Seen>>>,
    connections: Arc<AtomicUsize>,
}

fn respond(status: &str, extra: &str, body: &[u8]) -> Vec<u8> {
    let mut v = format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n",
        body.len()
    )
    .into_bytes();
    v.extend_from_slice(body);
    v
}

fn serve(
    config: impl FnOnce(&Arc<Authority>) -> Arc<rustls::ServerConfig>,
    handler: impl Fn(&Seen) -> Vec<u8> + Send + Sync + 'static,
) -> Server {
    let ca = Authority::new();
    let config = config(&ca);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let connections = Arc::new(AtomicUsize::new(0));
    let handler = Arc::new(handler);
    let (s2, c2) = (seen.clone(), connections.clone());
    std::thread::spawn(move || {
        while let Ok((tcp, _)) = listener.accept() {
            c2.fetch_add(1, Ordering::SeqCst);
            let (config, seen, handler) = (config.clone(), s2.clone(), handler.clone());
            std::thread::spawn(move || {
                let Ok(conn) = rustls::ServerConnection::new(config) else {
                    return;
                };
                let mut s = rustls::StreamOwned::new(conn, tcp);
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if !s.read(&mut b).is_ok_and(|n| n == 1) {
                        return;
                    }
                    head.push(b[0]);
                }
                let one = Seen {
                    sni: s.conn.server_name().map(str::to_string),
                    head: String::from_utf8_lossy(&head).into_owned(),
                };
                lock(&seen).push(one.clone());
                let _ = s.write_all(&handler(&one));
                let _ = s.flush();
                s.conn.send_close_notify();
                let _ = s.flush();
            });
        }
    });
    Server {
        port,
        ca,
        seen,
        connections,
    }
}

fn plain(handler: impl Fn(&Seen) -> Vec<u8> + Send + Sync + 'static) -> Server {
    serve(|ca| server_config(ca, Offer::Everything), handler)
}

impl PluginHttp {
    /// A provider whose pinned connections go to `server`; the public test addresses map to
    /// 127.0.0.1. Test builds only.
    fn for_tests(resolver: Arc<dyn Resolve>, limits: Limits, server: &Server) -> Self {
        let mut p = Self::with(resolver, limits).with_egress(direct());
        p.total = Duration::from_secs(5);
        p.knobs = Some(Knobs {
            port: server.port,
            ca_der: server.ca.ca_der(),
            dial: [PUB, PUB2]
                .iter()
                .map(|a| (ip(a), ip("127.0.0.1")))
                .collect(),
        });
        p
    }
}

/// Direct connections whatever the environment of the machine says.
fn direct() -> Egress {
    Egress::new(
        whinchat_tls::netconf::NetConf {
            proxy: whinchat_tls::netconf::ProxyMode::Direct,
            ..Default::default()
        },
        None,
        Vec::new(),
    )
}

fn hosts() -> Vec<String> {
    vec![A.into(), B.into()]
}

async fn get(p: &PluginHttp, url: &str, max: usize) -> Result<Vec<u8>, Fail> {
    let hosts = hosts();
    p.get(Request {
        plugin: "gifs",
        hosts: &hosts,
        url: url.as_bytes(),
        max_bytes: max,
    })
    .await
}

fn provider(fake: &Arc<Fake>, server: &Server) -> PluginHttp {
    PluginHttp::for_tests(fake.clone(), Limits::default(), server)
}

fn public_fake() -> Arc<Fake> {
    Fake::new(&[(A, &[&[PUB]]), (B, &[&[PUB2]])])
}

// ---- the whole path, with the pin ----

#[tokio::test]
async fn a_request_goes_to_the_checked_address_with_the_original_name() {
    let server = plain(|_| respond("200 OK", "", b"hello"));
    let fake = public_fake();
    let p = provider(&fake, &server);
    let log: Arc<Mutex<Vec<Contact>>> = Arc::default();
    let l = log.clone();
    p.set_log(Arc::new(move |c| lock(&l).push(c)));
    assert_eq!(
        get(&p, "https://a.example.invalid/v1/search?q=cat", 100).await,
        Ok(b"hello".to_vec())
    );
    let seen = lock(&server.seen).clone();
    assert_eq!(seen.len(), 1);
    // The name is the SNI (and the certificate was verified for it: the test server signs
    // for whatever name it is asked, and the client trusts only that authority).
    assert_eq!(seen[0].sni.as_deref(), Some(A));
    assert_eq!(seen[0].path(), "/v1/search?q=cat");
    assert!(seen[0].header("host").unwrap().starts_with(A));
    for h in ["cookie", "authorization", "referer", "proxy-authorization"] {
        assert_eq!(seen[0].header(h), None, "{h}");
    }
    assert_eq!(seen[0].header("accept-encoding"), Some("identity"));
    // One lookup (no second one that could answer something else), one log line, no URL in it.
    assert_eq!(fake.lookups(A), 1);
    let log = lock(&log).clone();
    assert_eq!(
        log,
        vec![Contact {
            plugin: "gifs".into(),
            host: A.into(),
            bytes_out: "https://a.example.invalid/v1/search?q=cat".len() as u64,
            bytes_in: 5,
        }]
    );
}

#[tokio::test]
async fn a_certificate_for_another_name_is_refused() {
    let server = serve(
        |ca| server_config_for(ca, &["other.example.invalid"]),
        |_| respond("200 OK", "", b"x"),
    );
    let p = provider(&public_fake(), &server);
    assert_eq!(
        get(&p, "https://a.example.invalid/", 100).await,
        Err(Fail::Failed)
    );
    assert!(lock(&server.seen).is_empty());
}

#[tokio::test]
async fn a_server_that_the_trust_store_does_not_know_is_refused() {
    // The same server, but a client that trusts only the system store (no test authority):
    // there is no switch that turns the check off.
    let server = plain(|_| respond("200 OK", "", b"x"));
    let mut p = provider(&public_fake(), &server);
    p.knobs.as_mut().unwrap().ca_der = Authority::new().ca_der();
    assert_eq!(
        get(&p, "https://a.example.invalid/", 100).await,
        Err(Fail::Failed)
    );
    assert!(lock(&server.seen).is_empty());
}

// ---- addresses ----

#[tokio::test]
async fn private_loopback_and_mixed_answers_are_refused_before_any_connection() {
    let server = plain(|_| respond("200 OK", "", b"x"));
    let bad: &[&[&str]] = &[
        &["127.0.0.1"],
        &["10.1.2.3"],
        &["192.168.0.10"],
        &["172.16.5.5"],
        &["169.254.169.254"],
        &["100.64.1.1"],
        &["0.0.0.0"],
        &["224.0.0.251"],
        &["::1"],
        &["fe80::1"],
        &["fd00::1"],
        &["::ffff:127.0.0.1"],
        &["::ffff:10.0.0.1"],
        &["64:ff9b::7f00:1"],
        &["2002:7f00:1::1"],
        &["2001:0:4136:e378:8000:63bf:3fff:fdd2"],
        // A public and a blocked address: the whole answer is refused, in either order.
        &[PUB, "10.0.0.1"],
        &["10.0.0.1", PUB],
        &[PUB, "::1"],
    ];
    for answer in bad {
        let fake = Fake::new(&[(A, &[answer])]);
        let p = provider(&fake, &server);
        assert_eq!(
            get(&p, "https://a.example.invalid/", 100).await,
            Err(Fail::Blocked),
            "{answer:?}"
        );
    }
    assert_eq!(server.connections.load(Ordering::SeqCst), 0);
    // Empty answer and a failing lookup are plain failures.
    let fake = Fake::new(&[(A, &[&[]])]);
    assert_eq!(
        get(&provider(&fake, &server), "https://a.example.invalid/", 100).await,
        Err(Fail::Failed)
    );
    assert_eq!(
        get(
            &provider(&Fake::new(&[]), &server),
            "https://a.example.invalid/",
            100
        )
        .await,
        Err(Fail::Failed)
    );
}

#[tokio::test]
async fn a_name_that_changes_its_answer_is_checked_again_for_every_request() {
    // DNS rebinding: public first, private later.
    let server = plain(|_| respond("200 OK", "", b"ok"));
    let fake = Fake::new(&[(A, &[&[PUB], &["127.0.0.1"]])]);
    let p = provider(&fake, &server);
    assert_eq!(
        get(&p, "https://a.example.invalid/", 100).await,
        Ok(b"ok".to_vec())
    );
    assert_eq!(
        get(&p, "https://a.example.invalid/", 100).await,
        Err(Fail::Blocked)
    );
    assert_eq!(fake.lookups(A), 2);
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_redirect_hop_is_resolved_and_checked_again() {
    let server = plain(|s| {
        if s.sni.as_deref() == Some(A) {
            respond(
                "302 Found",
                "location: https://b.example.invalid/next\r\n",
                b"",
            )
        } else {
            respond("200 OK", "", b"from b")
        }
    });
    // b answers public the first time, private afterwards.
    let fake = Fake::new(&[(A, &[&[PUB]]), (B, &[&[PUB2], &["10.0.0.9"]])]);
    let p = provider(&fake, &server);
    assert_eq!(
        get(&p, "https://a.example.invalid/x", 100).await,
        Ok(b"from b".to_vec())
    );
    assert_eq!(
        get(&p, "https://a.example.invalid/x", 100).await,
        Err(Fail::Blocked)
    );
    assert_eq!(fake.lookups(B), 2);
    let seen = lock(&server.seen).clone();
    assert_eq!(
        seen.len(),
        3,
        "a, b, then a again; the blocked hop never connected"
    );
    assert_eq!(seen[1].sni.as_deref(), Some(B));
    assert_eq!(seen[1].path(), "/next");
}

// ---- redirects ----

#[tokio::test]
async fn redirects_leave_the_list_never_and_carry_nothing() {
    let server = plain(|s| match s.path() {
        "/rel" => respond("301 Moved", "location: /target\r\n", b""),
        "/abs" => respond(
            "307 Temporary",
            "location: https://b.example.invalid/t\r\n",
            b"",
        ),
        "/off" => respond("302 Found", "location: https://c.example.invalid/\r\n", b""),
        "/http" => respond("302 Found", "location: http://a.example.invalid/\r\n", b""),
        "/ip" => respond("302 Found", "location: https://127.0.0.1/\r\n", b""),
        "/cred" => respond(
            "302 Found",
            "location: https://u:p@a.example.invalid/\r\n",
            b"",
        ),
        "/port" => respond(
            "302 Found",
            "location: https://a.example.invalid:8443/\r\n",
            b"",
        ),
        "/two" => respond(
            "302 Found",
            "location: https://a.example.invalid/1\r\nlocation: https://a.example.invalid/2\r\n",
            b"",
        ),
        "/none" => respond("302 Found", "", b""),
        "/loop" => respond("302 Found", "location: /loop\r\n", b""),
        "/three" => respond("302 Found", "location: /two2\r\n", b""),
        "/two2" => respond("302 Found", "location: /one\r\n", b""),
        "/one" => respond("302 Found", "location: /end\r\n", b""),
        "/not-modified" => respond("304 Not Modified", "location: /end\r\n", b""),
        _ => respond("200 OK", "", b"end"),
    });
    let fake = Fake::new(&[
        (A, &[&[PUB]]),
        (B, &[&[PUB2]]),
        ("c.example.invalid", &[&[PUB]]),
    ]);
    let p = provider(&fake, &server);
    for (path, want) in [
        ("/rel", Ok(b"end".to_vec())),
        ("/abs", Ok(b"end".to_vec())),
        ("/off", Err(Fail::Url)),
        ("/http", Err(Fail::Url)),
        ("/ip", Err(Fail::Url)),
        ("/cred", Err(Fail::Url)),
        ("/port", Err(Fail::Url)),
        ("/two", Err(Fail::Failed)),
        ("/none", Err(Fail::Failed)),
        ("/loop", Err(Fail::Failed)),
        ("/not-modified", Err(Fail::Failed)),
        // Three redirects are followed ("/three" -> /two2 -> /one -> /end), four are not.
        ("/three", Ok(b"end".to_vec())),
    ] {
        assert_eq!(
            get(&p, &format!("https://a.example.invalid{path}"), 100).await,
            want,
            "{path}"
        );
    }
    assert_eq!(
        fake.lookups("c.example.invalid"),
        0,
        "a host off the list is never resolved"
    );
    for s in lock(&server.seen).iter() {
        for h in ["cookie", "authorization", "referer"] {
            assert_eq!(s.header(h), None, "{h} on {}", s.path());
        }
    }
    // The loop made 1 + 3 requests, then stopped.
    let loops = lock(&server.seen)
        .iter()
        .filter(|s| s.path() == "/loop")
        .count();
    assert_eq!(loops, 4);
}

// ---- the answer ----

#[tokio::test]
async fn size_headers_status_and_encoding_limits() {
    let server = plain(|s| match s.path() {
        "/exact" => respond("200 OK", "", &[b'x'; 1000]),
        "/big" => respond("200 OK", "", &[b'x'; 1001]),
        // No length: the body ends with the connection; far more than the cap.
        "/stream" => {
            let mut v = b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n".to_vec();
            v.extend(std::iter::repeat_n(b'x', 3 * 1024 * 1024));
            v
        }
        "/chunked" => {
            let mut v =
                b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n"
                    .to_vec();
            for _ in 0..40 {
                v.extend_from_slice(b"64\r\n");
                v.extend_from_slice(&[b'y'; 100]);
                v.extend_from_slice(b"\r\n");
            }
            v.extend_from_slice(b"0\r\n\r\n");
            v
        }
        "/headers" => respond(
            "200 OK",
            &format!("x-pad: {}\r\n", "h".repeat(20 * 1024)),
            b"x",
        ),
        "/many" => respond(
            "200 OK",
            &(0..100)
                .map(|i| format!("x-{i}: v\r\n"))
                .collect::<String>(),
            b"x",
        ),
        "/gzip" => respond("200 OK", "content-encoding: gzip\r\n", b"\x1f\x8b\x08\x00"),
        "/br" => respond("200 OK", "content-encoding: br\r\n", b"x"),
        "/identity" => respond("200 OK", "content-encoding: identity\r\n", b"plain"),
        "/404" => respond("404 Not Found", "", b"no"),
        "/500" => respond("500 Oops", "", b"no"),
        "/204" => respond("204 No Content", "", b""),
        _ => respond("200 OK", "", b"x"),
    });
    let p = provider(&public_fake(), &server);
    let url = |path: &str| format!("https://a.example.invalid{path}");
    assert_eq!(
        get(&p, &url("/exact"), 1000).await.map(|b| b.len()),
        Ok(1000)
    );
    assert_eq!(get(&p, &url("/big"), 1000).await, Err(Fail::TooLarge));
    assert_eq!(get(&p, &url("/stream"), 1000).await, Err(Fail::TooLarge));
    assert_eq!(get(&p, &url("/chunked"), 1000).await, Err(Fail::TooLarge));
    assert_eq!(
        get(&p, &url("/chunked"), 4000).await.map(|b| b.len()),
        Ok(4000)
    );
    assert_eq!(get(&p, &url("/headers"), 1000).await, Err(Fail::Failed));
    assert_eq!(get(&p, &url("/many"), 1000).await, Err(Fail::Failed));
    assert_eq!(get(&p, &url("/gzip"), 1000).await, Err(Fail::Failed));
    assert_eq!(get(&p, &url("/br"), 1000).await, Err(Fail::Failed));
    assert_eq!(
        get(&p, &url("/identity"), 1000).await,
        Ok(b"plain".to_vec())
    );
    for path in ["/404", "/500", "/204"] {
        assert_eq!(get(&p, &url(path), 1000).await, Err(Fail::Failed), "{path}");
    }
    // The caller's `max_bytes` is capped at MAX_BODY.
    let big = plain(|_| respond("200 OK", "", &vec![b'z'; MAX_BODY + 1]));
    let p = provider(&public_fake(), &big);
    assert_eq!(get(&p, &url("/"), usize::MAX).await, Err(Fail::TooLarge));
}

#[tokio::test]
async fn a_server_that_stalls_runs_into_the_time_limit() {
    let server = plain(|_| {
        std::thread::sleep(Duration::from_secs(3));
        respond("200 OK", "", b"late")
    });
    let mut p = provider(&public_fake(), &server);
    p.total = Duration::from_millis(400);
    let started = std::time::Instant::now();
    assert_eq!(
        get(&p, "https://a.example.invalid/", 100).await,
        Err(Fail::Failed)
    );
    assert!(started.elapsed() < Duration::from_secs(2));
}

// ---- the URL rules and the limits ----

#[tokio::test]
async fn urls_outside_the_rules_never_reach_the_resolver() {
    let server = plain(|_| respond("200 OK", "", b"x"));
    let fake = public_fake();
    let p = provider(&fake, &server);
    for bad in [
        "http://a.example.invalid/",
        "https://c.example.invalid/",
        "https://a.example.invalid:8443/",
        "https://u@a.example.invalid/",
        "https://127.0.0.1/",
        "https://[::1]/",
        "https://a.example.invalid.evil.invalid/",
        "ftp://a.example.invalid/",
        "",
    ] {
        assert_eq!(get(&p, bad, 100).await, Err(Fail::Url), "{bad:?}");
    }
    assert!(lock(&fake.asked).is_empty());
    // The spelling of the name does not matter: one trailing dot and capitals are the host.
    assert_eq!(
        get(&p, "https://A.Example.Invalid./", 100).await,
        Ok(b"x".to_vec())
    );
    assert_eq!(fake.lookups(A), 1);
}

#[tokio::test]
async fn the_rate_limit_applies_per_plugin() {
    let server = plain(|_| respond("200 OK", "", b"x"));
    let limits = Limits {
        per_window: 2,
        ..Limits::default()
    };
    let p = PluginHttp::for_tests(public_fake(), limits, &server);
    let hosts = hosts();
    let ask = |plugin: &'static str| {
        p.get(Request {
            plugin,
            hosts: &hosts,
            url: b"https://a.example.invalid/",
            max_bytes: 100,
        })
    };
    assert!(ask("one").await.is_ok());
    assert!(ask("one").await.is_ok());
    assert_eq!(ask("one").await, Err(Fail::Limit));
    assert!(
        ask("two").await.is_ok(),
        "another plugin has its own budget"
    );
    assert_eq!(server.connections.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn requests_under_way_are_capped() {
    let server = plain(|_| {
        std::thread::sleep(Duration::from_millis(600));
        respond("200 OK", "", b"x")
    });
    let limits = Limits {
        per_plugin_in_flight: 1,
        ..Limits::default()
    };
    let p = Arc::new(PluginHttp::for_tests(public_fake(), limits, &server));
    let first = {
        let p = p.clone();
        tokio::spawn(async move { get(&p, "https://a.example.invalid/", 100).await })
    };
    // Wait until the first request is under way, then ask again.
    for _ in 0..500 {
        if server.connections.load(Ordering::SeqCst) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        get(&p, "https://a.example.invalid/", 100).await,
        Err(Fail::Limit)
    );
    assert_eq!(first.await.unwrap(), Ok(b"x".to_vec()));
    // The slot is free again.
    assert!(get(&p, "https://a.example.invalid/", 100).await.is_ok());
}

// ---- the test switch does not exist in a normal build ----

#[test]
fn a_normal_provider_has_no_test_hooks() {
    // `PluginHttp::new` is what the application calls; `knobs` and `for_tests` are `cfg(test)`
    // (see the doctest in lib.rs, which compiles the crate the way a release build does and
    // must fail to find `for_tests`).
    let p = PluginHttp::new();
    assert!(p.knobs.is_none());
    assert_eq!(p.total, Duration::from_secs(10));
}

// ---- the open mode (link previews) ----

const NEWS: &str = "news.example.com";
const CDN: &str = "cdn.example.org";

fn open_fake() -> Arc<Fake> {
    Fake::new(&[(NEWS, &[&[PUB]]), (CDN, &[&[PUB2]])])
}

async fn open(p: &PluginHttp, url: &str, kind: Kind) -> Result<Fetched, Fail> {
    p.get_open("link-preview", url.as_bytes(), kind).await
}

#[tokio::test]
async fn open_mode_follows_any_public_host_and_checks_every_hop() {
    let server = plain(|s| match (s.sni.as_deref(), s.path()) {
        (Some(NEWS), "/go") => respond(
            "302 Found",
            "location: https://cdn.example.org/landing\r\n",
            b"",
        ),
        (Some(NEWS), "/private") => respond("302 Found", "location: https://127.0.0.1/\r\n", b""),
        (Some(NEWS), "/downgrade") => {
            respond("302 Found", "location: http://cdn.example.org/\r\n", b"")
        }
        (Some(NEWS), "/hop-to-private-name") => respond(
            "302 Found",
            "location: https://internal.example.net/\r\n",
            b"",
        ),
        _ => respond(
            "200 OK",
            "content-type: text/html; charset=utf-8\r\n",
            b"<title>x</title>",
        ),
    });
    let fake = Fake::new(&[
        (NEWS, &[&[PUB]]),
        (CDN, &[&[PUB2]]),
        ("internal.example.net", &[&["10.1.2.3"]]),
    ]);
    let p = provider(&fake, &server);
    let log: Arc<Mutex<Vec<Contact>>> = Arc::default();
    let l = log.clone();
    p.set_log(Arc::new(move |c| lock(&l).push(c)));

    let ok = open(&p, "https://news.example.com/go", Kind::Page)
        .await
        .unwrap();
    assert_eq!(ok.body, b"<title>x</title>");
    assert_eq!(ok.host, CDN, "the host of the last hop");
    assert_eq!(ok.url, "https://cdn.example.org/landing");
    assert_eq!(
        open(&p, "https://news.example.com/private", Kind::Page).await,
        Err(Fail::Url)
    );
    assert_eq!(
        open(&p, "https://news.example.com/downgrade", Kind::Page).await,
        Err(Fail::Url)
    );
    // The redirect target resolves to a private address: refused before connecting.
    assert_eq!(
        open(
            &p,
            "https://news.example.com/hop-to-private-name",
            Kind::Page
        )
        .await,
        Err(Fail::Blocked)
    );
    // One log line per hop that connected, host only.
    let hosts: Vec<String> = lock(&log).iter().map(|c| c.host.clone()).collect();
    assert_eq!(hosts[..2], [NEWS.to_string(), CDN.to_string()]);
    assert!(lock(&log).iter().all(|c| c.plugin == "link-preview"));
    // No cookie, no credential, no referrer, no language; a generic agent without a version.
    for s in lock(&server.seen).iter() {
        for h in ["cookie", "authorization", "referer", "accept-language"] {
            assert_eq!(s.header(h), None, "{h}");
        }
        assert_eq!(s.header("accept-encoding"), Some("identity"));
        let ua = s.header("user-agent").unwrap();
        assert!(!ua.to_ascii_lowercase().contains("whinchat"));
        assert!(!ua.contains("/1."));
    }
}

#[tokio::test]
async fn open_mode_blocks_private_names_and_rebinding() {
    let server = plain(|_| respond("200 OK", "content-type: text/html\r\n", b"ok"));
    // Public first, private on the second request of the same name (DNS rebinding).
    let fake = Fake::new(&[
        (NEWS, &[&[PUB], &["127.0.0.1"]]),
        (CDN, &[&[PUB, "10.0.0.1"]]),
    ]);
    let p = provider(&fake, &server);
    assert!(
        open(&p, "https://news.example.com/", Kind::Page)
            .await
            .is_ok()
    );
    assert_eq!(
        open(&p, "https://news.example.com/", Kind::Page).await,
        Err(Fail::Blocked)
    );
    assert_eq!(
        open(&p, "https://cdn.example.org/", Kind::Page).await,
        Err(Fail::Blocked),
        "a mixed answer is refused whole"
    );
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
    // URLs that break the rules never reach the resolver.
    let before = fake.lookups(NEWS);
    for bad in [
        "http://news.example.com/",
        "https://news.example.com:8443/",
        "https://127.0.0.1/",
        "https://localhost/",
        "javascript:alert(1)",
        "data:text/html,x",
    ] {
        assert_eq!(open(&p, bad, Kind::Page).await, Err(Fail::Url), "{bad}");
    }
    assert_eq!(fake.lookups(NEWS), before);
}

#[tokio::test]
async fn open_mode_cuts_pages_refuses_big_pictures_and_checks_the_type() {
    let page = vec![b'a'; MAX_PAGE_BYTES * 2];
    let big = vec![0u8; MAX_PICTURE_BYTES + 1];
    let server = plain(move |s| match s.path() {
        "/page" => respond("200 OK", "content-type: text/html\r\n", &page),
        "/text" => respond("200 OK", "content-type: text/plain\r\n", b"x"),
        "/notype" => respond("200 OK", "", b"x"),
        "/png" => respond("200 OK", "content-type: image/png\r\n", b"\x89PNG"),
        "/bigpng" => respond("200 OK", "content-type: image/png\r\n", &big),
        "/pagepic" => respond("200 OK", "content-type: text/html\r\n", b"x"),
        "/gz" => respond(
            "200 OK",
            "content-type: text/html\r\ncontent-encoding: gzip\r\n",
            b"x",
        ),
        "/404" => respond("404 Not Found", "content-type: text/html\r\n", b"x"),
        _ => respond("200 OK", "content-type: text/html\r\n", b"x"),
    });
    let p = provider(&open_fake(), &server);
    let cut = open(&p, "https://news.example.com/page", Kind::Page)
        .await
        .unwrap();
    assert_eq!(cut.body.len(), MAX_PAGE_BYTES, "a page is cut, not refused");
    assert_eq!(
        open(&p, "https://news.example.com/text", Kind::Page).await,
        Err(Fail::Failed)
    );
    assert_eq!(
        open(&p, "https://news.example.com/notype", Kind::Page).await,
        Err(Fail::Failed)
    );
    assert_eq!(
        open(&p, "https://news.example.com/png", Kind::Picture)
            .await
            .unwrap()
            .body,
        b"\x89PNG"
    );
    assert_eq!(
        open(&p, "https://news.example.com/bigpng", Kind::Picture).await,
        Err(Fail::TooLarge)
    );
    assert_eq!(
        open(&p, "https://news.example.com/pagepic", Kind::Picture).await,
        Err(Fail::Failed),
        "a page is no picture"
    );
    assert_eq!(
        open(&p, "https://news.example.com/gz", Kind::Page).await,
        Err(Fail::Failed)
    );
    assert_eq!(
        open(&p, "https://news.example.com/404", Kind::Page).await,
        Err(Fail::Failed)
    );
}

#[path = "proxy_tests.rs"]
mod proxy;
