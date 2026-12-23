//! The network rules of calls in the hub: "hide my IP address", `require_proxy` and `deny_hosts`
//! decide before any media starts, a call without an allowed route ends as blocked by the network
//! with the reason in the log, and nothing is dialled for it.

use std::time::Duration;

use whinchat_plugin_net::Egress;
use whinchat_protocol::{
    CallDirection, CallEvent, CallId, CallInfo, CallKind, CallSecurity, CallState, ConversationId,
    EndReason, IceServer,
};
use whinchat_tls::netconf::{NetConf, ProxyMode};

use super::policy::policy_of;
use super::*;
use crate::core::CallCommand;
use crate::core::calls::{CallRoute, CallsConfig, LogOutcome, MediaMode, NetBlock, Timeouts};
use crate::core::hub::calls_net::NetSetup;

const KEY: &str = "corp:p1";

fn egress(require: bool, deny: &[&str]) -> Egress {
    Egress::new(
        NetConf {
            proxy: ProxyMode::Direct,
            require_proxy: require,
            ..NetConf::default()
        },
        None,
        deny.iter().map(ToString::to_string).collect(),
    )
}

fn slow() -> Timeouts {
    Timeouts {
        ring: Duration::from_secs(300),
        calling: Duration::from_secs(300),
        connecting: Duration::from_secs(300),
        reconnecting: Duration::from_secs(300),
        ice_restart: Duration::from_secs(300),
    }
}

fn stun() -> IceServer {
    IceServer {
        urls: vec!["stun:stun.example.com:3478".into()],
        username: None,
        credential: None,
    }
}

fn turn(host: &str) -> IceServer {
    IceServer {
        urls: vec![format!("turns:{host}:5349")],
        username: Some("user".into()),
        credential: Some("never-in-a-log".into()),
    }
}

async fn up(
    name: &str,
    e: Egress,
    ice: Vec<IceServer>,
    policy: Option<&[(&str, &str)]>,
) -> (Harness, Arc<Fake>) {
    up_at(name, None, e, ice, policy).await
}

/// [`up`] with the account's server (as the sign-in stored it).
async fn up_at(
    name: &str,
    server: Option<&str>,
    e: Egress,
    ice: Vec<IceServer>,
    policy: Option<&[(&str, &str)]>,
) -> (Harness, Arc<Fake>) {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(move |f| {
        *f.ice.lock().unwrap() = ice.clone();
    }));
    let dir = temp_dir(name);
    if let Some(server) = server {
        let accounts = serde_json::json!({"accounts": [
            {"backend": "corp", "profile": "p1", "server": server}
        ]});
        std::fs::write(dir.join("gui-accounts.json"), accounts.to_string()).unwrap();
    }
    let pol = policy.map(|files| policy_of(&dir, files));
    let h = start_in(dir, &factory, move |c, _| {
        c.calls = CallsConfig {
            media: MediaMode::Synthetic,
            timeouts: slow(),
            net: NetSetup {
                egress: Some(e),
                ..NetSetup::default()
            },
            ..CallsConfig::default()
        };
        if let Some(p) = pol {
            c.policy = p;
        }
    });
    h.ready(&["p1"]).await;
    (h, factory.fake("p1"))
}

fn start(h: &Harness) {
    h.send(Command::Call(CallCommand::Start {
        account: KEY.into(),
        conversation: "c1".into(),
        kind: CallKind::Audio,
    }));
}

fn blocked_with(h: &Harness) -> Option<(LogOutcome, Option<NetBlock>)> {
    h.core
        .calls_view()
        .log
        .first()
        .map(|l| (l.outcome, l.net_block))
}

#[tokio::test]
async fn hide_my_address_without_a_relay_ends_the_call_as_blocked() {
    let (h, f) = up("net-hide", egress(false, &[]), vec![stun()], None).await;
    h.send(Command::SetCallsHideIp(true));
    start(&h);
    until_ok("blocked", || blocked_with(&h).is_some()).await;
    assert_eq!(
        blocked_with(&h),
        Some((
            LogOutcome::Ended(EndReason::NetworkBlocked),
            Some(NetBlock::NoRelay)
        ))
    );
    // The other side is not left ringing, and no media was asked for.
    assert!(f.calls().iter().any(|c| c.starts_with("hangup out-1")));
    assert!(h.core.calls_view().calls.is_empty());
}

#[tokio::test]
async fn hide_my_address_with_a_relay_goes_on_relayed_and_says_so() {
    let (h, _f) = up(
        "net-hide-relay",
        egress(false, &[]),
        vec![stun(), turn("turn.example.com")],
        None,
    )
    .await;
    h.send(Command::SetCallsHideIp(true));
    start(&h);
    until_ok("calling", || {
        h.core.calls_view().calls.first().map(|c| c.state) == Some(CallState::Calling)
    })
    .await;
    let row = h.core.calls_view().calls[0].clone();
    assert!(row.hide_ip);
    // Without a switch the other side may see this device's address; with it never.
    assert_ne!(row.route, CallRoute::Direct);
}

