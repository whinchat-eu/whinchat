//! The real `whinchat-media` program behind the client, and the same engine in-process: a call
//! over the pipes, the sandbox it puts on itself, and hostile bytes on its input.

use std::io::{Read, Write};
use std::process::{Command as Proc, Stdio};
use std::time::Duration;

use tokio::sync::mpsc::Receiver;
use whinchat_media::client::{MediaClient, spawn_process, spawn_synthetic};
use whinchat_media::frame::{FrameReader, encode};
use whinchat_media::proto::{
    Command, Event, MediaPolicy, MediaState, PROTOCOL_VERSION, SdpKind, SessionConfig, SessionId,
};
use whinchat_protocol::{CallKind, CallSecurity, IceServer};
use whinchat_sandbox::SeccompState;

const EXE: &str = env!("CARGO_BIN_EXE_whinchat-media");
const S: SessionId = SessionId(1);

fn sandbox_possible() -> bool {
    let ok = whinchat_sandbox::landlock_abi() >= 1 && whinchat_sandbox::seccomp_available();
    if !ok {
        eprintln!("NOTE: no Landlock or seccomp here: the media tests run WITHOUT the sandbox");
        assert!(
            std::env::var_os("WHINCHAT_REQUIRE_SANDBOX").is_none(),
            "WHINCHAT_REQUIRE_SANDBOX is set, but the sandbox is not available"
        );
    }
    ok
}

fn env() -> Vec<(&'static str, &'static str)> {
    if sandbox_possible() {
        Vec::new()
    } else {
        vec![("WHINCHAT_SANDBOX", "off")]
    }
}

fn config() -> SessionConfig {
    SessionConfig {
        kind: CallKind::Audio,
        ice_servers: vec![IceServer {
            urls: vec!["stun:stun.example.invalid:3478".into()],
            username: None,
            credential: None,
        }],
        policy: MediaPolicy::default(),
    }
}

async fn next(rx: &mut Receiver<Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("an event in time")
        .expect("the channel is open")
}

async fn until(rx: &mut Receiver<Event>, what: impl Fn(&Event) -> bool) -> Event {
    loop {
        let e = next(rx).await;
        if what(&e) {
            return e;
        }
    }
}

/// A whole call: offer, answer, candidate, and then voice frames from the remote side.
async fn call(client: &MediaClient, rx: &mut Receiver<Event>) {
    client
        .send(Command::Open {
            session: S,
            config: config(),
        })
        .await
        .unwrap();
    client
        .send(Command::CreateOffer { session: S })
        .await
        .unwrap();
    let Event::Sdp { sdp, kind, .. } = until(rx, |e| matches!(e, Event::Sdp { .. })).await else {
        unreachable!()
    };
    assert_eq!(kind, SdpKind::Offer);
    client
        .send(Command::SetRemote {
            session: S,
            kind: SdpKind::Answer,
            sdp: sdp.replace("actpass", "active"),
        })
        .await
        .unwrap();
    client
        .send(Command::EndOfRemoteCandidates { session: S })
        .await
        .unwrap();
    until(rx, |e| {
        matches!(
            e,
            Event::State {
                state: MediaState::Connected,
                ..
            }
        )
    })
    .await;
    let sec = until(rx, |e| matches!(e, Event::Security { .. })).await;
    assert_eq!(
        sec,
        Event::Security {
            session: S,
            security: CallSecurity::TransportOnly
        }
    );
    // The remote side's tone arrives on the process's own clock.
    for _ in 0..3 {
        until(rx, |e| matches!(e, Event::Frame { .. })).await;
    }
    client.send(Command::Close { session: S }).await.unwrap();
    until(rx, |e| {
        matches!(
            e,
            Event::State {
                state: MediaState::Closed,
                ..
            }
        )
    })
    .await;
}

#[tokio::test]
async fn a_call_runs_through_the_real_process() {
    let (client, mut rx) = spawn_process(EXE, &env())
        .await
        .expect("the process starts");
    assert_eq!(client.sandbox.profile, "media");
    if sandbox_possible() {
        let r = &client.sandbox;
        assert_eq!(r.seccomp, SeccompState::Kill);
        assert!(r.fs_rules && r.net_rules && r.net_ports.is_empty() && r.hardened);
        assert!(!r.developer_override);
    }
    call(&client, &mut rx).await;
    client.shutdown().await;
}

