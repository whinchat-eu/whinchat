// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Test-only stand-ins for Microsoft's services (docs/testing/coverage.md).
//!
//! [`MockServer`] is a local HTTPS server with its own certificate
//! authority. While one is running, the shared HTTP clients on the test's
//! thread ([`crate::auth::token_hosts::http_client`] and friends) resolve
//! every host to it and trust only its authority, keeping their real
//! settings (https only, the redirect policy, the timeouts). So a test
//! drives the real request code, URL for URL, against answers it chose, and
//! then checks what was sent. [`MockServer::sign_in`] gives the thread a
//! signed-in configuration in place of the user's profile and keyring.
//!
//! Tests that use it run on one thread: plain `#[tokio::test]` (a
//! current-thread runtime), not the multi-thread flavor.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use openssl::asn1::Asn1Time;
use openssl::bn::{BigNum, MsbOption};
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::{PKey, Private};
use openssl::ssl::{NameType, SniError, SslAcceptor, SslMethod};
use openssl::x509::extension::{BasicConstraints, KeyUsage, SubjectAlternativeName};
use openssl::x509::{X509, X509NameBuilder};

use crate::api::client::TeamsClient;
use crate::config::Config;
use crate::identity::AccountIdentity;

/// One request the server received.
#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    /// `https://{host}{path}?{query}`, as the client asked for it.
    pub url: String,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// The first header called `name` (any case).
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.as_str())
    }

    /// The body as JSON (panics when it isn't).
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "{} {}: body is not JSON ({e}): {}",
                self.method,
                self.url,
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    /// The body as text.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// A query parameter, decoded.
    pub fn query(&self, key: &str) -> Option<String> {
        url::Url::parse(&self.url)
            .ok()?
            .query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    }

    /// The URL's path, without host or query.
    pub fn path(&self) -> String {
        url::Url::parse(&self.url)
            .map(|u| u.path().to_string())
            .unwrap_or_default()
    }
}

/// The server's answer to one request.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn json(status: u16, body: serde_json::Value) -> Self {
        Self {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.to_string().into_bytes(),
        }
    }

    pub fn text(status: u16, body: &str) -> Self {
        Self {
            status,
            headers: vec![("content-type".into(), "text/plain".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    pub fn bytes(status: u16, content_type: &str, body: Vec<u8>) -> Self {
        Self {
            status,
            headers: vec![("content-type".into(), content_type.into())],
            body,
        }
    }

    /// An empty answer with `status`.
    pub fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_ascii_lowercase(), value.into()));
        self
    }
}

type Handler = Arc<dyn Fn(&Request) -> Reply + Send + Sync>;

struct Route {
    method: String,
    prefix: String,
    handler: Handler,
}

#[derive(Default)]
struct State {
    routes: Mutex<Vec<Route>>,
    requests: Mutex<Vec<Request>>,
}

impl State {
    fn answer(&self, req: &Request) -> Reply {
        self.requests.lock().unwrap().push(req.clone());
        let handler = self
            .routes
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|r| r.method == req.method && req.url.starts_with(&r.prefix))
            .map(|r| r.handler.clone());
        match handler {
            Some(h) => h(req),
            None => Reply::text(404, &format!("no mock for {} {}", req.method, req.url)),
        }
    }
}

/// The test's certificate authority: it signs a certificate for whatever
/// name a client asks for (SNI).
struct Authority {
    cert: X509,
    key: PKey<Private>,
    issued: Mutex<HashMap<String, (X509, PKey<Private>)>>,
}

fn ec_key() -> PKey<Private> {
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap()
}

fn serial() -> openssl::asn1::Asn1Integer {
    let mut bn = BigNum::new().unwrap();
    bn.rand(64, MsbOption::MAYBE_ZERO, false).unwrap();
    bn.to_asn1_integer().unwrap()
}

