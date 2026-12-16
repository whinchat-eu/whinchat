//! The supervisor with a real child process (`ipc-fake-host`) that crashes
//! and freezes on command. Short durations instead of a fake clock.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use tokio::sync::watch;
use whinchat_ipc::testing::FAKE_ACCOUNT;
use whinchat_ipc::{ProcessBackendFactory, ProcessControl, ProcessState, SupervisorConfig};
use whinchat_protocol::*;

const HOST: &str = env!("CARGO_BIN_EXE_ipc-fake-host");

fn fast() -> SupervisorConfig {
    SupervisorConfig {
        ping_interval: Duration::from_millis(100),
        ping_misses: 3,
        backoff_initial: Duration::from_millis(50),
        backoff_max: Duration::from_millis(200),
        stable_after: Duration::from_secs(300),
        max_restarts: 100,
        restart_window: Duration::from_secs(600),
        start_timeout: Duration::from_secs(10),
        stop_grace: Duration::from_secs(2),
        call_wait: Duration::from_secs(10),
    }
}

fn factory(config: SupervisorConfig) -> ProcessBackendFactory {
    ProcessBackendFactory::new("fake", HOST).with_config(config)
}

fn acct() -> AccountId {
    AccountId(FAKE_ACCOUNT.into())
}

fn conv() -> ConversationId {
    ConversationId("c0".into())
}

async fn wait_for(
    rx: &mut watch::Receiver<ProcessState>,
    what: &str,
    pred: impl Fn(&ProcessState) -> bool,
) -> ProcessState {
    let r = tokio::time::timeout(Duration::from_secs(20), rx.wait_for(|s| pred(s)))
        .await
        .map(|r| r.map(|s| s.clone()));
    match r {
        Ok(Ok(s)) => s,
        _ => panic!("timed out waiting for {what}; state is {:?}", *rx.borrow()),
    }
}