#[tokio::test]
async fn the_same_call_runs_in_process_over_the_same_framing() {
    let (client, mut rx) = spawn_synthetic().await;
    assert_eq!(client.sandbox.profile, "in-process");
    call(&client, &mut rx).await;
    client.shutdown().await;
}

fn spawn_raw() -> std::process::Child {
    let mut cmd = Proc::new(EXE);
    cmd.env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if !sandbox_possible() {
        cmd.env("WHINCHAT_SANDBOX", "off");
    }
    cmd.spawn().expect("spawns")
}

/// Reads the first frame (`Ready`) from the child's output.
fn read_ready(child: &mut std::process::Child) {
    let out = child.stdout.as_mut().unwrap();
    let mut frames = FrameReader::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = out.read(&mut buf).unwrap();
        assert!(n > 0, "the process ended before it said Ready");
        frames.feed(&buf[..n]);
        if let Some(Event::Ready { protocol, .. }) = frames.next_frame::<Event>().unwrap() {
            assert_eq!(protocol, PROTOCOL_VERSION);
            return;
        }
    }
}

fn wait_exit(child: &mut std::process::Child) -> std::process::ExitStatus {
    for _ in 0..200 {
        if let Some(s) = child.try_wait().unwrap() {
            return s;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    panic!("the process did not end");
}

#[test]
fn the_process_has_a_seccomp_filter_and_no_new_privileges() {
    if !sandbox_possible() {
        return;
    }
    let mut child = spawn_raw();
    read_ready(&mut child);
    let status = std::fs::read_to_string(format!("/proc/{}/status", child.id())).unwrap();
    let field = |name: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .map(|v| v.trim().to_string())
    };
    // 2 = a filter is installed.
    assert_eq!(field("Seccomp:").as_deref(), Some("2"));
    assert_eq!(field("NoNewPrivs:").as_deref(), Some("1"));
    // Not dumpable: nobody else can read its descriptors or memory through /proc.
    assert!(std::fs::read_dir(format!("/proc/{}/fd", child.id())).is_err());
    drop(child.stdin.take());
    assert!(wait_exit(&mut child).success());
}

#[test]
fn a_closed_input_ends_the_process_cleanly() {
    let mut child = spawn_raw();
    read_ready(&mut child);
    drop(child.stdin.take());
    assert!(wait_exit(&mut child).success());
}

#[test]
fn hostile_bytes_end_the_process_and_nothing_else_happens() {
    for garbage in [
        // A length no frame may have.
        vec![0xff, 0xff, 0xff, 0xff],
        vec![0, 0, 0, 0],
        // A good length, bytes that are no command.
        [&[0u8, 0, 0, 8][..], &[0xee; 8][..]].concat(),
        // A command with bytes left over.
        {
            let mut v = encode(&Command::Shutdown).unwrap();
            v.push(1);
            let n = u32::try_from(v.len() - 4).unwrap();
            v[..4].copy_from_slice(&n.to_be_bytes());
            v
        },
    ] {
        let mut child = spawn_raw();
        read_ready(&mut child);
        child.stdin.as_mut().unwrap().write_all(&garbage).unwrap();
        let status = wait_exit(&mut child);
        assert_eq!(status.code(), Some(4), "{garbage:?}");
    }
}

#[test]
fn a_shutdown_command_ends_the_process() {
    let mut child = spawn_raw();
    read_ready(&mut child);
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&encode(&Command::Shutdown).unwrap())
        .unwrap();
    assert!(wait_exit(&mut child).success());
}

#[test]
fn a_command_that_is_only_refused_does_not_end_the_process() {
    let mut child = spawn_raw();
    read_ready(&mut child);
    let stdin = child.stdin.as_mut().unwrap();
    // A command for a session that does not exist: an error event, the process lives on.
    stdin
        .write_all(&encode(&Command::GetStats { session: S }).unwrap())
        .unwrap();
    stdin.flush().unwrap();
    let out = child.stdout.as_mut().unwrap();
    let mut frames = FrameReader::new();
    let mut buf = [0u8; 4096];
    let event = loop {
        let n = out.read(&mut buf).unwrap();
        assert!(n > 0);
        frames.feed(&buf[..n]);
        if let Some(e) = frames.next_frame::<Event>().unwrap() {
            break e;
        }
    };
    assert!(matches!(event, Event::Error { .. }), "{event:?}");
    assert!(child.try_wait().unwrap().is_none());
    drop(child.stdin.take());
    assert!(wait_exit(&mut child).success());
}
