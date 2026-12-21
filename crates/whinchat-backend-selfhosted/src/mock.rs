// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A scripted local server for the tests: plain HTTP or HTTPS (a certificate
//! of its own authority, valid for `localhost` and 127.0.0.1), one request per connection, answers by route.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use whinchat_tls::test_server::{Authority, Offer, rustls, server_config};

#[derive(Clone, Debug)]
pub struct Req {
    pub method: String,
    pub path: String,
    pub query: String,
    /// Names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: String,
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
        serde_json::from_str(&self.body).unwrap()
    }
}

#[derive(Clone)]
pub struct Resp {
    pub status: u16,
    pub body: String,
    pub delay: Duration,
    /// Headers beyond the content type and length (`ETag`).
    pub headers: Vec<(String, String)>,
}

pub fn resp(status: u16, body: &str) -> Resp {
    Resp {
        status,
        body: body.to_string(),
        delay: Duration::ZERO,
        headers: Vec::new(),
    }
}

/// An OCS v2 answer wrapping `data` (JSON text).
pub fn ocs(data: &str) -> Resp {
    resp(
        200,
        &format!(r#"{{"ocs":{{"meta":{{"status":"ok","statuscode":200}},"data":{data}}}}}"#),
    )
}

impl Resp {
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    pub fn delayed(mut self, d: Duration) -> Self {
        self.delay = d;
        self
    }
}

struct Route {
    method: String,
    path: String,
    answers: VecDeque<Resp>,
}

pub struct Mock {
    pub port: u16,
    pub https: bool,
    pub root_der: Vec<u8>,
    routes: Arc<Mutex<Vec<Route>>>,
    requests: Arc<Mutex<Vec<Req>>>,
    done: Arc<AtomicBool>,
    /// Every accepted connection, also those that sent no request (a handshake-only connection).
    pub accepted: Arc<std::sync::atomic::AtomicUsize>,
}

fn read_request(s: &mut impl Read) -> Option<Req> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if s.read(&mut byte).ok()? == 0 {
            return None;
        }
        buf.push(byte[0]);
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
    let len = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).ok()?;
    Some(Req {
        method,
        path: path.to_string(),
        query: query.to_string(),
        headers,
        body: String::from_utf8_lossy(&body).to_string(),
    })
}

fn handle(mut s: impl Read + Write, routes: &Mutex<Vec<Route>>, log: &Mutex<Vec<Req>>) {
    let Some(req) = read_request(&mut s) else {
        return;
    };
    log.lock().unwrap().push(req.clone());
    let answer = {
        let mut routes = routes.lock().unwrap();
        routes
            .iter_mut()
            .find(|r| r.method == req.method && r.path == req.path)
            .map(|r| {
                if r.answers.len() > 1 {
                    r.answers.pop_front().unwrap()
                } else {
                    r.answers[0].clone()
                }
            })
    }
    .unwrap_or_else(|| resp(404, "{}"));
    std::thread::sleep(answer.delay);
    let body = if answer.status == 304 {
        ""
    } else {
        &answer.body
    };
    let extra: String = answer
        .headers
        .iter()
        .map(|(k, v)| format!("{k}: {v}\r\n"))
        .collect();
    let text = format!(
        "HTTP/1.1 {} X\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        answer.status,
        body.len()
    );
    let _ = s.write_all(text.as_bytes());
    let _ = s.flush();
}

impl Mock {
    pub fn http() -> Self {
        Self::start(None)
    }

    pub fn https() -> Self {
        Self::https_offering(Offer::Everything)
    }

    /// An HTTPS server that offers `offer` (key exchange, TLS versions).
    pub fn https_offering(offer: Offer) -> Self {
        let ca = Authority::new();
        let mut m = Self::start(Some(server_config(&ca, offer)));
        m.root_der = ca.ca_der();
        m
    }

    fn start(tls: Option<Arc<rustls::ServerConfig>>) -> Self {
        let https = tls.is_some();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes = Arc::new(Mutex::new(Vec::<Route>::new()));
        let requests = Arc::new(Mutex::new(Vec::<Req>::new()));
        let done = Arc::new(AtomicBool::new(false));
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let acc = accepted.clone();
        let (r, q, d) = (routes.clone(), requests.clone(), done.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if d.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(tcp) = conn else { continue };
                acc.fetch_add(1, Ordering::SeqCst);
                let (r, q, tls) = (r.clone(), q.clone(), tls.clone());
                std::thread::spawn(move || match tls {
                    Some(config) => {
                        if let Ok(conn) = rustls::ServerConnection::new(config) {
                            // (The handshake runs with the first read.)
                            let mut s = rustls::StreamOwned::new(conn, tcp);
                            handle(&mut s, &r, &q);
                            s.conn.send_close_notify();
                            let _ = s.flush();
                        }
                    }
                    None => handle(tcp, &r, &q),
                });
            }
        });
        Self {
            port,
            https,
            root_der: Vec::new(),
            routes,
            requests,
            done,
            accepted,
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

    /// Answers `method path` with `answers` in turn; the last one repeats.
    pub fn on(&self, method: &str, path: &str, answers: Vec<Resp>) {
        self.routes.lock().unwrap().push(Route {
            method: method.to_string(),
            path: path.to_string(),
            answers: answers.into(),
        });
    }

    pub fn routes_clear(&self) {
        self.routes.lock().unwrap().clear();
    }

    pub fn requests(&self) -> Vec<Req> {
        self.requests.lock().unwrap().clone()
    }

    pub fn requests_to(&self, path: &str) -> Vec<Req> {
        self.requests()
            .into_iter()
            .filter(|r| r.path == path)
            .collect()
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}
