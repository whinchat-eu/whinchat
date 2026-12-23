// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A fault-injecting HTTP proxy for the backends' tests (feature `test-server`, never in a
//! release). It sits between a backend and its local mock server (or a local container) and
//! passes every request on, except those it was told to break: an error status (with or without
//! `Retry-After`), a broken body, a slow or a missing answer, a dropped connection, a refused
//! connection (the server is gone, then back on the same port: a restart) and a bad
//! certificate. The fault table every backend runs is `docs/backend-contract.md`, "Faults".
//!
//! One request per connection: the proxy answers with `Connection: close`, so that every request
//! of the backend passes the fault table. shortcut: no WebSocket (an upgrade is passed on as a
//! plain request and the connection then ends); the WebSocket faults stay with the backends' own
//! mocks.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rustls::ServerConfig;

use crate::test_server::{Authority, Offer, server_config, server_config_for};

/// What the proxy does with a request it was told to break.
#[derive(Debug, Clone)]
pub enum Fault {
    /// This status with these headers and this body, without asking the server.
    Status {
        code: u16,
        headers: Vec<(String, String)>,
        body: String,
    },
    /// `200` with this body (broken JSON, say), without asking the server.
    Body(String),
    /// Passes the request on after this pause (a slow server).
    Slow(Duration),
    /// Reads the request and never answers (a server that hangs, a connection lost in standby):
    /// the connection stays open until the proxy is dropped or the faults are cleared.
    Hang,
    /// Closes the connection without an answer.
    Drop,
    /// (HTTPS only) a certificate of an authority the backend does not trust.
    TlsUntrusted,
    /// (HTTPS only) a certificate of the trusted authority for another name.
    TlsWrongName,
}

impl Fault {
    /// A status with an empty JSON body.
    #[must_use]
    pub fn status(code: u16) -> Self {
        Self::Status {
            code,
            headers: Vec::new(),
            body: "{}".into(),
        }
    }

    /// A status with a `Retry-After` header.
    #[must_use]
    pub fn status_retry_after(code: u16, retry_after: &str) -> Self {
        Self::Status {
            code,
            headers: vec![("Retry-After".into(), retry_after.into())],
            body: "{}".into(),
        }
    }

    fn tls(&self) -> bool {
        matches!(self, Self::TlsUntrusted | Self::TlsWrongName)
    }
}

struct Rule {
    /// A part of the request line (`"POST /chat"`, `"/rooms"`); `""` for every request.
    pattern: String,
    fault: Fault,
    /// How many more requests it breaks; `usize::MAX` for all.
    left: usize,
}

#[derive(Default)]
struct Shared {
    rules: Vec<Rule>,
    /// The request lines seen (`"GET /path HTTP/1.1"`), also those that were broken.
    seen: Vec<String>,
    /// Bumped by `clear`: hanging requests end.
    generation: u64,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The proxy. Dropping it ends every connection it holds.
pub struct FaultProxy {
    port: u16,
    https: bool,
    root_der: Vec<u8>,
    root_pem: String,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    up: Arc<AtomicBool>,
    upstream: Upstream,
    tls: Option<Arc<Tls>>,
}

/// Where the proxy passes requests on: plain HTTP, or HTTPS trusting one authority.
#[derive(Clone)]
struct Upstream {
    addr: SocketAddr,
    tls: Option<Arc<rustls::ClientConfig>>,
}

trait Duplex: Read + Write + Send {}
impl<T: Read + Write + Send> Duplex for T {}

impl Upstream {
    fn connect(&self) -> Option<Box<dyn Duplex>> {
        let tcp = TcpStream::connect(self.addr).ok()?;
        let Some(config) = &self.tls else {
            return Some(Box::new(tcp));
        };
        let name = rustls::pki_types::ServerName::try_from("localhost").ok()?;
        let conn = rustls::ClientConnection::new(config.clone(), name).ok()?;
        Some(Box::new(rustls::StreamOwned::new(conn, tcp)))
    }
}

struct Tls {
    good: Arc<ServerConfig>,
    untrusted: Arc<ServerConfig>,
    wrong_name: Arc<ServerConfig>,
}

impl FaultProxy {
    /// A plain HTTP proxy to `upstream` on a free port of 127.0.0.1.
    #[must_use]
    pub fn http(upstream: SocketAddr) -> Self {
        Self::start(
            Upstream {
                addr: upstream,
                tls: None,
            },
            None,
            Vec::new(),
        )
    }

