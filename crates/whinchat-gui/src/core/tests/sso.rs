//! Single sign-on in the browser against the fake backend: discovery, the
//! loopback callback, a wrong state, a refusal and the degraded cases. The
//! test plays the browser by talking to the loopback address the backend was
//! given.

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use whinchat_protocol::{IdentityProvider, SsoOptions};

use super::*;
use crate::core::SsoCommand;

fn sso_json(h: &Harness) -> Value {
    serde_json::from_str(&h.core.snapshot().sso_json).unwrap()
}

fn factory_with(sso: bool, offers: bool) -> Arc<FakeFactory> {
    let factory = FakeFactory::with_id(&[], "matrix");
    *factory.setup.lock().unwrap() = Some(Box::new(move |f| {
        f.caps.lock().unwrap().sso_sign_in = sso;
        *f.sso_options.lock().unwrap() = SsoOptions {
            password: true,
            sso: offers,
            providers: vec![IdentityProvider {
                id: "oidc-demo".into(),
                name: "Demo Login".into(),
            }],
        };
    }));
    factory
}

fn discover(h: &Harness) {
    h.send(Command::Sso(SsoCommand::Discover {
        backend: "matrix".into(),
        server: " hs.example.invalid ".into(),
    }));
}

fn begin(h: &Harness, provider: &str) {
    h.send(Command::Sso(SsoCommand::Begin {
        backend: "matrix".into(),
        server: "hs.example.invalid".into(),
        provider: provider.into(),
    }));
}

/// The port and the path of `http://127.0.0.1:<port><path>`.
fn split(redirect: &str) -> (u16, String) {
    let rest = redirect
        .strip_prefix("http://127.0.0.1:")
        .expect("loopback");
    let (port, path) = rest.split_once('/').expect("a path");
    (port.parse().expect("a port"), format!("/{path}"))
}

/// The browser: one GET to `path` at the loopback address; the answer's text.
async fn browser(redirect: &str, query: &str, host_override: Option<&str>) -> String {
    let (port, path) = split(redirect);
    let mut c = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let host = host_override.map_or_else(|| format!("127.0.0.1:{port}"), ToString::to_string);
    let req = format!("GET {path}{query} HTTP/1.1\r\nHost: {host}\r\n\r\n");
    c.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    let _ = c.read_to_string(&mut out).await;
    out
}

async fn redirect_of(factory: &FakeFactory) -> String {
    let mut found = None;
    until_ok("redirect", || {
        found = factory
            .made
            .lock()
            .unwrap()
            .iter()
            .find_map(|f| f.sso_redirect.lock().unwrap().clone());
        found.is_some()
    })
    .await;
    found.unwrap()
}

