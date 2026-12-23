// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The attachment calls against a scripted local server that can lie: wrong
//! sizes, broken-off transfers, wrong types, redirects. Plain http on
//! 127.0.0.1 (the tests allow it by policy); nothing leaves the machine.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use serde_json::json;
use whinchat_protocol::{
    AccountId, AttachmentChunk, AttachmentId, AttachmentKind, AttachmentSource, AttachmentUpload,
    Backend, BoxStream, CHUNK_BYTES, ConversationId, ErrorKind, MAX_ATTACHMENT_BYTES,
    MAX_INLINE_BYTES, PrivacySettings, Result, SecurityPolicy,
};

use super::*;
use crate::backend::TalkBackend;
use crate::client::{Env, Timing};
use crate::secret::{MemoryStore, Secret, SecretStore, Stored};
use crate::server::Server;

const LAX: SecurityPolicy = SecurityPolicy {
    allow_unprotected: true,
    require_quantum_safe: false,
};
const ROOM: &str = "room1";

// --- A scripted server -----------------------------------------------------

#[derive(Clone, Debug)]
struct Rq {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Rq {
    fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or_default()
    }
    fn query(&self, key: &str) -> Option<String> {
        self.target
            .split_once('?')?
            .1
            .split('&')
            .find_map(|p| p.strip_prefix(&format!("{key}=")).map(str::to_string))
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    fn form(&self, key: &str) -> Option<String> {
        String::from_utf8_lossy(&self.body)
            .split('&')
            .find_map(|p| p.strip_prefix(&format!("{key}=")).map(str::to_string))
    }
}

#[derive(Clone)]
struct Out {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    /// A `content-length` that is not the body's; the connection ends after it.
    declared: Option<usize>,
    /// Waits this long before it answers.
    delay: Duration,
}

impl Out {
    fn new(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: vec![("content-type".into(), content_type.into())],
            body: body.into(),
            declared: None,
            delay: Duration::ZERO,
        }
    }
    fn json(status: u16, body: &str) -> Self {
        Self::new(status, "application/json", body)
    }
    fn status(status: u16) -> Self {
        Self::new(status, "text/plain", "")
    }
    fn ocs(data: &str) -> Self {
        Self::json(
            200,
            &format!(r#"{{"ocs":{{"meta":{{"status":"ok","statuscode":200}},"data":{data}}}}}"#),
        )
    }
    fn declared(mut self, n: usize) -> Self {
        self.declared = Some(n);
        self
    }
    fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }
    fn after(mut self, d: Duration) -> Self {
        self.delay = d;
        self
    }
}

type Handler = Arc<dyn Fn(&Rq) -> Out + Send + Sync>;

struct Raw {
    port: u16,
    routes: Arc<Mutex<Vec<(String, String, Handler)>>>,
    requests: Arc<Mutex<Vec<Rq>>>,
    done: Arc<AtomicBool>,
}