#[tokio::test]
async fn a_relay_in_a_private_network_only_for_an_account_server_in_one() {
    // "Hide my IP address" needs the relay, so whether it was taken decides the call.
    let lan = || vec![turn("10.0.0.5")];
    let (h, _f) = up_at("net-lan-public", None, egress(false, &[]), lan(), None).await;
    h.send(Command::SetCallsHideIp(true));
    start(&h);
    until_ok("blocked", || blocked_with(&h).is_some()).await;
    assert_eq!(
        blocked_with(&h),
        Some((
            LogOutcome::Ended(EndReason::NetworkBlocked),
            Some(NetBlock::Address)
        ))
    );
    let (h, _f) = up_at(
        "net-lan-private",
        Some("https://10.0.0.2/"),
        egress(false, &[]),
        lan(),
        None,
    )
    .await;
    h.send(Command::SetCallsHideIp(true));
    start(&h);
    until_ok("calling", || {
        h.core.calls_view().calls.first().map(|c| c.state) == Some(CallState::Calling)
    })
    .await;
    assert!(blocked_with(&h).is_none());
    assert!(h.core.calls_view().calls[0].hide_ip);
}

#[tokio::test]
async fn the_switch_is_off_by_default_and_a_call_may_be_direct() {
    let (h, _f) = up("net-default", egress(false, &[]), vec![stun()], None).await;
    assert!(!h.core.snapshot().calls_hide_ip);
    start(&h);
    until_ok("calling", || !h.core.calls_view().calls.is_empty()).await;
    let row = h.core.calls_view().calls[0].clone();
    assert!(!row.hide_ip);
    assert_ne!(row.route, CallRoute::Relayed);
}

#[tokio::test]
async fn require_proxy_without_a_proxy_blocks_a_call_with_the_reason() {
    let (h, _f) = up(
        "net-require",
        egress(true, &[]),
        vec![stun(), turn("turn.example.com")],
        None,
    )
    .await;
    start(&h);
    until_ok("blocked", || blocked_with(&h).is_some()).await;
    assert_eq!(
        blocked_with(&h),
        Some((
            LogOutcome::Ended(EndReason::NetworkBlocked),
            Some(NetBlock::ProxyRequired)
        ))
    );
}

#[tokio::test]
async fn a_denied_relay_server_is_left_out_and_with_hide_my_address_blocks() {
    let (h, _f) = up(
        "net-deny",
        egress(false, &["*.example.com"]),
        vec![turn("turn.example.com")],
        None,
    )
    .await;
    h.send(Command::SetCallsHideIp(true));
    start(&h);
    until_ok("blocked", || blocked_with(&h).is_some()).await;
    assert_eq!(
        blocked_with(&h),
        Some((
            LogOutcome::Ended(EndReason::NetworkBlocked),
            Some(NetBlock::DeniedHost)
        ))
    );
}

#[tokio::test]
async fn the_organisation_can_force_hide_my_address_on() {
    let (h, f) = up(
        "net-policy",
        egress(false, &[]),
        vec![stun()],
        Some(&[("a.toml", "policy_version = 1\ncalls_hide_ip = true\n")]),
    )
    .await;
    h.idle().await;
    assert!(h.core.snapshot().calls_hide_ip);
    h.send(Command::SetCallsHideIp(false));
    let s = h.core.snapshot();
    assert!(s.calls_hide_ip);
    assert!(
        s.error_text.contains("managed by your organisation"),
        "{}",
        s.error_text
    );
    // And it holds for the call: no relay, no call.
    start(&h);
    until_ok("blocked", || blocked_with(&h).is_some()).await;
    assert_eq!(blocked_with(&h).map(|b| b.1), Some(Some(NetBlock::NoRelay)));
    assert!(f.calls().iter().any(|c| c.starts_with("hangup")));
}

#[tokio::test]
async fn an_incoming_call_is_blocked_the_same_way_after_it_was_answered() {
    let (h, f) = up("net-incoming", egress(true, &[]), vec![stun()], None).await;
    f.emit(Event::Call(CallEvent::Incoming(CallInfo {
        id: CallId("in-1".into()),
        conversation: ConversationId("c1".into()),
        direction: CallDirection::Incoming,
        kind: CallKind::Audio,
        peer: "Peer".into(),
        group: false,
        security: CallSecurity::None,
    })));
    until_ok("ringing", || !h.core.calls_view().calls.is_empty()).await;
    h.send(Command::Call(CallCommand::Accept {
        account: KEY.into(),
        call: "in-1".into(),
        kind: CallKind::Audio,
    }));
    until_ok("blocked", || blocked_with(&h).is_some()).await;
    assert_eq!(
        blocked_with(&h),
        Some((
            LogOutcome::Ended(EndReason::NetworkBlocked),
            Some(NetBlock::ProxyRequired)
        ))
    );
    // The accepting side tells the other that the call is over.
    assert!(f.calls().iter().any(|c| c.starts_with("hangup in-1")));
}

#[tokio::test]
async fn the_setting_is_saved_and_read_back() {
    let (h, _f) = up("net-saved", egress(false, &[]), vec![stun()], None).await;
    h.send(Command::SetCallsHideIp(true));
    assert!(h.core.snapshot().calls_hide_ip);
    h.idle().await;
    let path = h.dir.join("gui.json");
    until_ok("file", || {
        std::fs::read_to_string(&path).is_ok_and(|t| {
            t.contains("\"callsHideIp\": true") || t.contains("\"callsHideIp\":true")
        })
    })
    .await;
}