    /// An HTTPS proxy to the plain HTTP `upstream`; the backend trusts [`Self::root_der`].
    #[must_use]
    pub fn https(upstream: SocketAddr) -> Self {
        Self::https_with(Upstream {
            addr: upstream,
            tls: None,
        })
    }

    /// An HTTPS proxy to the HTTPS `upstream`, whose certificate (for `localhost`) the
    /// authority `upstream_ca_der` signed.
    #[must_use]
    pub fn https_to_https(upstream: SocketAddr, upstream_ca_der: &[u8]) -> Self {
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(rustls::pki_types::CertificateDer::from(
                upstream_ca_der.to_vec(),
            ))
            .unwrap();
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        Self::https_with(Upstream {
            addr: upstream,
            tls: Some(Arc::new(config)),
        })
    }

    fn https_with(upstream: Upstream) -> Self {
        let ca = Authority::new();
        let tls = Tls {
            good: server_config(&ca, Offer::Everything),
            untrusted: server_config(&Authority::new(), Offer::Everything),
            wrong_name: server_config_for(&ca, &["wrong.example.invalid"]),
        };
        let mut p = Self::start(upstream, Some(Arc::new(tls)), ca.ca_der());
        p.root_pem = ca.ca_pem();
        p
    }

    fn start(upstream: Upstream, tls: Option<Arc<Tls>>, root_der: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let p = Self {
            port,
            https: tls.is_some(),
            root_der,
            root_pem: String::new(),
            shared: Arc::new(Mutex::new(Shared::default())),
            stop: Arc::new(AtomicBool::new(false)),
            up: Arc::new(AtomicBool::new(true)),
            upstream,
            tls,
        };
        p.serve(listener);
        p
    }

