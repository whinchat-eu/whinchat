// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A scripted local server for the tests, on a free port of 127.0.0.1: the REST API (plain HTTP
//! or HTTPS with a certificate of its own authority; one request per connection, answers by
//! route) and the WebSocket (`/api/v4/websocket`) on the same port, as a real server has it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use whinchat_tls::test_server::{Authority, Offer, server_config};

#[derive(Clone, Debug)]
pub struct Req {
    pub method: String,
    pub path: String,
    pub query: String,
    /// Names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Req {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn has_query(&self, kv: &str) -> bool {
        self.query.split('&').any(|p| p == kv)
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

#[derive(Clone)]
pub struct Resp {
    pub status: u16,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

pub fn resp(status: u16, body: &str) -> Resp {
    Resp {
        status,
        body: body.as_bytes().to_vec(),
        headers: Vec::new(),
    }
}

impl Resp {
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    pub fn bytes(mut self, body: &[u8]) -> Self {
        self.body = body.to_vec();
        self
    }
}

type Func = Arc<dyn Fn(&Req) -> Resp + Send + Sync>;

enum Answers {
    /// In turn; the last one repeats.
    Fixed(VecDeque<Resp>),
    Func(Func),
}

struct Route {
    method: String,
    path: String,
    answers: Answers,
}

/// What the WebSocket side of the mock was told to do with its current connection.
enum Cmd {
    Text(String),
    /// Closes the connection without a close frame.
    Drop,
}

#[derive(Default)]
struct WsState {
    /// The upgrade requests received (also the refused ones).
    upgrades: Vec<Req>,
    /// Answer every upgrade with this status instead.
    refuse: Option<u16>,
    /// Do not send `hello` after the upgrade.
    silent: bool,
    current: Option<mpsc::UnboundedSender<Cmd>>,
    connected: usize,
}

#[derive(Default)]
struct Shared {
    routes: Mutex<Vec<Route>>,
    requests: Mutex<Vec<Req>>,
    ws: Mutex<WsState>,
    accepted: AtomicUsize,
}

pub struct Mock {
    pub port: u16,
    pub https: bool,
    pub root_der: Vec<u8>,
    shared: Arc<Shared>,
    task: tokio::task::JoinHandle<()>,
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn read_head(s: &mut (impl AsyncRead + Unpin)) -> Option<Req> {
    let mut buf = Vec::new();
    while !buf.ends_with(b"\r\n\r\n") {
        buf.push(s.read_u8().await.ok()?);
        if buf.len() > 64 * 1024 {
            return None;
        }
    }
    let head = String::from_utf8_lossy(&buf).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let target = first.next()?.to_string();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let len: usize = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).await.ok()?;
    Some(Req {
        method,
        path: path.to_string(),
        query: query.to_string(),
        headers,
        body,
    })
}

async fn handle<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(mut s: S, shared: Arc<Shared>) {
    let Some(req) = read_head(&mut s).await else {
        return;
    };
    let upgrade = req
        .header("upgrade")
        .is_some_and(|u| u.eq_ignore_ascii_case("websocket"));
    if upgrade && req.path == "/api/v4/websocket" {
        return websocket(s, req, shared).await;
    }
    locked(&shared.requests).push(req.clone());
    let answer = {
        let mut routes = locked(&shared.routes);
        routes
            .iter_mut()
            .find(|r| r.method == req.method && r.path == req.path)
            .map(|r| match &mut r.answers {
                Answers::Fixed(a) if a.len() > 1 => a.pop_front().unwrap(),
                Answers::Fixed(a) => a[0].clone(),
                Answers::Func(f) => f.clone()(&req),
            })
    }
    .unwrap_or_else(|| resp(404, r#"{"id":"api.context.404.app_error","message":"x"}"#));
    let extra: String = answer
        .headers
        .iter()
        .map(|(k, v)| format!("{k}: {v}\r\n"))
        .collect();
    let head = format!(
        "HTTP/1.1 {} X\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n",
        answer.status,
        answer.body.len()
    );
    let _ = s.write_all(head.as_bytes()).await;
    let _ = s.write_all(&answer.body).await;
    let _ = s.flush().await;
    let _ = s.shutdown().await;
}

async fn websocket<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    mut s: S,
    req: Req,
    shared: Arc<Shared>,
) {
    let (refuse, silent) = {
        let mut ws = locked(&shared.ws);
        ws.upgrades.push(req.clone());
        (ws.refuse, ws.silent)
    };
    if let Some(code) = refuse {
        let _ = s
            .write_all(
                format!("HTTP/1.1 {code} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await;
        return;
    }
    let key = req.header("sec-websocket-key").unwrap_or_default();
    let head = format!(
        "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-accept: {}\r\n\r\n",
        derive_accept_key(key.as_bytes())
    );
    if s.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let mut ws = WebSocketStream::from_raw_socket(s, Role::Server, None).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    {
        let mut st = locked(&shared.ws);
        st.current = Some(tx);
        st.connected += 1;
    }
    if !silent {
        let hello = r#"{"event":"hello","data":{"server_version":"9.0.0"},"seq":0}"#;
        if ws.send(Message::text(hello)).await.is_err() {
            return;
        }
    }
    loop {
        tokio::select! {
            cmd = rx.recv() => match cmd {
                Some(Cmd::Text(t)) => {
                    if ws.send(Message::text(t)).await.is_err() {
                        break;
                    }
                }
                Some(Cmd::Drop) | None => break,
            },
            got = ws.next() => match got {
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
        }
    }
    let mut st = locked(&shared.ws);
    st.connected = st.connected.saturating_sub(1);
}

impl Mock {
    pub async fn http() -> Self {
        Self::start(None).await
    }

    pub async fn https() -> Self {
        Self::https_offering(Offer::Everything).await
    }

    /// An HTTPS server that offers `offer` (key exchange, TLS versions).
    pub async fn https_offering(offer: Offer) -> Self {
        let ca = Authority::new();
        let mut m = Self::start(Some(tokio_rustls::TlsAcceptor::from(server_config(
            &ca, offer,
        ))))
        .await;
        m.root_der = ca.ca_der();
        m
    }

    async fn start(tls: Option<tokio_rustls::TlsAcceptor>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared::default());
        let https = tls.is_some();
        let sh = shared.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                sh.accepted.fetch_add(1, Ordering::SeqCst);
                let (sh, tls) = (sh.clone(), tls.clone());
                tokio::spawn(async move {
                    let _: &TcpStream = &tcp;
                    match tls {
                        Some(acceptor) => {
                            if let Ok(s) = acceptor.accept(tcp).await {
                                handle(s, sh).await;
                            }
                        }
                        None => handle(tcp, sh).await,
                    }
                });
            }
        });
        Self {
            port,
            https,
            root_der: Vec::new(),
            shared,
            task,
        }
    }

    /// `http://127.0.0.1:port` or `https://...`.
    pub fn url(&self) -> String {
        format!(
            "{}://127.0.0.1:{}",
            if self.https { "https" } else { "http" },
            self.port
        )
    }

    /// Answers `method path` (below `/api/v4`) with `answers` in turn; the last one repeats.
    pub fn on(&self, method: &str, path: &str, answers: Vec<Resp>) {
        locked(&self.shared.routes).push(Route {
            method: method.to_string(),
            path: format!("/api/v4{path}"),
            answers: Answers::Fixed(answers.into()),
        });
    }

    /// Answers `method path` with what `f` makes of the request.
    pub fn on_fn(
        &self,
        method: &str,
        path: &str,
        f: impl Fn(&Req) -> Resp + Send + Sync + 'static,
    ) {
        locked(&self.shared.routes).push(Route {
            method: method.to_string(),
            path: format!("/api/v4{path}"),
            answers: Answers::Func(Arc::new(f)),
        });
    }

    /// Forgets the routes `method path` had (a new script for the same route).
    pub fn clear(&self, method: &str, path: &str) {
        let full = format!("/api/v4{path}");
        locked(&self.shared.routes).retain(|r| !(r.method == method && r.path == full));
    }

    pub fn requests(&self) -> Vec<Req> {
        locked(&self.shared.requests).clone()
    }

    /// The requests to `path` (below `/api/v4`), any method.
    pub fn requests_to(&self, path: &str) -> Vec<Req> {
        let full = format!("/api/v4{path}");
        self.requests()
            .into_iter()
            .filter(|r| r.path == full)
            .collect()
    }

    pub fn accepted(&self) -> usize {
        self.shared.accepted.load(Ordering::SeqCst)
    }

    // The WebSocket side.

    /// The upgrade requests so far (with their headers).
    pub fn upgrades(&self) -> Vec<Req> {
        locked(&self.shared.ws).upgrades.clone()
    }

    /// Whether a WebSocket is connected now.
    pub fn ws_connected(&self) -> bool {
        locked(&self.shared.ws).connected > 0
    }

    pub fn ws_refuse(&self, status: Option<u16>) {
        locked(&self.shared.ws).refuse = status;
    }

    pub fn ws_silent(&self, silent: bool) {
        locked(&self.shared.ws).silent = silent;
    }

    /// Sends a frame to the current connection; `false` when there is none.
    pub fn ws_send(&self, text: &str) -> bool {
        locked(&self.shared.ws)
            .current
            .as_ref()
            .is_some_and(|c| c.send(Cmd::Text(text.to_string())).is_ok())
    }

    /// Breaks the current connection.
    pub fn ws_drop(&self) {
        if let Some(c) = locked(&self.shared.ws).current.take() {
            let _ = c.send(Cmd::Drop);
        }
    }

    /// Waits until `cond` holds (or five seconds passed).
    pub async fn until(&self, cond: impl Fn(&Mock) -> bool) -> bool {
        for _ in 0..500 {
            if cond(self) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}