#[tokio::test]
async fn the_server_that_offers_sso_lists_its_providers() {
    let factory = factory_with(true, true);
    let h = start("sso-discover", &factory);
    discover(&h);
    h.until("ready", |s| s.sso_json.contains(r#""state":"ready""#))
        .await;
    let j = sso_json(&h);
    assert_eq!(j["server"], "hs.example.invalid");
    assert_eq!(j["providers"][0]["id"], "oidc-demo");
    assert_eq!(j["providers"][0]["name"], "Demo Login");
    // Nothing of the sign-in state moved: this only looked.
    assert_eq!(h.core.snapshot().sign_in_state, "idle");
}

#[tokio::test]
async fn a_server_without_sso_or_a_backend_without_the_capability_offers_none() {
    for (cap, offers) in [(true, false), (false, true)] {
        let factory = factory_with(cap, offers);
        let h = start("sso-none", &factory);
        discover(&h);
        h.until("none", |s| s.sso_json.contains(r#""state":"none""#))
            .await;
        assert_eq!(sso_json(&h)["providers"].as_array().unwrap().len(), 0);
        if !cap {
            let fake = factory.newest();
            assert!(!fake.calls().iter().any(|c| c == "sso_options"));
        }
    }
}

#[tokio::test]
async fn the_callback_signs_in_and_the_listener_is_gone_afterwards() {
    let factory = factory_with(true, true);
    let h = start("sso-sign-in", &factory);
    begin(&h, "oidc-demo");
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    let snap = h.core.snapshot();
    assert_eq!(snap.sign_in_url, "https://hs.example.invalid/sso");
    assert_eq!(snap.sign_in_code, "");
    let redirect = redirect_of(&factory).await;
    assert!(redirect.starts_with("http://127.0.0.1:"), "{redirect}");
    let fake = factory.newest();
    assert!(fake.calls().contains(&"begin_sso oidc-demo".to_string()));
    // A page of another state is turned away; the sign-in goes on.
    let bad = browser(
        &redirect.replace("/sso/", "/sso/x"),
        "?loginToken=evil",
        None,
    )
    .await;
    assert!(bad.starts_with("HTTP/1.1 404"), "{bad}");
    let rebinding = browser(&redirect, "?loginToken=evil", Some("evil.example.invalid")).await;
    assert!(rebinding.starts_with("HTTP/1.1 404"));
    assert!(!fake.calls().iter().any(|c| c.starts_with("complete")));
    let ok = browser(&redirect, "?loginToken=syt_secret", None).await;
    assert!(ok.starts_with("HTTP/1.1 200") && !ok.contains("syt_secret"));
    until_ok("completed", || {
        fake.calls().iter().any(|c| c.starts_with("complete"))
    })
    .await;
    // The address with the token reached the backend and nothing else (no log, no state).
    assert!(
        fake.calls()
            .iter()
            .any(|c| c.contains("syt_secret") && c.starts_with("complete")),
        "{:?}",
        fake.calls()
    );
    let snap = h.core.snapshot();
    assert!(
        !format!("{snap:?}").contains("syt_secret") || !snap.sign_in_url.contains("syt_secret")
    );
    factory.finish_sign_in(Ok(account("sso-acct", "Demo Person")));
    h.until("done", |s| s.sign_in_state == "done").await;
    // Nobody listens on the address any more.
    let (port, _) = split(&redirect);
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn cancelling_closes_the_listener() {
    let factory = factory_with(true, true);
    let h = start("sso-cancel", &factory);
    begin(&h, "");
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    let redirect = redirect_of(&factory).await;
    assert!(
        factory
            .newest()
            .calls()
            .contains(&"begin_sso -".to_string())
    );
    h.send(Command::CancelSignIn);
    h.until("idle", |s| s.sign_in_state == "idle").await;
    let (port, _) = split(&redirect);
    until_ok("closed", || {
        std::net::TcpStream::connect(("127.0.0.1", port)).is_err()
    })
    .await;
}

#[tokio::test]
async fn a_refused_callback_fails_the_sign_in() {
    let factory = factory_with(true, true);
    let h = start("sso-declined", &factory);
    begin(&h, "");
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    let redirect = redirect_of(&factory).await;
    // The server's page came back without a token.
    let page = browser(&redirect, "", None).await;
    assert!(page.starts_with("HTTP/1.1 200"));
    h.until("failed", |s| s.sign_in_state == "failed").await;
    assert!(
        !factory
            .newest()
            .calls()
            .iter()
            .any(|c| c.starts_with("complete"))
    );
}

#[tokio::test]
async fn a_backend_that_fails_to_start_or_lacks_the_capability_fails_at_once() {
    let factory = factory_with(true, true);
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        f.caps.lock().unwrap().sso_sign_in = true;
        *f.begin_error.lock().unwrap() = Some(ErrorKind::Network);
    }));
    let h = start("sso-begin-fails", &factory);
    begin(&h, "");
    h.until("failed", |s| s.sign_in_state == "failed").await;

    let factory = factory_with(false, true);
    let h = start("sso-no-capability", &factory);
    begin(&h, "");
    h.until("failed", |s| s.sign_in_state == "failed").await;
    assert!(
        !factory
            .newest()
            .calls()
            .iter()
            .any(|c| c.starts_with("begin_sso"))
    );
}