    fn serve(&self, listener: TcpListener) {
        let (shared, stop, up, tls, upstream) = (
            self.shared.clone(),
            self.stop.clone(),
            self.up.clone(),
            self.tls.clone(),
            self.upstream.clone(),
        );
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stop.load(Ordering::SeqCst) || !up.load(Ordering::SeqCst) {
                    // Dropping the listener: further connections are refused.
                    return;
                }
                let Ok(tcp) = conn else { continue };
                let (shared, stop, tls, upstream) =
                    (shared.clone(), stop.clone(), tls.clone(), upstream.clone());
                std::thread::spawn(move || match tls {
                    None => handle(tcp, &shared, &stop, &upstream),
                    Some(tls) => {
                        let config = match take_tls_fault(&shared) {
                            Some(Fault::TlsUntrusted) => tls.untrusted.clone(),
                            Some(Fault::TlsWrongName) => tls.wrong_name.clone(),
                            _ => tls.good.clone(),
                        };
                        let Ok(conn) = rustls::ServerConnection::new(config) else {
                            return;
                        };
                        let Ok(raw) = tcp.try_clone() else { return };
                        let mut s = rustls::StreamOwned::new(conn, tcp);
                        handle(&mut s, &shared, &stop, &upstream);
                        s.conn.send_close_notify();
                        let _ = s.flush();
                        let _ = raw.shutdown(Shutdown::Both);
                    }
                });
            }
        });
    }

    /// `http://127.0.0.1:port` or `https://...`.
    #[must_use]
    pub fn url(&self) -> String {
        format!(
            "{}://127.0.0.1:{}",
            if self.https { "https" } else { "http" },
            self.port
        )
    }

    /// The port it listens on.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The certificate (DER) of the authority a backend must trust to talk to the HTTPS proxy.
    #[must_use]
    pub fn root_der(&self) -> Vec<u8> {
        self.root_der.clone()
    }

    /// The same certificate, PEM.
    #[must_use]
    pub fn root_pem(&self) -> String {
        self.root_pem.clone()
    }

    /// Breaks the next `times` requests whose request line contains `pattern` (`""`: every
    /// request) with `fault`; `usize::MAX` for all of them.
    pub fn inject(&self, pattern: &str, fault: Fault, times: usize) {
        lock(&self.shared).rules.push(Rule {
            pattern: pattern.into(),
            fault,
            left: times,
        });
    }

    /// No more faults; requests that hang end (their connections close).
    pub fn clear(&self) {
        let mut s = lock(&self.shared);
        s.rules.clear();
        s.generation += 1;
    }

    /// The request lines seen so far that contain `pattern`.
    #[must_use]
    pub fn hits(&self, pattern: &str) -> usize {
        lock(&self.shared)
            .seen
            .iter()
            .filter(|l| l.contains(pattern))
            .count()
    }

    /// Every request line seen so far.
    #[must_use]
    pub fn seen(&self) -> Vec<String> {
        lock(&self.shared).seen.clone()
    }

    /// The server is gone: the port refuses connections until [`Self::up`].
    pub fn down(&self) {
        self.up.store(false, Ordering::SeqCst);
        // Wakes the accept loop, which then drops the listener.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        self.clear();
        // Wait until the port is closed.
        for _ in 0..200 {
            if TcpStream::connect(("127.0.0.1", self.port)).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the fault proxy did not close its port");
    }

    /// Back on the same port (a restarted server).
    pub fn up(&self) {
        let listener = (0..200)
            .find_map(|_| {
                TcpListener::bind(("127.0.0.1", self.port))
                    .ok()
                    .or_else(|| {
                        std::thread::sleep(Duration::from_millis(10));
                        None
                    })
            })
            .expect("the port of the fault proxy is free again");
        self.up.store(true, Ordering::SeqCst);
        self.serve(listener);
    }
}

impl Drop for FaultProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.clear();
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// A TLS fault armed for the next connection (counted down), whatever its request.
fn take_tls_fault(shared: &Mutex<Shared>) -> Option<Fault> {
    let mut s = lock(shared);
    let rule = s.rules.iter_mut().find(|r| r.left > 0 && r.fault.tls())?;
    rule.left = rule.left.saturating_sub(1);
    Some(rule.fault.clone())
}

/// The fault for a request line, counted down; TLS faults were taken at the handshake.
fn take_fault(shared: &Mutex<Shared>, line: &str) -> Option<Fault> {
    let mut s = lock(shared);
    s.seen.push(line.to_string());
    let rule = s
        .rules
        .iter_mut()
        .find(|r| r.left > 0 && !r.fault.tls() && line.contains(&r.pattern))?;
    if rule.left != usize::MAX {
        rule.left -= 1;
    }
    Some(rule.fault.clone())
}

/// One request: its head (with `Connection: close`) and body, as bytes for the server.
struct Request {
    line: String,
    head: Vec<u8>,
    body: Vec<u8>,
}

fn read_head(r: &mut impl BufRead) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    loop {
        let mut l = String::new();
        if r.read_line(&mut l).ok()? == 0 || lines.len() > 200 {
            return None;
        }
        let l = l.trim_end_matches(['\r', '\n']).to_string();
        if l.is_empty() {
            return Some(lines);
        }
        lines.push(l);
    }
}

fn header<'a>(lines: &'a [String], name: &str) -> Option<&'a str> {
    lines.iter().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