impl Authority {
    fn new() -> Self {
        let key = ec_key();
        let mut name = X509NameBuilder::new().unwrap();
        name.append_entry_by_text("CN", "OST test authority")
            .unwrap();
        let name = name.build();
        let mut b = X509::builder().unwrap();
        b.set_version(2).unwrap();
        b.set_serial_number(&serial()).unwrap();
        b.set_subject_name(&name).unwrap();
        b.set_issuer_name(&name).unwrap();
        b.set_pubkey(&key).unwrap();
        b.set_not_before(&Asn1Time::days_from_now(0).unwrap())
            .unwrap();
        b.set_not_after(&Asn1Time::days_from_now(2).unwrap())
            .unwrap();
        b.append_extension(BasicConstraints::new().critical().ca().build().unwrap())
            .unwrap();
        b.append_extension(
            KeyUsage::new()
                .critical()
                .key_cert_sign()
                .crl_sign()
                .build()
                .unwrap(),
        )
        .unwrap();
        b.sign(&key, MessageDigest::sha256()).unwrap();
        Self {
            cert: b.build(),
            key,
            issued: Mutex::new(HashMap::new()),
        }
    }

    fn leaf(&self, host: &str) -> (X509, PKey<Private>) {
        if let Some(kept) = self.issued.lock().unwrap().get(host) {
            return kept.clone();
        }
        let key = ec_key();
        let mut name = X509NameBuilder::new().unwrap();
        name.append_entry_by_text("CN", host).unwrap();
        let name = name.build();
        let mut b = X509::builder().unwrap();
        b.set_version(2).unwrap();
        b.set_serial_number(&serial()).unwrap();
        b.set_subject_name(&name).unwrap();
        b.set_issuer_name(self.cert.subject_name()).unwrap();
        b.set_pubkey(&key).unwrap();
        b.set_not_before(&Asn1Time::days_from_now(0).unwrap())
            .unwrap();
        b.set_not_after(&Asn1Time::days_from_now(1).unwrap())
            .unwrap();
        let san = SubjectAlternativeName::new()
            .dns(host)
            .build(&b.x509v3_context(Some(&self.cert), None))
            .unwrap();
        b.append_extension(san).unwrap();
        b.sign(&self.key, MessageDigest::sha256()).unwrap();
        let issued = (b.build(), key);
        self.issued
            .lock()
            .unwrap()
            .insert(host.to_string(), issued.clone());
        issued
    }
}

/// A local HTTPS server standing in for every host the client asks for.
/// Routes match on the method and a URL prefix; the route added last wins,
/// so a test can override an earlier one. A request no route matches gets
/// 404 with a body naming it. Dropping the server puts the thread's
/// clients and configuration back.
pub struct MockServer {
    state: Arc<State>,
    /// Where it listens (HTTPS), and its certificate authority (PEM).
    addr: SocketAddr,
    ca_pem: Vec<u8>,
    /// The listeners' addresses (HTTPS, and WebSockets once asked for),
    /// to wake their accept loops when the server is dropped.
    listeners: Mutex<Vec<SocketAddr>>,
    stopped: Arc<AtomicBool>,
}

/// Accepts connections on `listener` until `stopped`, each served by
/// `serve` on a thread of its own.
fn accept_loop(
    listener: TcpListener,
    stopped: Arc<AtomicBool>,
    serve: impl Fn(TcpStream) + Send + Sync + 'static,
) {
    let serve = Arc::new(serve);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if stopped.load(Ordering::SeqCst) {
                return;
            }
            let Ok(stream) = stream else { continue };
            let serve = serve.clone();
            std::thread::spawn(move || serve(stream));
        }
    });
}