fn read_request(s: &mut TcpStream) -> Option<Rq> {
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
    let (method, target) = (first.next()?.to_string(), first.next()?.to_string());
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let find = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    let mut body = Vec::new();
    if find("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
        loop {
            let mut line = Vec::new();
            while !line.ends_with(b"\r\n") {
                if s.read(&mut byte).ok()? == 0 {
                    return None;
                }
                line.push(byte[0]);
            }
            let size = usize::from_str_radix(String::from_utf8_lossy(&line).trim(), 16).ok()?;
            if size == 0 {
                let mut end = [0u8; 2];
                let _ = s.read_exact(&mut end);
                break;
            }
            let mut chunk = vec![0; size + 2];
            s.read_exact(&mut chunk).ok()?;
            body.extend_from_slice(&chunk[..size]);
        }
    } else if let Some(n) = find("content-length").and_then(|v| v.parse::<usize>().ok()) {
        body = vec![0; n];
        // (A client that gives up half way leaves a short body.)
        let mut got = 0;
        while got < n {
            match s.read(&mut body[got..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => got += k,
            }
        }
        body.truncate(got);
    }
    Some(Rq {
        method,
        target,
        headers,
        body,
    })
}

impl Raw {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes: Arc<Mutex<Vec<(String, String, Handler)>>> = Arc::default();
        let requests: Arc<Mutex<Vec<Rq>>> = Arc::default();
        let done = Arc::new(AtomicBool::new(false));
        let (r, q, d) = (routes.clone(), requests.clone(), done.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if d.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(mut s) = conn else { continue };
                let (r, q) = (r.clone(), q.clone());
                std::thread::spawn(move || {
                    let Some(req) = read_request(&mut s) else {
                        return;
                    };
                    q.lock().unwrap().push(req.clone());
                    let handler = r
                        .lock()
                        .unwrap()
                        .iter()
                        .rev()
                        .find(|(m, p, _)| *m == req.method && req.path().starts_with(p.as_str()))
                        .map(|(_, _, h)| h.clone());
                    let out = handler.map_or_else(|| Out::status(404), |h| h(&req));
                    std::thread::sleep(out.delay);
                    let mut head = format!(
                        "HTTP/1.1 {} X\r\ncontent-length: {}\r\nconnection: close\r\n",
                        out.status,
                        out.declared.unwrap_or(out.body.len())
                    );
                    for (k, v) in &out.headers {
                        head.push_str(&format!("{k}: {v}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = s.write_all(head.as_bytes());
                    if req.method != "HEAD" {
                        let _ = s.write_all(&out.body);
                    }
                    let _ = s.flush();
                });
            }
        });
        Self {
            port,
            routes,
            requests,
            done,
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn on(&self, method: &str, prefix: &str, f: impl Fn(&Rq) -> Out + Send + Sync + 'static) {
        self.routes
            .lock()
            .unwrap()
            .push((method.into(), prefix.into(), Arc::new(f)));
    }

    fn reply(&self, method: &str, prefix: &str, out: Out) {
        self.on(method, prefix, move |_| out.clone());
    }

    fn requests(&self) -> Vec<Rq> {
        self.requests.lock().unwrap().clone()
    }

    fn requests_to(&self, method: &str, prefix: &str) -> Vec<Rq> {
        self.requests()
            .into_iter()
            .filter(|r| r.method == method && r.path().starts_with(prefix))
            .collect()
    }

    /// What a Talk server does for an upload into `/Talk`: capabilities, the
    /// folder, a name that is free, the file, the share.
    fn talk_accepts_uploads(&self) {
        self.reply(
            "GET",
            "/ocs/v2.php/cloud/capabilities",
            Out::ocs(r#"{"capabilities":{"spreed":{"config":{"attachments":{"allowed":true,"folder":"/Talk"}}}}}"#),
        );
        self.reply("MKCOL", "/remote.php/dav/files/alice/", Out::status(201));
        self.reply("HEAD", "/remote.php/dav/files/alice/", Out::status(404));
        self.reply("PUT", "/remote.php/dav/files/alice/", Out::status(201));
        self.reply(
            "POST",
            "/ocs/v2.php/apps/files_sharing/api/v1/shares",
            Out::ocs(r#"{"id":"7"}"#),
        );
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

struct TmpDir(PathBuf);

impl TmpDir {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "whinchat-talk-att-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A backend signed in as `alice` on `raw`, with a state folder (so it has
/// a staging folder).
fn backend(raw: &Raw, dir: &TmpDir) -> (TalkBackend, AccountId) {
    let secrets = Arc::new(MemoryStore::default());
    secrets
        .set(
            &serde_json::to_string(&Stored {
                server: Server::parse(&raw.url(), LAX).unwrap().as_str().to_string(),
                user: "alice".into(),
                display_name: "Demo alice".into(),
                work: false,
                app_password: Secret::new("APP-SECRET"),
            })
            .unwrap(),
        )
        .unwrap();
    let env = Env {
        secrets,
        state_dir: Some(dir.0.clone()),
        extra_roots: Vec::new(),
        direct: true,
        timing: Timing::default(),
    };
    (
        TalkBackend::build("p1", env, Some(&raw.url()), LAX).unwrap(),
        AccountId("alice".into()),
    )
}

fn room() -> ConversationId {
    ConversationId(ROOM.into())
}

async fn collect(
    stream: BoxStream<'static, Result<AttachmentChunk>>,
) -> (Vec<AttachmentChunk>, Option<whinchat_protocol::Error>) {
    let mut stream = stream;
    let mut chunks = Vec::new();
    while let Some(item) = stream.next().await {
        match item {
            Ok(c) => chunks.push(c),
            Err(e) => return (chunks, Some(e)),
        }
    }
    (chunks, None)
}

fn joined(chunks: &[AttachmentChunk]) -> Vec<u8> {
    let mut out = Vec::new();
    for c in chunks {
        assert_eq!(c.offset, out.len() as u64);
        assert!(c.data.len() <= CHUNK_BYTES);
        out.extend_from_slice(&c.data);
    }
    out
}

fn png(len: usize) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    v.resize(len, 7);
    v
}

fn chat_message(params: serde_json::Value, text: &str) -> ChatMessage {
    serde_json::from_value(json!({
        "id": 5, "token": ROOM, "actorType": "users", "actorId": "bob",
        "actorDisplayName": "Demo bob", "timestamp": 1_700_000_000,
        "message": text, "messageParameters": params, "messageType": "comment"
    }))
    .unwrap()
}

fn file_param(id: &str, name: &str, path: &str, size: u64, mime: &str) -> serde_json::Value {
    json!({"type": "file", "id": id, "name": name, "path": path, "size": size,
           "mimetype": mime, "preview-available": "yes", "link": "https://elsewhere.invalid/f/1"})
}

/// The attachment of a message with one file.
fn one(name: &str, path: &str, size: u64, mime: &str) -> Attachment {
    let m = chat_message(
        json!({"file": file_param("42", name, path, size, mime)}),
        "{file}",
    );
    infos(&m).remove(0)
}

fn upload(name: &str, source: AttachmentSource, size: u64) -> AttachmentUpload {
    AttachmentUpload {
        voice: None,
        name: name.into(),
        mime: "text/plain".into(),
        size,
        bytes_source: source,
    }
}

fn staged(b: &TalkBackend, name: &str, bytes: &[u8]) -> String {
    let p = b.staging_dir().unwrap().join(name);
    std::fs::write(&p, bytes).unwrap();
    p.to_string_lossy().into_owned()
}

// --- Listing ---------------------------------------------------------------

#[test]
fn a_message_lists_its_files_without_fetching_anything() {
    let a = one("plan.png", "Talk/plan.png", 1234, "image/png");
    assert_eq!(
        (a.name.as_str(), a.mime.as_str(), a.size, a.kind),
        ("plan.png", "image/png", Some(1234), AttachmentKind::Image)
    );
    assert!(a.thumbnail_available);
    // The message carries the info and the sanitised names.
    let m = chat_message(
        json!({"file": file_param("42", "../../etc/pass\u{202E}wd", "Talk/x", 5, "text/plain")}),
        "see {file}",
    );
    let out = crate::talk::message_from(&m, ROOM, "alice");
    assert_eq!(out.attachments, ["_.._etc_passwd"]);
    assert_eq!(out.attachment_info[0].name, "_.._etc_passwd");
    assert_eq!(out.text, "see _.._etc_passwd");
    // No file, a deleted message, a file without an id, a text parameter.
    assert!(infos(&chat_message(json!([]), "hello")).is_empty());
    let mut deleted = chat_message(
        json!({"file": file_param("1", "a", "Talk/a", 1, "x/y")}),
        "{file}",
    );
    deleted.message_type = "comment_deleted".into();
    assert!(infos(&deleted).is_empty());
    assert!(
        infos(&chat_message(
            json!({"file": {"type": "file", "name": "a"}}),
            "{file}"
        ))
        .is_empty()
    );
    assert!(
        infos(&chat_message(
            json!({"file": {"type": "user", "id": "1", "name": "a"}}),
            "{file}"
        ))
        .is_empty()
    );
    // A size written as text and an id written as a number are read.
    let m = chat_message(
        json!({"file": {"type": "file", "id": 9, "name": "a.txt", "path": "Talk/a.txt", "size": "77"}}),
        "{file}",
    );
    let a = &infos(&m)[0];
    assert_eq!(a.size, Some(77));
    assert!(!a.thumbnail_available);
    // Two files in one text keep the order of the text.
    let m = chat_message(
        json!({"b": file_param("2", "b.txt", "Talk/b.txt", 1, "text/plain"),
               "a": file_param("1", "a.txt", "Talk/a.txt", 1, "text/plain")}),
        "{b} then {a}",
    );
    let names: Vec<_> = infos(&m).into_iter().map(|a| a.name).collect();
    assert_eq!(names, ["b.txt", "a.txt"]);
}

#[test]
fn ids_from_outside_are_read_strictly() {
    let good = Target {
        i: "42".into(),
        p: "Talk/a b.png".into(),
        m: "image/png".into(),
        s: Some(3),
        n: "a b.png".into(),
    };
    assert_eq!(Target::parse(&good.id()).unwrap(), good);
    let make = |t: serde_json::Value| {
        AttachmentId(format!(
            "{ID_PREFIX}{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(t.to_string())
        ))
    };
    for bad in [
        AttachmentId(String::new()),
        AttachmentId("d1:".into()),
        AttachmentId("d2:e30".into()),
        AttachmentId("d1:***".into()),
        AttachmentId("d1:e30".into()), // {}
        make(json!({"i": "42", "p": "../etc/passwd"})),
        make(json!({"i": "42", "p": "Talk/../../x"})),
        make(json!({"i": "42", "p": ""})),
        make(json!({"i": "42", "p": "/"})),
        make(json!({"i": "4 2", "p": "Talk/a"})),
        make(json!({"i": "", "p": "Talk/a"})),
        make(json!({"i": "42&x=1", "p": "Talk/a"})),
        make(json!({"i": "42", "p": "Talk/a\nb"})),
        make(json!({"i": "42", "p": "Talk\\a"})),
        make(json!({"i": "42", "p": "Talk/a", "m": "x".repeat(200)})),
    ] {
        assert_eq!(
            Target::parse(&bad).unwrap_err().kind(),
            ErrorKind::NotFound,
            "{bad:?}"
        );
    }
}

#[test]
fn paths_are_encoded_and_never_climb() {
    assert_eq!(
        enc_path("Talk/a b#c?.png").as_deref(),
        Some("Talk/a%20b%23c%3F.png")
    );
    assert_eq!(enc_path("/Talk//x/").as_deref(), Some("Talk/x"));
    assert_eq!(
        enc_path("日本/é").as_deref(),
        Some("%E6%97%A5%E6%9C%AC/%C3%A9")
    );
    for bad in [
        "",
        "/",
        "..",
        "a/../b",
        "./a",
        "a/.",
        "a\\b",
        "a\u{0}b",
        &"x".repeat(300),
    ] {
        assert_eq!(enc_path(bad), None, "{bad:?}");
    }
    assert_eq!(enc("a@b/c"), "a%40b%2Fc");
}

// --- Downloading -----------------------------------------------------------

#[tokio::test]
async fn a_download_comes_in_numbered_chunks_with_the_app_password() {
    let raw = Raw::start();
    let body = png(300_000);
    let sent = body.clone();
    raw.on("GET", "/remote.php/dav/files/alice/", move |_| {
        Out::new(200, "image/png", sent.clone())
    });
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let a = one("pic one.png", "Talk/pic one.png", 300_000, "image/png");
    let s = b
        .fetch_attachment(&acc, &room(), &a.id, u64::MAX)
        .await
        .unwrap();
    let (chunks, err) = collect(s).await;
    assert!(err.is_none());
    assert_eq!(joined(&chunks), body);
    assert!(chunks.len() >= 5);
    let req = &raw.requests()[0];
    assert_eq!(req.path(), "/remote.php/dav/files/alice/Talk/pic%20one.png");
    let auth = req.header("authorization").unwrap();
    assert!(auth.starts_with("Basic "));
    assert_eq!(req.header("ocs-apirequest"), Some("true"));
}

#[tokio::test]
async fn listing_and_building_an_id_make_no_request() {
    let raw = Raw::start();
    let a = one("a.png", "Talk/a.png", 1, "image/png");
    let _ = a.id;
    assert!(raw.requests().is_empty());
}

#[tokio::test]
async fn a_file_above_the_limit_is_refused_before_the_request_or_before_the_first_byte() {
    let raw = Raw::start();
    raw.reply(
        "GET",
        "/remote.php/dav/files/alice/",
        Out::new(200, "image/png", png(10_000)),
    );
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    // The message announces 200 bytes; the caller allows 100: no request.
    let a = one("a.png", "Talk/a.png", 200, "image/png");
    let e = b
        .fetch_attachment(&acc, &room(), &a.id, 100)
        .await
        .err()
        .unwrap();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    assert!(raw.requests().is_empty());
    // The message announces little, the server's header says 10 000.
    let small = one("a.png", "Talk/a.png", 5, "image/png");
    let e = b
        .fetch_attachment(&acc, &room(), &small.id, 9_999)
        .await
        .err()
        .unwrap();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    // The backend's own ceiling holds whatever the caller says.
    let huge = one("a.png", "Talk/a.png", MAX_ATTACHMENT_BYTES + 1, "image/png");
    let e = b
        .fetch_attachment(&acc, &room(), &huge.id, u64::MAX)
        .await
        .err()
        .unwrap();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    // Exactly at the limit it comes.
    let s = b
        .fetch_attachment(&acc, &room(), &small.id, 10_000)
        .await
        .unwrap();
    assert_eq!(joined(&collect(s).await.0).len(), 10_000);
}

#[tokio::test]
async fn a_truncated_transfer_is_an_error_not_a_short_file() {
    let raw = Raw::start();
    // The server announces 200 000 bytes and sends 70 000.
    raw.reply(
        "GET",
        "/remote.php/dav/files/alice/",
        Out::new(200, "image/png", png(70_000)).declared(200_000),
    );
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let a = one("a.png", "Talk/a.png", 200_000, "image/png");
    let s = b
        .fetch_attachment(&acc, &room(), &a.id, u64::MAX)
        .await
        .unwrap();
    let (chunks, err) = collect(s).await;
    let e = err.expect("an error ends the stream");
    assert!(e.is_retryable(), "{e}");
    assert!(joined(&chunks).len() < 200_000);
}

#[tokio::test]
async fn a_type_the_content_does_not_have_is_refused_without_a_byte_of_it() {
    let raw = Raw::start();
    raw.reply(
        "GET",
        "/remote.php/dav/files/alice/",
        Out::new(200, "image/png", "<!DOCTYPE html><script>steal()</script>"),
    );
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let a = one("a.png", "Talk/a.png", 39, "image/png");
    let s = b
        .fetch_attachment(&acc, &room(), &a.id, u64::MAX)
        .await
        .unwrap();
    let (chunks, err) = collect(s).await;
    assert!(chunks.is_empty());
    assert_eq!(err.unwrap().kind(), ErrorKind::InvalidInput);
    // A message that lies about the type (HTML sent as a PNG) with a server
    // that says nothing: the message's claim is held against the bytes.
    raw.reply(
        "GET",
        "/remote.php/dav/files/alice/",
        Out::new(
            200,
            "application/octet-stream",
            "MZ\u{90}\0\u{3}\0\0\0\u{4}\0\0\0 and then some more bytes",
        ),
    );
    let s = b
        .fetch_attachment(&acc, &room(), &a.id, u64::MAX)
        .await
        .unwrap();
    assert_eq!(collect(s).await.1.unwrap().kind(), ErrorKind::InvalidInput);
}

#[tokio::test]
async fn service_errors_map_to_error_kinds_without_their_body() {
    let raw = Raw::start();
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let a = one("a.png", "Talk/a.png", 1, "image/png");
    for (status, kind) in [
        (401, ErrorKind::SessionExpired),
        (403, ErrorKind::PermissionDenied),
        (404, ErrorKind::NotFound),
        (413, ErrorKind::InvalidInput),
        (429, ErrorKind::RateLimited),
        (507, ErrorKind::Service),
        (503, ErrorKind::Network),
    ] {
        raw.reply(
            "GET",
            "/remote.php/dav/files/alice/",
            Out::new(status, "text/plain", "secret body 123"),
        );
        let e = b
            .fetch_attachment(&acc, &room(), &a.id, 100)
            .await
            .err()
            .unwrap();
        assert_eq!(e.kind(), kind, "{status}");
        assert!(!e.message().contains("secret"), "{}", e.message());
    }
}

#[tokio::test]
async fn a_redirect_to_another_host_is_not_followed() {
    let elsewhere = Raw::start();
    elsewhere.reply("GET", "/", Out::new(200, "image/png", png(100)));
    let raw = Raw::start();
    let target = format!("{}/steal", elsewhere.url());
    raw.reply(
        "GET",
        "/remote.php/dav/files/alice/",
        Out::status(302).header("location", &target),
    );
    raw.reply(
        "GET",
        "/index.php/core/preview",
        Out::status(307).header("location", &target),
    );
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let a = one("a.png", "Talk/a.png", 100, "image/png");
    assert!(
        b.fetch_attachment(&acc, &room(), &a.id, 1000)
            .await
            .is_err()
    );
    assert!(b.fetch_thumbnail(&acc, &room(), &a.id, 1000).await.is_err());
    // A redirected upload is no upload either, and the password stays home.
    raw.talk_accepts_uploads();
    raw.reply(
        "PUT",
        "/remote.php/dav/files/alice/",
        Out::status(307).header("location", &target),
    );
    let up = upload("a.txt", AttachmentSource::Inline(b"hi".to_vec()), 2);
    assert!(b.send_attachment(&acc, &room(), &up).await.is_err());
    assert!(
        elsewhere.requests().is_empty(),
        "nothing went to the other host"
    );
}

#[tokio::test]
async fn a_thumbnail_comes_from_the_preview_endpoint_and_must_be_a_bitmap() {
    let raw = Raw::start();
    raw.reply(
        "GET",
        "/index.php/core/preview",
        Out::new(200, "image/png", png(2_000)),
    );
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let a = one("a.png", "Talk/a.png", 100_000_000, "image/png");
    let s = b
        .fetch_thumbnail(&acc, &room(), &a.id, u64::MAX)
        .await
        .unwrap();
    assert_eq!(joined(&collect(s).await.0), png(2_000));
    let req = &raw.requests()[0];
    assert_eq!(req.path(), "/index.php/core/preview");
    assert_eq!(req.query("fileId").as_deref(), Some("42"));
    assert_eq!(req.query("forceIcon").as_deref(), Some("0"));
    assert_eq!(req.query("x").as_deref(), Some("384"));
    // The limit of the preview is its own, not the file's.
    let e = b
        .fetch_thumbnail(&acc, &room(), &a.id, 1_999)
        .await
        .err()
        .unwrap();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    // Not a picture, whatever the type says.
    for body in [
        "<svg xmlns='http://www.w3.org/2000/svg'/>",
        "<html>",
        "MZ\u{90}\0",
        "",
    ] {
        raw.reply(
            "GET",
            "/index.php/core/preview",
            Out::new(200, "image/png", body),
        );
        let s = b
            .fetch_thumbnail(&acc, &room(), &a.id, u64::MAX)
            .await
            .unwrap();
        let (chunks, err) = collect(s).await;
        assert!(chunks.is_empty());
        assert_eq!(err.unwrap().kind(), ErrorKind::InvalidInput);
    }
    raw.reply("GET", "/index.php/core/preview", Out::status(404));
    let e = b
        .fetch_thumbnail(&acc, &room(), &a.id, 1000)
        .await
        .err()
        .unwrap();
    assert_eq!(e.kind(), ErrorKind::NotFound);
}

#[tokio::test]
async fn the_switch_and_the_account_gate_every_call() {
    let raw = Raw::start();
    raw.talk_accepts_uploads();
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let a = one("a.png", "Talk/a.png", 1, "image/png");
    let up = upload("a.txt", AttachmentSource::Inline(b"x".to_vec()), 1);
    let other = AccountId("mallory".into());
    assert_eq!(
        b.fetch_attachment(&other, &room(), &a.id, 9)
            .await
            .err()
            .unwrap()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        b.fetch_thumbnail(&other, &room(), &a.id, 9)
            .await
            .err()
            .unwrap()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        b.send_attachment(&other, &room(), &up)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    b.set_privacy(
        &acc,
        &PrivacySettings {
            disabled_features: ["attachments".to_string()].into(),
            ..PrivacySettings::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        b.fetch_attachment(&acc, &room(), &a.id, 9)
            .await
            .err()
            .unwrap()
            .kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        b.fetch_thumbnail(&acc, &room(), &a.id, 9)
            .await
            .err()
            .unwrap()
            .kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        b.send_attachment(&acc, &room(), &up)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::PermissionDenied
    );
    assert!(raw.requests().is_empty());
}

// --- Sending ---------------------------------------------------------------

#[tokio::test]
async fn a_small_file_goes_up_into_the_talk_folder_and_is_shared_into_the_room() {
    let raw = Raw::start();
    raw.talk_accepts_uploads();
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let up = upload(
        "my plan.txt",
        AttachmentSource::Inline(b"hello".to_vec()),
        5,
    );
    b.send_attachment(&acc, &room(), &up).await.unwrap();
    let put = raw.requests_to("PUT", "/remote.php/dav/files/alice/");
    assert_eq!(put.len(), 1);
    assert_eq!(
        put[0].path(),
        "/remote.php/dav/files/alice/Talk/my%20plan.txt"
    );
    assert_eq!(put[0].body, b"hello");
    assert_eq!(put[0].header("content-length"), Some("5"));
    assert_eq!(put[0].header("if-none-match"), Some("*"));
    assert!(
        put[0]
            .header("authorization")
            .unwrap()
            .starts_with("Basic ")
    );
    assert_eq!(
        raw.requests_to("MKCOL", "/remote.php/dav/files/alice/Talk")
            .len(),
        1
    );
    let share = &raw.requests_to("POST", "/ocs/v2.php/apps/files_sharing/api/v1/shares")[0];
    assert_eq!(share.form("shareType").as_deref(), Some("10"));
    assert_eq!(share.form("shareWith").as_deref(), Some(ROOM));
    assert_eq!(share.form("path").as_deref(), Some("%2FTalk%2Fmy+plan.txt"));
    assert_eq!(share.form("referenceId").unwrap().len(), 32);
    assert_eq!(share.header("ocs-apirequest"), Some("true"));
}

#[tokio::test]
async fn a_large_file_is_read_from_the_staging_folder_a_piece_at_a_time() {
    let raw = Raw::start();
    raw.talk_accepts_uploads();
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let data: Vec<u8> = (0..3 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    let path = staged(&b, "big.bin", &data);
    let up = upload("big.bin", AttachmentSource::Path(path), data.len() as u64);
    b.send_attachment(&acc, &room(), &up).await.unwrap();
    let put = &raw.requests_to("PUT", "/remote.php/dav/files/alice/")[0];
    assert_eq!(put.body, data);
    assert_eq!(put.header("content-length"), Some("3145728"));
    // The same through a relative path.
    std::fs::write(b.staging_dir().unwrap().join("rel.txt"), b"rel").unwrap();
    let up = upload("rel.txt", AttachmentSource::Path("rel.txt".into()), 3);
    b.send_attachment(&acc, &room(), &up).await.unwrap();
}

#[tokio::test]
async fn the_limit_and_the_declared_size_are_checked_before_any_request() {
    let raw = Raw::start();
    raw.talk_accepts_uploads();
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    // Above the limit, though the file is not even there.
    let up = upload(
        "x.bin",
        AttachmentSource::Path("/nonexistent/x".into()),
        MAX_ATTACHMENT_BYTES + 1,
    );
    assert_eq!(
        b.send_attachment(&acc, &room(), &up)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    // An inline buffer of the wrong size, or above 1 MiB.
    for (bytes, size) in [
        (vec![1u8; 3], 5u64),
        (vec![1; 5], 3),
        (vec![1; MAX_INLINE_BYTES + 1], (MAX_INLINE_BYTES + 1) as u64),
    ] {
        let up = upload("a.txt", AttachmentSource::Inline(bytes), size);
        assert_eq!(
            b.send_attachment(&acc, &room(), &up)
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
    }
    // A file that is not the announced size.
    let path = staged(&b, "differs.txt", b"12345");
    let up = upload("a.txt", AttachmentSource::Path(path), 4);
    assert_eq!(
        b.send_attachment(&acc, &room(), &up)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    // A room token that is no token.
    let up = upload("a.txt", AttachmentSource::Inline(vec![1]), 1);
    let bad = ConversationId("../x".into());
    assert_eq!(
        b.send_attachment(&acc, &bad, &up).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(raw.requests().is_empty(), "no request was made");
}

#[tokio::test]
async fn a_source_that_changes_size_while_it_goes_up_fails_the_upload() {
    let raw = Raw::start();
    raw.talk_accepts_uploads();
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let s = b.inner.session_for(&acc).await.unwrap();
    // The size was 5 when it was checked; now the file holds 8 (grew) or 2.
    for content in [&b"12345678"[..], b"12"] {
        let path = std::fs::canonicalize(staged(&b, "changing.bin", content)).unwrap();
        let source = Source::File(path, 5);
        let e = b
            .inner
            .put(&s, "Talk", "changing.bin", &source, 5)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{content:?}");
    }
}

#[tokio::test]
async fn only_files_inside_the_staging_folder_are_read() {
    let raw = Raw::start();
    raw.talk_accepts_uploads();
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let staging = b.staging_dir().unwrap();
    let outside = dir.0.join("outside-secret.txt");
    std::fs::write(&outside, b"secret").unwrap();
    #[cfg(unix)]
    let link = {
        let link = staging.join("link-out.txt");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        link
    };
    let mut paths = vec![
        outside.to_string_lossy().into_owned(),
        "../../outside-secret.txt".to_string(),
        "/etc/hostname".to_string(),
        format!("{}/../../outside-secret.txt", staging.display()),
    ];
    #[cfg(unix)]
    paths.push(link.to_string_lossy().into_owned());
    for p in paths {
        let up = upload("a.txt", AttachmentSource::Path(p.clone()), 6);
        let e = b.send_attachment(&acc, &room(), &up).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::PermissionDenied, "{p}");
        assert!(!e.message().contains("secret"));
    }
    let up = upload("a.txt", AttachmentSource::Path("missing.txt".into()), 1);
    assert_eq!(
        b.send_attachment(&acc, &room(), &up)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    let up = upload(
        "a.txt",
        AttachmentSource::Path(staging.to_string_lossy().into_owned()),
        1,
    );
    assert_eq!(
        b.send_attachment(&acc, &room(), &up)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert!(raw.requests().is_empty());

    // A backend without any state folder has no staging folder at all.
    let secrets = Arc::new(MemoryStore::default());
    let nodir = TalkBackend::build(
        "p2",
        Env {
            secrets,
            state_dir: None,
            extra_roots: Vec::new(),
            direct: true,
            timing: Timing::default(),
        },
        Some(&raw.url()),
        LAX,
    )
    .unwrap();
    assert_eq!(
        nodir.staging_dir().unwrap_err().kind(),
        ErrorKind::Unsupported
    );
}

#[tokio::test]
async fn hostile_names_never_reach_the_address() {
    let raw = Raw::start();
    raw.talk_accepts_uploads();
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    for (name, want) in [
        ("../../etc/passwd", "_.._etc_passwd"),
        ("a\u{202E}b.txt", "ab.txt"),
        ("CON.txt", "_CON.txt"),
        ("a?b#c.txt", "a_b%23c.txt"),
        ("", "file"),
    ] {
        let up = upload(name, AttachmentSource::Inline(vec![1]), 1);
        b.send_attachment(&acc, &room(), &up).await.unwrap();
        let put = raw
            .requests_to("PUT", "/remote.php/dav/files/alice/")
            .pop()
            .unwrap();
        assert_eq!(
            put.path(),
            format!("/remote.php/dav/files/alice/Talk/{want}"),
            "{name:?}"
        );
    }
}

#[tokio::test]
async fn a_name_that_is_taken_gets_a_number() {
    let raw = Raw::start();
    raw.talk_accepts_uploads();
    // a.txt and "a (2).txt" exist; the first PUT for a free name is refused
    // once (someone else was quicker).
    raw.on("HEAD", "/remote.php/dav/files/alice/", |r| {
        if r.path().ends_with("/a.txt") || r.path().ends_with("/a%20%282%29.txt") {
            Out::status(200)
        } else {
            Out::status(404)
        }
    });
    let refused = Arc::new(AtomicBool::new(false));
    let flag = refused.clone();
    raw.on("PUT", "/remote.php/dav/files/alice/", move |r| {
        if r.path().ends_with("/a%20%283%29.txt") && !flag.swap(true, Ordering::SeqCst) {
            Out::status(412)
        } else {
            Out::status(201)
        }
    });
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let up = upload("a.txt", AttachmentSource::Inline(b"x".to_vec()), 1);
    b.send_attachment(&acc, &room(), &up).await.unwrap();
    let puts: Vec<_> = raw
        .requests_to("PUT", "/remote.php/dav/files/alice/")
        .into_iter()
        .map(|r| r.path().rsplit('/').next().unwrap().to_string())
        .collect();
    assert_eq!(puts, ["a%20%283%29.txt", "a%20%284%29.txt"]);
    let share = &raw.requests_to("POST", "/ocs/v2.php/apps/files_sharing/api/v1/shares")[0];
    assert_eq!(
        share.form("path").as_deref(),
        Some("%2FTalk%2Fa+%284%29.txt")
    );
}

#[tokio::test]
async fn the_folder_comes_from_the_capabilities_and_talk_can_say_no() {
    let raw = Raw::start();
    raw.talk_accepts_uploads();
    raw.reply(
        "GET",
        "/ocs/v2.php/cloud/capabilities",
        Out::ocs(r#"{"capabilities":{"spreed":{"config":{"attachments":{"allowed":true,"folder":"/My Files/Chat"}}}}}"#),
    );
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let up = upload("a.txt", AttachmentSource::Inline(b"x".to_vec()), 1);
    b.send_attachment(&acc, &room(), &up).await.unwrap();
    let made: Vec<_> = raw
        .requests_to("MKCOL", "/")
        .into_iter()
        .map(|r| r.path().to_string())
        .collect();
    assert_eq!(
        made,
        [
            "/remote.php/dav/files/alice/My%20Files",
            "/remote.php/dav/files/alice/My%20Files/Chat"
        ]
    );
    assert_eq!(
        raw.requests_to("PUT", "/").last().unwrap().path(),
        "/remote.php/dav/files/alice/My%20Files/Chat/a.txt"
    );
    // A folder that would climb is not used; the default is.
    raw.reply(
        "GET",
        "/ocs/v2.php/cloud/capabilities",
        Out::ocs(r#"{"capabilities":{"spreed":{"config":{"attachments":{"allowed":true,"folder":"/../../x"}}}}}"#),
    );
    b.send_attachment(&acc, &room(), &up).await.unwrap();
    assert!(
        raw.requests_to("PUT", "/")
            .last()
            .unwrap()
            .path()
            .ends_with("/alice/Talk/a.txt")
    );
    // Talk without file shares.
    raw.reply(
        "GET",
        "/ocs/v2.php/cloud/capabilities",
        Out::ocs(r#"{"capabilities":{"spreed":{"config":{"attachments":{"allowed":false}}}}}"#),
    );
    let before = raw.requests().len();
    let e = b.send_attachment(&acc, &room(), &up).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    assert_eq!(
        raw.requests().len(),
        before + 1,
        "only the capabilities were asked"
    );
}

#[tokio::test]
async fn upload_errors_map_to_error_kinds() {
    let raw = Raw::start();
    raw.talk_accepts_uploads();
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let up = upload("a.txt", AttachmentSource::Inline(b"x".to_vec()), 1);
    for (status, kind) in [
        (403, ErrorKind::PermissionDenied),
        (404, ErrorKind::NotFound),
        (413, ErrorKind::InvalidInput),
        (507, ErrorKind::Service),
    ] {
        raw.reply(
            "PUT",
            "/remote.php/dav/files/alice/",
            Out::new(status, "text/plain", "body with ids"),
        );
        let e = b.send_attachment(&acc, &room(), &up).await.unwrap_err();
        assert_eq!(e.kind(), kind, "{status}");
        assert!(!e.message().contains("body with ids"));
    }
    // The share itself is refused (the room, the file).
    raw.reply("PUT", "/remote.php/dav/files/alice/", Out::status(201));
    for (status, kind) in [
        (403, ErrorKind::PermissionDenied),
        (404, ErrorKind::NotFound),
    ] {
        raw.reply(
            "POST",
            "/ocs/v2.php/apps/files_sharing/api/v1/shares",
            Out::status(status),
        );
        let e = b.send_attachment(&acc, &room(), &up).await.unwrap_err();
        assert_eq!(e.kind(), kind, "{status}");
    }
}

#[tokio::test]
async fn dropping_an_upload_stops_it_before_the_share() {
    let raw = Raw::start();
    raw.talk_accepts_uploads();
    // The server takes its time with the PUT; the caller gives up.
    raw.on("PUT", "/remote.php/dav/files/alice/", |_| {
        Out::status(201).after(Duration::from_secs(3))
    });
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    let up = upload("a.txt", AttachmentSource::Inline(b"x".to_vec()), 1);
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(
        Duration::from_millis(400),
        b.send_attachment(&acc, &room(), &up),
    )
    .await;
    assert!(result.is_err(), "still running");
    assert!(started.elapsed() < Duration::from_millis(2800));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        raw.requests_to("POST", "/ocs/v2.php/apps/files_sharing/api/v1/shares")
            .is_empty(),
        "a dropped upload shares nothing"
    );
}

#[test]
fn the_sheet_and_the_capabilities_name_attachments() {
    let raw = Raw::start();
    let dir = TmpDir::new();
    let (b, _) = backend(&raw, &dir);
    let caps = b.capabilities();
    assert!(caps.attachments);
    assert_eq!(caps.max_attachment_bytes, MAX_ATTACHMENT_BYTES);
    let sheet = b.data_sheet();
    let flow = sheet
        .flows
        .iter()
        .find(|f| f.feature == "attachments")
        .unwrap();
    assert!(flow.optional && !flow.third_party);
    assert_eq!(flow.hosts, ["127.0.0.1"]);
    assert!(
        flow.categories
            .contains(&whinchat_protocol::DataCategory::Files)
    );
}

// --- The shared contract of the backends -----------------------------------

#[tokio::test]
async fn the_backend_keeps_the_contract() {
    use whinchat_protocol::MessageId;
    use whinchat_protocol::contract::{self, Fixture};
    let raw = Raw::start();
    raw.talk_accepts_uploads();
    // (Registered last, so it answers before the one of the uploads.)
    raw.reply(
        "GET",
        "/ocs/v2.php/cloud/capabilities",
        Out::ocs(
            &json!({"capabilities": {"spreed": {
                "features": crate::actions_tests::ALL,
                "config": {"attachments": {"allowed": true, "folder": "/Talk"}},
            }}})
            .to_string(),
        ),
    );
    raw.reply("GET", "/ocs/v2.php/apps/spreed/api/v4/room", Out::ocs("[]"));
    let chat = format!("/ocs/v2.php/apps/spreed/api/v1/chat/{ROOM}");
    raw.reply(
        "GET",
        &chat,
        Out::ocs(&format!(
            r#"[{{"id":9,"token":"{ROOM}","actorType":"users","actorId":"alice","actorDisplayName":"Demo alice","timestamp":1700000000,"message":"x","messageParameters":[],"messageType":"comment"}}]"#
        )),
    );
    raw.reply("POST", &chat, Out::json(201, "{}"));
    raw.reply("PUT", &chat, Out::json(200, "{}"));
    raw.reply("DELETE", &chat, Out::json(200, "{}"));
    let file = png(300);
    raw.reply(
        "GET",
        "/remote.php/dav/files/alice/",
        Out::new(200, "image/png", file.clone()),
    );
    let dir = TmpDir::new();
    let (b, acc) = backend(&raw, &dir);
    // The server's capabilities decide the message actions: asked with the first list.
    b.conversations(&acc, 5).await.unwrap();
    let a = one("a.png", "Talk/a.png", file.len() as u64, "image/png");
    let requests = || raw.requests().len();
    contract::all(&Fixture {
        backend: &b,
        account: acc.clone(),
        conversation: room(),
        own_message: MessageId("9".into()),
        attachment: Some((a.id, file)),
        requests: Some(&requests),
    })
    .await;
}