/// Records every state change.
fn record(mut rx: watch::Receiver<ProcessState>) -> Arc<std::sync::Mutex<Vec<ProcessState>>> {
    let log = Arc::new(std::sync::Mutex::new(vec![rx.borrow().clone()]));
    let l = log.clone();
    tokio::spawn(async move {
        while rx.changed().await.is_ok() {
            l.lock().unwrap().push(rx.borrow_and_update().clone());
        }
    });
    log
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn starts_runs_and_stops_with_the_backend() {
    let f = factory(fast());
    let b = f.create("acc").unwrap();
    let mut state = f.process_state("acc").unwrap();
    wait_for(&mut state, "Running", |s| *s == ProcessState::Running).await;
    assert_eq!(b.id(), "fake");
    assert_eq!(b.accounts().await.unwrap().len(), 1);
    let pid = f.process_id("acc").expect("a pid");
    // The child leads its own process group and has a cleaned environment.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let pgrp: u32 = stat
        .rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .nth(2)
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(pgrp, pid);
    let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
    let names: Vec<&[u8]> = environ
        .split(|b| *b == 0)
        .filter_map(|kv| kv.split(|b| *b == b'=').next())
        .collect();
    assert!(
        !names.contains(&&b"PATH"[..]),
        "PATH is not on the allowlist"
    );
    assert!(
        names.iter().all(|n| whinchat_ipc::supervisor::env_allowed(
            std::str::from_utf8(n).unwrap_or("?")
        ) || n.is_empty()),
        "{names:?}"
    );
    drop(b);
    wait_for(&mut state, "Stopped", |s| *s == ProcessState::Stopped).await;
    assert!(
        !std::path::Path::new(&format!("/proc/{pid}")).exists()
            || std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .map_or(true, |s| s.contains(") Z ") || s.is_empty())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_is_answered_with_a_restart_and_the_events_resume() {
    let f = factory(fast());
    let b = f.create("acc").unwrap();
    let mut state = f.process_state("acc").unwrap();
    let log = record(state.clone());
    wait_for(&mut state, "Running", |s| *s == ProcessState::Running).await;
    let first_pid = f.process_id("acc").unwrap();
    let mut events = b.events(&acct()).await.unwrap();
    assert!(matches!(
        events.next().await,
        Some(Event::Connection(ConnectionState::Connected))
    ));

    // Crash on command: the call itself fails, retryably.
    let err = b.send_message(&acct(), &conv(), "crash").await.unwrap_err();
    assert!(err.is_retryable(), "{err:?}");
    assert!(matches!(
        events.next().await,
        Some(Event::Connection(ConnectionState::Reconnecting))
    ));
    wait_for(&mut state, "a restart", |s| {
        matches!(s, ProcessState::Restarting { .. }) || *s == ProcessState::Running
    })
    .await;
    // The events come back on the same stream, from the new process.
    assert!(matches!(
        events.next().await,
        Some(Event::Connection(ConnectionState::Connected))
    ));
    wait_for(&mut state, "Running again", |s| *s == ProcessState::Running).await;
    assert_ne!(f.process_id("acc").unwrap(), first_pid);
    assert_eq!(b.accounts().await.unwrap().len(), 1);
    let seen = log.lock().unwrap().clone();
    assert!(
        seen.iter()
            .any(|s| matches!(s, ProcessState::Restarting { attempt: 1, .. })),
        "{seen:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_backoff_doubles_up_to_its_maximum() {
    let f = factory(fast());
    let b = f.create("acc").unwrap();
    let mut state = f.process_state("acc").unwrap();
    let log = record(state.clone());
    for _ in 0..5 {
        wait_for(&mut state, "Running", |s| *s == ProcessState::Running).await;
        let _ = b.send_message(&acct(), &conv(), "crash").await;
        wait_for(&mut state, "not Running", |s| *s != ProcessState::Running).await;
    }
    wait_for(&mut state, "Running", |s| *s == ProcessState::Running).await;
    let delays: Vec<(u32, u128)> = log
        .lock()
        .unwrap()
        .iter()
        .filter_map(|s| match s {
            ProcessState::Restarting { attempt, next_in } => Some((*attempt, next_in.as_millis())),
            _ => None,
        })
        .collect();
    assert_eq!(
        delays,
        vec![(1, 50), (2, 100), (3, 200), (4, 200), (5, 200)]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stable_run_resets_the_backoff() {
    let f = factory(SupervisorConfig {
        stable_after: Duration::from_millis(400),
        ..fast()
    });
    let b = f.create("acc").unwrap();
    let mut state = f.process_state("acc").unwrap();
    let log = record(state.clone());
    wait_for(&mut state, "Running", |s| *s == ProcessState::Running).await;
    let _ = b.send_message(&acct(), &conv(), "crash").await;
    wait_for(&mut state, "not Running", |s| *s != ProcessState::Running).await;
    wait_for(&mut state, "Running", |s| *s == ProcessState::Running).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    let _ = b.send_message(&acct(), &conv(), "crash").await;
    wait_for(&mut state, "not Running", |s| *s != ProcessState::Running).await;
    wait_for(&mut state, "Running", |s| *s == ProcessState::Running).await;
    let attempts: Vec<u32> = log
        .lock()
        .unwrap()
        .iter()
        .filter_map(|s| match s {
            ProcessState::Restarting { attempt, .. } => Some(*attempt),
            _ => None,
        })
        .collect();
    assert_eq!(attempts, vec![1, 1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn too_many_restarts_end_in_failed_until_restart_is_asked_for() {
    let f = factory(SupervisorConfig {
        max_restarts: 3,
        backoff_initial: Duration::from_millis(10),
        backoff_max: Duration::from_millis(20),
        call_wait: Duration::from_millis(200),
        ..fast()
    });
    let b = f.create("dies-at-start").unwrap();
    let mut state = f.process_state("dies-at-start").unwrap();
    let failed = wait_for(&mut state, "Failed", |s| {
        matches!(s, ProcessState::Failed { .. })
    })
    .await;
    let ProcessState::Failed { reason } = failed else {
        unreachable!()
    };
    assert!(reason.contains("4 times"), "{reason}");
    // Calls fail fast and retryably; nothing is started any more.
    let err = b.accounts().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Network);
    let settled = f.process_id("dies-at-start");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(matches!(*state.borrow(), ProcessState::Failed { .. }));
    assert_eq!(f.process_id("dies-at-start"), settled);
    // The interface can ask for another try.
    f.restart("dies-at-start");
    wait_for(&mut state, "a new attempt", |s| {
        matches!(s, ProcessState::Starting | ProcessState::Restarting { .. })
    })
    .await;
    wait_for(&mut state, "Failed again", |s| {
        matches!(s, ProcessState::Failed { .. })
    })
    .await;
    // Unknown profile: no state.
    assert!(f.process_state("nobody").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_frozen_process_is_killed_by_the_watchdog() {
    let f = factory(fast());
    let b = f.create("acc").unwrap();
    let mut state = f.process_state("acc").unwrap();
    wait_for(&mut state, "Running", |s| *s == ProcessState::Running).await;
    let frozen_pid = f.process_id("acc").unwrap();
    let t = std::time::Instant::now();
    // The call blocks the whole child: no pong, no answer.
    let err = b
        .send_message(&acct(), &conv(), "freeze")
        .await
        .unwrap_err();
    assert!(err.is_retryable(), "{err:?}");
    assert!(
        t.elapsed() >= Duration::from_millis(250),
        "three ping intervals pass first: {:?}",
        t.elapsed()
    );
    wait_for(&mut state, "the kill", |s| *s != ProcessState::Running).await;
    wait_for(&mut state, "Running again", |s| *s == ProcessState::Running).await;
    assert_ne!(f.process_id("acc").unwrap(), frozen_pid);
    assert!(b.accounts().await.is_ok());
    let log = f.recent_log("acc");
    assert!(log.iter().any(|l| l.contains("silent")), "{log:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stderr_goes_to_a_bounded_ring_without_secrets() {
    let f = factory(fast());
    let b = f.create("noisy").unwrap();
    let mut state = f.process_state("noisy").unwrap();
    wait_for(&mut state, "Running", |s| *s == ProcessState::Running).await;
    b.accounts().await.unwrap();
    let mut log = Vec::new();
    for _ in 0..200 {
        log = f.recent_log("noisy");
        if log.len() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(log.iter().any(|l| l == "hello from the host"), "{log:?}");
    assert!(
        log.iter().all(|l| !l.contains("abc.def") && l.len() <= 512),
        "{log:?}"
    );
    assert!(log.iter().any(|l| l.contains("withheld")), "{log:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_instance_of_a_profile_replaces_the_first() {
    let f = factory(fast());
    let first = f.create("acc").unwrap();
    let mut state = f.process_state("acc").unwrap();
    wait_for(&mut state, "Running", |s| *s == ProcessState::Running).await;
    let old = f.process_id("acc").unwrap();
    let second = f.create("acc").unwrap();
    let mut state = f.process_state("acc").unwrap();
    wait_for(&mut state, "Running", |s| *s == ProcessState::Running).await;
    assert_ne!(f.process_id("acc").unwrap(), old);
    assert!(second.accounts().await.is_ok());
    assert!(
        first.accounts().await.is_err(),
        "the first instance is stopped"
    );
}

#[tokio::test]
async fn a_missing_host_program_is_an_error_at_create() {
    let f = ProcessBackendFactory::new("fake", "/nonexistent/whinchat-host");
    assert!(f.create("acc").is_err());
}