impl MockServer {
    /// Starts a server and points this thread's shared clients at it.
    pub fn start() -> Self {
        let authority = Arc::new(Authority::new());
        let ca_pem = authority.cert.to_pem().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(State::default());
        let acceptor = {
            let mut b = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls()).unwrap();
            let authority = authority.clone();
            b.set_servername_callback(move |ssl, _alert| {
                let host = ssl
                    .servername(NameType::HOST_NAME)
                    .unwrap_or("localhost")
                    .to_string();
                let (cert, key) = authority.leaf(&host);
                ssl.set_certificate(&cert)
                    .and_then(|()| ssl.set_private_key(&key))
                    .map_err(|_| SniError::ALERT_FATAL)
            });
            Arc::new(b.build())
        };
        let served = state.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        accept_loop(listener, stopped.clone(), move |stream| {
            serve(&acceptor, stream, &served);
        });
        crate::auth::token_hosts::test_route::set(Some((
            addr,
            reqwest::Certificate::from_pem(&ca_pem).unwrap(),
        )));
        Self {
            state,
            addr,
            ca_pem,
            listeners: Mutex::new(vec![addr]),
            stopped,
        }
    }

    /// Where the server listens (HTTPS, every host).
    pub fn address(&self) -> SocketAddr {
        self.addr
    }

    /// The server's certificate authority, PEM: what a client pointed at it
    /// trusts (and nothing else).
    pub fn ca_pem(&self) -> &[u8] {
        &self.ca_pem
    }

    /// Answers `method` requests whose URL starts with `prefix` with
    /// `handler`'s reply.
    pub fn on(
        &self,
        method: &str,
        prefix: &str,
        handler: impl Fn(&Request) -> Reply + Send + Sync + 'static,
    ) -> &Self {
        self.state.routes.lock().unwrap().push(Route {
            method: method.to_string(),
            prefix: prefix.to_string(),
            handler: Arc::new(handler),
        });
        self
    }

    /// Answers `method` requests under `prefix` with `status` and `body`.
    pub fn json(&self, method: &str, prefix: &str, status: u16, body: serde_json::Value) -> &Self {
        let reply = Reply::json(status, body);
        self.on(method, prefix, move |_| reply.clone())
    }

    /// Answers with each reply in turn, then repeats the last.
    pub fn sequence(&self, method: &str, prefix: &str, replies: Vec<Reply>) -> &Self {
        let next = Mutex::new(0usize);
        self.on(method, prefix, move |_| {
            let mut n = next.lock().unwrap();
            let reply = replies[(*n).min(replies.len() - 1)].clone();
            *n += 1;
            reply
        })
    }

    /// Every request received so far, oldest first.
    pub fn requests(&self) -> Vec<Request> {
        self.state.requests.lock().unwrap().clone()
    }

    /// The requests whose URL starts with `prefix`.
    pub fn requests_to(&self, prefix: &str) -> Vec<Request> {
        self.requests()
            .into_iter()
            .filter(|r| r.url.starts_with(prefix))
            .collect()
    }

    /// Gives this thread [`signed_in_config`] in place of the user's
    /// profile and returns a client over it.
    pub fn sign_in(&self) -> TeamsClient {
        self.sign_in_with(signed_in_config())
    }

    /// Gives this thread `config` in place of the user's profile and
    /// returns a client over it.
    pub fn sign_in_with(&self, config: Config) -> TeamsClient {
        crate::config::test_config::set(Some(config.clone()));
        TeamsClient::for_tests(config)
    }

    /// Answers Azure AD's token endpoint (`login.microsoftonline.com`, any
    /// tenant) with [`MINTED_TOKEN`] for every scope, for code that mints
    /// its own token from the refresh token (`oauth::access_token_for`,
    /// `oauth::brokered_token`).
    pub fn mint_tokens(&self) -> &Self {
        self.json(
            "POST",
            "https://login.microsoftonline.com/",
            200,
            serde_json::json!({
                "token_type": "Bearer",
                "access_token": MINTED_TOKEN,
                "expires_in": 3600,
                "ext_expires_in": 3600,
            }),
        )
    }

    /// Answers this thread's WebSockets (any host, through
    /// [`crate::trouter::websocket::connect_with_timeout`]) with `handler`,
    /// called on a thread of its own for each connection. Plain `ws://` to
    /// a local port: the client's TLS isn't what these tests are about.
    // (tungstenite's handshake callback returns its Response as the error)
    #[allow(clippy::result_large_err)]
    pub fn websocket(&self, handler: impl Fn(WsPeer) + Send + Sync + 'static) -> &Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        accept_loop(listener, self.stopped.clone(), move |stream| {
            let mut headers = Vec::new();
            let accepted = tokio_tungstenite::tungstenite::accept_hdr(
                stream,
                |req: &tokio_tungstenite::tungstenite::handshake::server::Request, resp| {
                    for (k, v) in req.headers() {
                        headers.push((
                            k.as_str().to_ascii_lowercase(),
                            v.to_str().unwrap_or_default().to_string(),
                        ));
                    }
                    Ok(resp)
                },
            );
            let Ok(ws) = accepted else { return };
            let url = headers
                .iter()
                .find(|(k, _)| k == WS_URL_HEADER)
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            handler(WsPeer { url, headers, ws });
        });
        self.listeners.lock().unwrap().push(addr);
        WS_ROUTE.with(|r| r.set(Some(addr)));
        self
    }

    /// Sends this thread's WebSockets (through
    /// [`crate::trouter::websocket::connect_with_timeout`]) to a server the
    /// test runs itself, plain `ws://` at `addr`, for tests that drive a
    /// socket from their own async server; [`websockets_opened`] lists the
    /// addresses asked for.
    pub fn websocket_at(&self, addr: SocketAddr) -> &Self {
        WS_ROUTE.with(|r| r.set(Some(addr)));
        self
    }

    /// The thread's configuration now, after the code under test saved it.
    pub fn saved_config(&self) -> Option<Config> {
        crate::config::test_config::get().map(|c| (*c).clone())
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        crate::auth::token_hosts::test_route::set(None);
        crate::config::test_config::set(None);
        WS_ROUTE.with(|r| r.set(None));
        WS_OPENED.with(|o| o.borrow_mut().clear());
        // Wake each accept loop so it sees `stopped` and ends; connections
        // still open end when their clients close them.
        self.stopped.store(true, Ordering::SeqCst);
        for addr in self.listeners.lock().unwrap().drain(..) {
            let _ = TcpStream::connect(addr);
        }
    }
}

