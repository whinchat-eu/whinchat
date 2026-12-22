// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The timing lines, with debug logging on for [`TARGET`], against the
//! local HTTPS test server.

use super::*;
use crate::test_support::{MockServer, Reply};
use std::io::Write;
use std::sync::{Arc, Mutex};

/// A log sink the test reads back.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Captured {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// Debug logging for [`TARGET`] on this thread, written to the returned sink.
///
/// A second dispatcher lives as long as the test binary: while only one is
/// registered, `tracing` computes the interest of a log line that is hit for
/// the first time from the default of the thread that hits it, so a parallel
/// test without a subscriber could switch a line off for every thread.
fn capture(level: &str) -> (Captured, tracing::subscriber::DefaultGuard) {
    static SECOND: std::sync::LazyLock<tracing::Dispatch> = std::sync::LazyLock::new(|| {
        tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new())
    });
    std::sync::LazyLock::force(&SECOND);
    let sink = Captured::default();
    let writer = sink.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(level))
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    (sink, tracing::subscriber::set_default(subscriber))
}

#[tokio::test]
async fn timed_requests_are_logged_without_their_query() {
    let (log, _guard) = capture("ost_net=debug");
    assert!(timing());
    let server = MockServer::start();
    server.on("GET", "https://graph.microsoft.com/v1.0/me", |_| {
        Reply::json(200, serde_json::json!({"id": "me"}))
    });
    let before = connections();
    let resp = crate::auth::token_hosts::http_client()
        .get("https://graph.microsoft.com/v1.0/me/chats/19:secret@thread.v2/messages?token=SECRET")
        .send_timed()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert!(connections() > before, "the new connection was counted");
    let text = log.text();
    assert!(
        text.contains("GET graph.microsoft.com/v1.0/me/chats/…/messages"),
        "{text}"
    );
    assert!(text.contains("status=200"), "{text}");
    // (Not asserted: the line of the new connection. The pool of the shared client may hand
    // out a connection that a test running at the same time opened.)
    assert!(
        !text.contains("SECRET") && !text.contains("secret@"),
        "{text}"
    );
}

#[tokio::test]
async fn a_failed_request_is_logged_as_failed() {
    let (log, _guard) = capture("ost_net=debug");
    // Nothing listens on the discard port: the connection is refused.
    let err = crate::auth::token_hosts::http_client()
        .get("https://127.0.0.1:9/x?token=SECRET")
        .send_timed()
        .await
        .unwrap_err();
    assert!(!err.is_timeout());
    let text = log.text();
    assert!(text.contains("GET 127.0.0.1/x failed"), "{text}");
    assert!(text.contains("timeout=false"), "{text}");
    assert!(text.contains("connection failed"), "{text}");
    assert!(!text.contains("SECRET"), "{text}");
}

#[tokio::test]
async fn an_unbuildable_request_is_an_error_before_anything_is_logged() {
    let (log, _guard) = capture("ost_net=debug");
    let err = reqwest::Client::new()
        .get("not a url")
        .send_timed()
        .await
        .unwrap_err();
    assert!(err.is_builder());
    assert!(!log.text().contains("failed"));
}

#[tokio::test]
async fn timed_futures_log_how_long_they_took_only_when_timing_is_on() {
    let (log, guard) = capture("ost_net=debug");
    assert_eq!(timed("token minted for scope-x", async { 7 }).await, 7);
    assert!(log.text().contains("token minted for scope-x"));
    assert!(log.text().contains("ms="));
    drop(guard);

    let (quiet, _guard) = capture("warn");
    assert!(!timing());
    assert_eq!(timed("not logged", async { 8 }).await, 8);
    assert!(quiet.text().is_empty());
}

#[tokio::test]
async fn without_timing_a_request_is_just_sent() {
    let (log, _guard) = capture("warn");
    let server = MockServer::start();
    server.on("GET", "https://teams.microsoft.com/x", |_| {
        Reply::text(204, "")
    });
    let resp = crate::auth::token_hosts::http_client()
        .get("https://teams.microsoft.com/x")
        .send_timed()
        .await
        .unwrap();
    assert_eq!(resp.status(), 204);
    assert!(log.text().is_empty());
}