/// A body after `lines`: by `Content-Length`, chunked (passed on as it came), or none.
fn read_body(r: &mut impl BufRead, lines: &[String], to_eof: bool) -> Option<Vec<u8>> {
    if let Some(n) = header(lines, "content-length").and_then(|v| v.parse::<usize>().ok()) {
        let mut b = vec![0; n];
        r.read_exact(&mut b).ok()?;
        return Some(b);
    }
    if header(lines, "transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        let mut out = Vec::new();
        loop {
            let mut size = String::new();
            r.read_line(&mut size).ok()?;
            out.extend_from_slice(size.as_bytes());
            let n = usize::from_str_radix(size.trim().split(';').next()?, 16).ok()?;
            let mut chunk = vec![0; n + 2];
            r.read_exact(&mut chunk).ok()?;
            out.extend_from_slice(&chunk);
            if n == 0 {
                return Some(out);
            }
        }
    }
    let mut b = Vec::new();
    if to_eof {
        r.read_to_end(&mut b).ok()?;
    }
    Some(b)
}

/// The head again, with `Connection: close` (one request per connection).
fn rebuild(lines: &[String]) -> Vec<u8> {
    let mut head = String::new();
    for (i, l) in lines.iter().enumerate() {
        let name = l.split(':').next().unwrap_or("").trim();
        if i > 0 && name.eq_ignore_ascii_case("connection") {
            continue;
        }
        head.push_str(l);
        head.push_str("\r\n");
    }
    head.push_str("Connection: close\r\n");
    head.push_str("\r\n");
    head.into_bytes()
}

fn read_request(r: &mut impl BufRead) -> Option<Request> {
    let lines = read_head(r)?;
    let body = read_body(r, &lines, false)?;
    Some(Request {
        line: lines.first()?.clone(),
        head: rebuild(&lines),
        body,
    })
}

fn handle<S: Read + Write>(
    client: S,
    shared: &Arc<Mutex<Shared>>,
    stop: &AtomicBool,
    upstream: &Upstream,
) {
    let mut client = BufReader::new(client);
    let Some(req) = read_request(&mut client) else {
        return;
    };
    let fault = take_fault(shared, &req.line);
    let answer = |client: &mut BufReader<S>,
                  code: u16,
                  headers: &[(String, String)],
                  body: &str| {
        let mut out = format!("HTTP/1.1 {code} Fault\r\n");
        for (k, v) in headers {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
        out.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ));
        let _ = client.get_mut().write_all(out.as_bytes());
        let _ = client.get_mut().flush();
    };
    match fault {
        Some(Fault::Status {
            code,
            headers,
            body,
        }) => return answer(&mut client, code, &headers, &body),
        Some(Fault::Body(body)) => return answer(&mut client, 200, &[], &body),
        Some(Fault::Drop) => return,
        Some(Fault::Hang) => {
            let generation = lock(shared).generation;
            while !stop.load(Ordering::SeqCst) && lock(shared).generation == generation {
                std::thread::sleep(Duration::from_millis(20));
            }
            return;
        }
        Some(Fault::Slow(d)) => std::thread::sleep(d),
        _ => {}
    }
    let Some(mut server) = upstream.connect() else {
        return answer(&mut client, 502, &[], "{}");
    };
    if server.write_all(&req.head).is_err() || server.write_all(&req.body).is_err() {
        return;
    }
    let mut from_server = BufReader::new(server);
    let Some(lines) = read_head(&mut from_server) else {
        return;
    };
    let Some(body) = read_body(&mut from_server, &lines, true) else {
        return;
    };
    let mut out = rebuild(&lines);
    out.extend_from_slice(&body);
    let _ = client.get_mut().write_all(&out);
    let _ = client.get_mut().flush();
}

/// What a step of the fault table does to the server.
#[derive(Debug, Clone)]
pub enum Step {
    /// Breaks the matching requests with this fault, `times` of them.
    Inject(Fault, usize),
    /// The server is gone (connections refused).
    Down,
    /// The server is gone and comes back on the same port after the first failed call.
    Restart,
}