thread_local! {
    /// Where this thread's WebSockets go ([`MockServer::websocket`]).
    static WS_ROUTE: std::cell::Cell<Option<SocketAddr>> = const { std::cell::Cell::new(None) };
    /// The addresses this thread's routed WebSockets asked for, in order.
    static WS_OPENED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The header carrying the address a WebSocket was opened for.
const WS_URL_HEADER: &str = "x-ost-test-url";

/// [`crate::trouter::websocket::connect_with_timeout`]'s request, sent to
/// this thread's test WebSocket server when there is one: the address
/// becomes `ws://` to the local server, the headers (`Host` among them)
/// stay, and the address asked for travels in a header for [`WsPeer::url`].
pub fn ws_route(
    mut req: tokio_tungstenite::tungstenite::handshake::client::Request,
) -> tokio_tungstenite::tungstenite::handshake::client::Request {
    let Some(addr) = WS_ROUTE.with(std::cell::Cell::get) else {
        return req;
    };
    let asked = req.uri().to_string();
    WS_OPENED.with(|o| o.borrow_mut().push(asked.clone()));
    let path = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| "/".into());
    *req.uri_mut() = format!("ws://{addr}{path}").parse().unwrap();
    req.headers_mut()
        .insert(WS_URL_HEADER, asked.parse().unwrap());
    req
}

/// The addresses this thread's WebSockets asked for while routed to a
/// test server ([`MockServer::websocket`], [`MockServer::websocket_at`]).
pub fn websockets_opened() -> Vec<String> {
    WS_OPENED.with(|o| o.borrow().clone())
}

/// One WebSocket connection the test server accepted, for a handler to
/// read and answer synchronously (it runs on a thread of its own).
pub struct WsPeer {
    /// The address the client asked for (`wss://host/path?query`).
    pub url: String,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
    ws: tokio_tungstenite::tungstenite::WebSocket<TcpStream>,
}

impl WsPeer {
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.as_str())
    }

    /// The next text frame (pings and binary frames skipped); `None` once
    /// the client closes the socket.
    pub fn recv_text(&mut self) -> Option<String> {
        use tokio_tungstenite::tungstenite::Message;
        loop {
            match self.ws.read() {
                Ok(Message::Text(t)) => return Some(t.as_str().to_string()),
                Ok(Message::Close(_)) | Err(_) => return None,
                Ok(_) => {}
            }
        }
    }

    /// The next text frame as JSON (`Null` when it isn't).
    pub fn recv_json(&mut self) -> Option<serde_json::Value> {
        self.recv_text()
            .map(|t| serde_json::from_str(&t).unwrap_or(serde_json::Value::Null))
    }

    /// Closes the socket from the server's side, then reads (and drops)
    /// whatever the client still sends until it closes too: a client in
    /// the middle of sending sees the close when it next reads, not a
    /// reset connection.
    pub fn close_and_drain(mut self) {
        let _ = self.ws.close(None);
        while self.ws.read().is_ok() {}
    }

    pub fn send_text(&mut self, text: &str) {
        let _ = self.ws.send(tokio_tungstenite::tungstenite::Message::Text(
            text.to_string().into(),
        ));
    }

    pub fn send_json(&mut self, v: &serde_json::Value) {
        self.send_text(&v.to_string());
    }

    /// Close the socket from the server's side.
    pub fn close(mut self) {
        let _ = self.ws.close(None);
        let _ = self.ws.flush();
    }
}

