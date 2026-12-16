// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A scripted local server for the tests: plain HTTP or HTTPS (its own
//! self-signed certificate), one request per connection, answers by route.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openssl::asn1::Asn1Time;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::PKey;
use openssl::ssl::{SslAcceptor, SslAcceptorBuilder, SslMethod};
use openssl::x509::X509NameBuilder;
use openssl::x509::extension::SubjectAlternativeName;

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
}

pub fn resp(status: u16, body: &str) -> Resp {
    Resp {
        status,
        body: body.to_string(),
        delay: Duration::ZERO,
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
    /// Every accepted connection, also those that sent no request (a TLS probe).
    pub accepted: Arc<std::sync::atomic::AtomicUsize>,
}

fn identity() -> (openssl::x509::X509, PKey<openssl::pkey::Private>) {
    let group = EcGroup::from_curve_name(Nid::SECP384R1).unwrap();
    let key = PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_nid(Nid::COMMONNAME, "localhost")
        .unwrap();
    let name = name.build();
    let mut b = openssl::x509::X509::builder().unwrap();
    b.set_version(2).unwrap();
    b.set_subject_name(&name).unwrap();
    b.set_issuer_name(&name).unwrap();
    b.set_pubkey(&key).unwrap();
    b.set_not_before(&Asn1Time::days_from_now(0).unwrap())
        .unwrap();
    b.set_not_after(&Asn1Time::days_from_now(1).unwrap())
        .unwrap();
    let san = SubjectAlternativeName::new()
        .dns("localhost")
        .ip("127.0.0.1")
        .build(&b.x509v3_context(None, None))
        .unwrap();
    b.append_extension(san).unwrap();
    b.sign(&key, MessageDigest::sha384()).unwrap();
    (b.build(), key)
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
    let text = format!(
        "HTTP/1.1 {} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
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
        Self::https_with(|_| {})
    }

    pub fn https_with(setup: impl FnOnce(&mut SslAcceptorBuilder)) -> Self {
        let (cert, key) = identity();
        let mut b = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls()).unwrap();
        b.set_certificate(&cert).unwrap();
        b.set_private_key(&key).unwrap();
        setup(&mut b);
        let mut m = Self::start(Some(b.build()));
        m.root_der = cert.to_der().unwrap();
        m
    }

    fn start(tls: Option<SslAcceptor>) -> Self {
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
                    Some(acceptor) => {
                        if let Ok(s) = acceptor.accept(tcp) {
                            handle(s, &r, &q);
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