/// What the backend must answer under a fault: the `Debug` name of one of the
/// `whinchat_protocol::ErrorKind`s listed (this crate does not know the protocol), or success
/// where `ok` says so.
#[derive(Debug, Clone)]
pub struct Expect {
    pub kinds: &'static [&'static str],
    pub ok: bool,
    /// The longest the call may take.
    pub within: Duration,
    /// The most requests the call may send (bounded retries).
    pub max_requests: usize,
}

/// One row of the fault table.
#[derive(Debug, Clone)]
pub struct Case {
    pub name: &'static str,
    pub step: Step,
    pub expect: Expect,
}

/// The fault table every HTTP backend runs (`docs/backend-contract.md`, "Faults"). `error_body`
/// gives the body of an error status (a service's error object; `"{}"` where it does not
/// matter). `timeout` is the backend's longest request time: a server that never answers must
/// end the call within it. The table is for a call that reads (a retried read is harmless);
/// sending is checked separately (no doubled message).
#[must_use]
pub fn table(error_body: impl Fn(u16) -> String, timeout: Duration) -> Vec<Case> {
    let quick = Duration::from_secs(10);
    let status = |code: u16| Fault::Status {
        code,
        headers: Vec::new(),
        body: error_body(code),
    };
    let retry_after = |code: u16, value: &str| Fault::Status {
        code,
        headers: vec![("Retry-After".into(), value.into())],
        body: error_body(code),
    };
    let expect = |kinds: &'static [&'static str], ok: bool, within: Duration, max: usize| Expect {
        kinds,
        ok,
        within,
        max_requests: max,
    };
    let all = usize::MAX;
    vec![
        Case {
            name: "token expired (401)",
            step: Step::Inject(status(401), all),
            expect: expect(&["SessionExpired"], false, quick, 2),
        },
        Case {
            name: "403",
            step: Step::Inject(status(403), all),
            expect: expect(&["PermissionDenied"], false, quick, 2),
        },
        Case {
            name: "429 without Retry-After",
            step: Step::Inject(status(429), all),
            expect: expect(&["RateLimited"], false, Duration::from_secs(20), 5),
        },
        Case {
            name: "429 with Retry-After: 1",
            step: Step::Inject(retry_after(429, "1"), all),
            expect: expect(&["RateLimited"], false, Duration::from_secs(20), 5),
        },
        Case {
            name: "429 with a huge Retry-After",
            step: Step::Inject(retry_after(429, "999999"), all),
            expect: expect(&["RateLimited"], false, quick, 2),
        },
        Case {
            name: "429 with Retry-After as a date",
            step: Step::Inject(retry_after(429, "Wed, 21 Oct 2099 07:28:00 GMT"), all),
            expect: expect(&["RateLimited"], false, Duration::from_secs(20), 5),
        },
        Case {
            name: "429 once, then served",
            step: Step::Inject(retry_after(429, "1"), 1),
            expect: expect(&["RateLimited"], true, Duration::from_secs(20), 5),
        },
        Case {
            name: "500",
            step: Step::Inject(status(500), all),
            expect: expect(&["Network", "Service"], false, Duration::from_secs(20), 5),
        },
        Case {
            name: "502",
            step: Step::Inject(status(502), all),
            expect: expect(&["Network"], false, Duration::from_secs(20), 5),
        },
        Case {
            name: "503 with Retry-After: 1",
            step: Step::Inject(retry_after(503, "1"), all),
            expect: expect(&["Network"], false, Duration::from_secs(20), 5),
        },
        Case {
            name: "broken JSON",
            step: Step::Inject(Fault::Body("{\"ocs\": [1, 2,".into()), all),
            expect: expect(&["Service"], false, quick, 2),
        },
        Case {
            name: "slow server (2 s)",
            step: Step::Inject(Fault::Slow(Duration::from_secs(2)), all),
            expect: expect(&[], true, Duration::from_secs(30), 3),
        },
        Case {
            name: "connection dropped",
            step: Step::Inject(Fault::Drop, all),
            expect: expect(&["Network"], false, quick, 5),
        },
        Case {
            name: "network gone (refused)",
            step: Step::Down,
            expect: expect(&["Network"], false, quick, 0),
        },
        Case {
            name: "server restart",
            step: Step::Restart,
            expect: expect(&["Network"], true, quick, 5),
        },
        Case {
            name: "no answer (timeout, standby)",
            step: Step::Inject(Fault::Hang, all),
            expect: expect(&["Network"], false, timeout + Duration::from_secs(15), 5),
        },
        Case {
            name: "TLS: untrusted certificate",
            step: Step::Inject(Fault::TlsUntrusted, all),
            expect: expect(&["Network", "InsecureConnection"], false, quick, 0),
        },
        Case {
            name: "TLS: certificate for another name",
            step: Step::Inject(Fault::TlsWrongName, all),
            expect: expect(&["Network", "InsecureConnection"], false, quick, 0),
        },
    ]
}