/// A test object ID for the signed-in user.
pub const ME_OID: &str = "11111111-2222-3333-4444-555555555555";
/// A test tenant.
pub const TENANT: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
/// The token [`MockServer::mint_tokens`] mints.
pub const MINTED_TOKEN: &str = "test-minted";

/// [`signed_in_config`] signed in through Teams web's sign-in, which
/// embedded apps' brokered tokens (`oauth::brokered_token`) need.
pub fn signed_in_web_config() -> Config {
    let mut c = signed_in_config();
    c.auth_flow = Some(crate::auth::TEAMS_WEB_FLOW.into());
    c
}

/// A work account signed in with every token current (they expire in an
/// hour) and the Americas region's services.
pub fn signed_in_config() -> Config {
    use crate::auth::TokenStore;
    let mut c = Config::default();
    c.set_identity(AccountIdentity::work(
        ME_OID,
        Some(TENANT.into()),
        Some("Test User".into()),
        Some("test.user@example.test".into()),
    ));
    c.tenant_id = Some(TENANT.into());
    c.access_token = Some(crate::auth::StoredToken::new(
        "test-access".into(),
        Some(3600),
    ));
    c.set_refresh_token("test-refresh".into());
    c.set_skype_token("test-skype".into(), Some(3600));
    c.set_graph_token("test-graph".into(), Some(3600));
    c.set_ic3_token("test-ic3".into(), Some(3600));
    c.set_recorder_token("test-recorder".into(), Some(3600));
    c.set_region_gtms(serde_json::json!({
        "chatService": "https://amer.ng.msg.teams.microsoft.com",
        "chatServiceAggregator": "https://chatsvcagg.teams.microsoft.com",
        "middleTier": "https://teams.microsoft.com/api/mt/amer",
        "ams": "https://us-api.asm.skype.com",
        "search": "https://msgsearch.skype.com",
        "unifiedPresence": "https://presence.teams.microsoft.com",
    }));
    c
}

/// Serves one TLS connection: HTTP/1.1 requests until the client closes it.
fn serve(acceptor: &SslAcceptor, stream: TcpStream, state: &State) {
    let Ok(tls) = acceptor.accept(stream) else {
        return;
    };
    let host = tls
        .ssl()
        .servername(NameType::HOST_NAME)
        .unwrap_or("localhost")
        .to_string();
    let mut reader = BufReader::new(tls);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
            return;
        };
        let (method, target) = (method.to_string(), target.to_string());
        let mut headers = Vec::new();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).unwrap_or(0) == 0 {
                return;
            }
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }
        let find = |name: &str| {
            headers
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        };
        let body = if find("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
            read_chunked(&mut reader)
        } else {
            let len = find("content-length")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0);
            let mut body = vec![0; len];
            if reader.read_exact(&mut body).is_err() {
                return;
            }
            body
        };
        let host = find("host").unwrap_or_else(|| host.clone());
        let req = Request {
            method,
            url: format!("https://{host}{target}"),
            headers,
            body,
        };
        let reply = if req.method == "HEAD" {
            Reply {
                body: Vec::new(),
                ..state.answer(&req)
            }
        } else {
            state.answer(&req)
        };
        let mut out = format!(
            "HTTP/1.1 {} {}\r\ncontent-length: {}\r\n",
            reply.status,
            reason(reply.status),
            reply.body.len()
        );
        for (k, v) in &reply.headers {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
        out.push_str("\r\n");
        let tls = reader.get_mut();
        if tls.write_all(out.as_bytes()).is_err()
            || tls.write_all(&reply.body).is_err()
            || tls.flush().is_err()
        {
            return;
        }
    }
}

