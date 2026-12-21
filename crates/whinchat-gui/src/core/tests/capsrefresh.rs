//! A backend behind IPC reports a snapshot of its capabilities: nothing before the first
//! connection, the handshake's afterwards. The core asks again where it matters.

use serde_json::Value;

use super::*;
use crate::core::SsoCommand;

#[tokio::test]
async fn sso_is_offered_by_a_backend_whose_capabilities_arrive_late() {
    let factory = FakeFactory::with_id(&[], "matrix");
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        f.caps.lock().unwrap().sso_sign_in = true;
        // As a process that has not connected yet.
        *f.caps_snapshot.lock().unwrap() = Some(Capabilities::default());
        f.sso_options.lock().unwrap().sso = true;
    }));
    let h = start("caps-sso-late", &factory);
    h.send(Command::Sso(SsoCommand::Discover {
        backend: "matrix".into(),
        server: "hs.example.invalid".into(),
    }));
    h.until("ready", |s| s.sso_json.contains(r#""state":"ready""#))
        .await;
}

#[tokio::test]
async fn capabilities_follow_the_backend_after_connecting_and_after_a_privacy_change() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        *f.caps.lock().unwrap() = Capabilities {
            replies: true,
            ..Capabilities::default()
        };
        *f.caps_snapshot.lock().unwrap() = Some(Capabilities::default());
    }));
    let h = start("caps-refresh", &factory);
    h.ready(&["p1"]).await;
    let caps = |h: &Harness| -> Value {
        serde_json::from_str(&h.core.messaging_view().caps_json).unwrap()
    };
    // Connected: what the host knows by now, not the snapshot of the handshake.
    until_ok("replies after connecting", || {
        caps(&h)["corp:p1"]["replies"] == true
    })
    .await;
    // The privacy settings change what the backend offers.
    let f = factory.fake("p1");
    f.caps.lock().unwrap().replies = false;
    h.send(Command::SetReadReceipts("corp:p1".into(), false));
    until_ok("replies after privacy", || {
        caps(&h)["corp:p1"]["replies"] == false
    })
    .await;
}