/// What one call under a case did, for the table of results.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub case: &'static str,
    /// `"ok"` or the `Debug` name of the error kind.
    pub got: String,
    pub took: Duration,
    pub requests: usize,
    /// The case's expectation holds.
    pub pass: bool,
}

impl std::fmt::Display for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "| {} | {} | {:.1} s | {} | {} |",
            self.case,
            self.got,
            self.took.as_secs_f64(),
            self.requests,
            if self.pass { "pass" } else { "FAIL" }
        )
    }
}

impl FaultProxy {
    /// Runs one case against `call` (a fresh call of the backend each time; `Ok(())` or the
    /// `Debug` name of the error kind) and checks the expectation. Requests are counted when
    /// their request line contains `pattern`. The faults are cleared afterwards.
    pub async fn run<F, Fut>(&self, case: &Case, pattern: &str, mut call: F) -> Outcome
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<(), String>>,
    {
        let before = self.hits(pattern);
        match &case.step {
            Step::Inject(fault, times) => self.inject(pattern, fault.clone(), *times),
            Step::Down | Step::Restart => self.down(),
        }
        let start = std::time::Instant::now();
        let first = tokio::time::timeout(case.expect.within, call()).await;
        let mut took = start.elapsed();
        let mut got = match &first {
            Err(_) => "no answer in time".to_string(),
            Ok(Ok(())) => "ok".to_string(),
            Ok(Err(kind)) => kind.clone(),
        };
        let mut pass = match &first {
            Err(_) => false,
            Ok(Ok(())) => case.expect.ok,
            Ok(Err(kind)) => case.expect.kinds.contains(&kind.as_str()),
        };
        match &case.step {
            Step::Down => self.up(),
            // Back on the same port: the next call goes through.
            Step::Restart => {
                self.up();
                let again = tokio::time::timeout(case.expect.within, call()).await;
                let second_ok = matches!(again, Ok(Ok(())));
                got = format!("{got}, then {}", if second_ok { "ok" } else { "error" });
                pass &= second_ok;
                took = start.elapsed();
            }
            // Served after the first fault: the call itself, or the next, succeeds.
            Step::Inject(_, 1) if case.expect.ok && got != "ok" => {
                let again = tokio::time::timeout(case.expect.within, call()).await;
                let second_ok = matches!(again, Ok(Ok(())));
                got = format!("{got}, then {}", if second_ok { "ok" } else { "error" });
                pass = second_ok
                    && case
                        .expect
                        .kinds
                        .contains(&got.split(',').next().unwrap_or(""));
            }
            Step::Inject(..) => {}
        }
        let requests = self.hits(pattern) - before;
        self.clear();
        let bounded =
            matches!(case.step, Step::Restart) || requests <= case.expect.max_requests.max(1);
        Outcome {
            case: case.name,
            got,
            took,
            requests,
            pass: pass && bounded,
        }
    }
}