fn read_chunked(reader: &mut impl BufRead) -> Vec<u8> {
    let mut body = Vec::new();
    loop {
        let mut size = String::new();
        if reader.read_line(&mut size).unwrap_or(0) == 0 {
            return body;
        }
        let size =
            usize::from_str_radix(size.trim().split(';').next().unwrap_or("0"), 16).unwrap_or(0);
        if size == 0 {
            let mut end = String::new();
            let _ = reader.read_line(&mut end);
            return body;
        }
        let mut chunk = vec![0; size + 2];
        if reader.read_exact(&mut chunk).is_err() {
            return body;
        }
        body.extend_from_slice(&chunk[..size]);
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        412 => "Precondition Failed",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_shared_client_reaches_the_mock_over_https_for_any_host() {
        let server = MockServer::start();
        server.json(
            "GET",
            "https://graph.microsoft.com/v1.0/me",
            200,
            serde_json::json!({"id": "x"}),
        );
        let http = crate::auth::token_hosts::http_client();
        let got: serde_json::Value = http
            .get("https://graph.microsoft.com/v1.0/me?$select=id")
            .bearer_auth("t")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(got["id"], "x");
        let missing = http
            .post("https://teams.microsoft.com/api/nothing")
            .body("hello")
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), 404);
        let seen = server.requests();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].header("authorization"), Some("Bearer t"));
        assert_eq!(seen[0].query("$select").as_deref(), Some("id"));
        assert_eq!(seen[0].path(), "/v1.0/me");
        assert_eq!(seen[1].text(), "hello");
    }

    #[tokio::test]
    async fn sequences_answer_in_turn_and_a_signed_in_config_is_this_threads() {
        let server = MockServer::start();
        server.sequence(
            "GET",
            "https://example.sharepoint.com/",
            vec![
                Reply::status(429).header("retry-after", "0"),
                Reply::text(200, "ok"),
            ],
        );
        let http = crate::auth::token_hosts::http_client();
        let first = http
            .get("https://example.sharepoint.com/a")
            .send()
            .await
            .unwrap();
        let second = http
            .get("https://example.sharepoint.com/a")
            .send()
            .await
            .unwrap();
        assert_eq!(first.status(), 429);
        assert_eq!(second.text().await.unwrap(), "ok");

        let client = server.sign_in();
        assert_eq!(client.tenant_id().as_deref(), Some(TENANT));
        assert_eq!(
            Config::shared().unwrap().display_name().as_deref(),
            Some("Test User")
        );
        drop(server);
        assert!(crate::config::test_config::get().is_none());
    }

    #[tokio::test]
    async fn minted_tokens_come_from_the_mock_token_endpoint() {
        let server = MockServer::start();
        server.sign_in_with(signed_in_web_config());
        server.mint_tokens();
        let (token, _) = crate::auth::oauth::brokered_token(
            "app-id",
            "https://app.example",
            "api://app/.default",
            None,
        )
        .await
        .unwrap();
        assert_eq!(token, MINTED_TOKEN);
        assert!(
            server.requests()[0]
                .url
                .starts_with("https://login.microsoftonline.com/")
        );
    }

    #[tokio::test]
    async fn websockets_reach_the_test_server_with_the_address_asked_for() {
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let server = MockServer::start();
        server.websocket(|mut peer| {
            assert_eq!(peer.url, "wss://go.trouter.teams.microsoft.com/v4/c?epid=1");
            assert_eq!(peer.header("x-test"), Some("yes"));
            let hello = peer.recv_json().unwrap();
            peer.send_json(&serde_json::json!({"echo": hello["n"]}));
            peer.close();
        });
        let mut req =
            tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
                "wss://go.trouter.teams.microsoft.com/v4/c?epid=1",
            )
            .unwrap();
        req.headers_mut().insert("x-test", "yes".parse().unwrap());
        let (mut ws, _) = crate::trouter::websocket::connect_with_timeout(req)
            .await
            .unwrap();
        ws.send(Message::Text("{\"n\":7}".into())).await.unwrap();
        let echo = loop {
            match ws.next().await.unwrap().unwrap() {
                Message::Text(t) => break t.as_str().to_string(),
                _ => continue,
            }
        };
        assert_eq!(echo, "{\"echo\":7}");
        // The server closes.
        assert!(matches!(
            ws.next().await,
            None | Some(Ok(Message::Close(_))) | Some(Err(_))
        ));
    }
}
