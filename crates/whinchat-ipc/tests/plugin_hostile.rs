//! A compromised plugin process (`plugin-fake-host`) tries to get more out of the interface
//! than the protocol gives it. Every attempt ends in a failed call or an answer the broker
//! never sees, and the interface carries on.

#![cfg(unix)]

use std::sync::Mutex;
use std::time::Duration;

use whinchat_ipc::plugin::{
    Broker, LoadSpec, PluginConfig, PluginError, PluginProcess, PluginState,
};
use whinchat_protocol::BoxFuture;

const EXE: &str = env!("CARGO_BIN_EXE_plugin-fake-host");

struct Counting(Mutex<Vec<(usize, usize)>>);

impl Broker for Counting {
    fn http_get<'a>(&'a self, url: &'a [u8], max: usize) -> BoxFuture<'a, Result<Vec<u8>, i32>> {
        self.0.lock().unwrap().push((url.len(), max));
        // A broker that would hand out more than the plugin may take.
        Box::pin(async move { Ok(vec![0u8; 300 * 1024]) })
    }
}

fn process(mode: &str) -> std::sync::Arc<PluginProcess> {
    PluginProcess::with_config(
        EXE,
        PluginConfig {
            call_timeout: Duration::from_secs(5),
            load_timeout: Duration::from_secs(5),
            env: vec![("PLUGIN_FAKE_MODE".into(), mode.into())],
            ..PluginConfig::default()
        },
    )
}

fn spec() -> LoadSpec {
    LoadSpec {
        name: "fake".into(),
        version: "1".into(),
        sha256: [0; 32],
        permissions: vec![],
        hosts: vec![],
        module: vec![],
    }
}

#[tokio::test]
async fn a_well_behaved_fake_works() {
    let p = process("ok");
    let b = Counting(Mutex::default());
    assert_eq!(
        p.call(&spec(), &[], b"{}", &b).await.unwrap().response,
        b"x"
    );
    p.stop().await;
}

#[tokio::test]
async fn no_more_than_four_requests_reach_the_broker_per_call() {
    let p = process("flood");
    let b = Counting(Mutex::default());
    let out = p.call(&spec(), &[], b"{}", &b).await;
    assert!(out.is_ok(), "{out:?}");
    // The broker's 300 KiB answer was cut to what the plugin may take: it saw 4 asks at most.
    assert_eq!(b.0.lock().unwrap().len(), 4);
    p.stop().await;
}

#[tokio::test]
async fn the_size_the_plugin_asks_for_is_capped_and_a_big_answer_is_not_passed_on() {
    let p = process("huge-body");
    let b = Counting(Mutex::default());
    p.call(&spec(), &[], b"{}", &b).await.unwrap();
    // u32::MAX asked, 128 KiB passed on to the broker.
    assert_eq!(b.0.lock().unwrap()[0].1, 128 * 1024);
    p.stop().await;
}

#[tokio::test]
async fn an_overlong_url_never_reaches_the_broker() {
    let p = process("big-url");
    let b = Counting(Mutex::default());
    p.call(&spec(), &[], b"{}", &b).await.unwrap();
    assert!(b.0.lock().unwrap().is_empty());
    p.stop().await;
}

#[tokio::test]
async fn an_answer_for_another_call_garbage_and_a_dying_process_fail_the_call() {
    for (mode, expect) in [
        ("wrong-id", PluginError::Crashed),
        ("big-answer", PluginError::Crashed),
    ] {
        let p = process(mode);
        let b = Counting(Mutex::default());
        assert_eq!(
            p.call(&spec(), &[], b"{}", &b).await.unwrap_err(),
            expect,
            "{mode}"
        );
        assert!(matches!(p.state(), PluginState::Failed { .. }));
        assert_eq!(p.process_id().await, None);
    }
    // Junk right after the handshake: the call fails, the interface lives.
    let p = process("garbage");
    let b = Counting(Mutex::default());
    assert_eq!(
        p.call(&spec(), &[], b"{}", &b).await.unwrap_err(),
        PluginError::Crashed
    );
}
