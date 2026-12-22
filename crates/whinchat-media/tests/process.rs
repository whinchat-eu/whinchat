//! The real `whinchat-media` program behind the client, and the same engine in-process: a call
//! over the pipes, the sandbox it puts on itself, and hostile bytes on its input.
#![cfg(feature = "webrtc")]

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

/// Power at 440 Hz as a share of the whole signal (Goertzel): 1.0 is a pure tone.
fn tone_ratio(pcm: &[i16]) -> f64 {
    let w = 2.0 * std::f64::consts::PI * 440.0 / 48_000.0;
    let c = 2.0 * w.cos();
    let (mut s1, mut s2, mut energy) = (0.0f64, 0.0f64, 0.0f64);
    for &x in pcm {
        let x = f64::from(x);
        energy += x * x;
        let s0 = x + c * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    if energy == 0.0 {
        return 0.0;
    }
    2.0 * (s1 * s1 + s2 * s2 - c * s1 * s2) / (pcm.len() as f64 * energy)
}

/// Two real `whinchat-media` processes, each under its sandbox and with the real engine, call
/// each other through a network that this test provides over the pipes (the interface's job in
/// the program): the engines ask for sockets, the test answers, moves the datagrams and the
/// signalling, and a 440 Hz tone goes both ways in real time.
#[tokio::test]
async fn two_real_processes_call_each_other_and_a_tone_comes_through() {
    two_processes(CallKind::Audio).await;
}

/// The same with video: the VP8 encoder and decoder run under the sandbox (a system call the
/// filter does not allow would kill the process), and pictures come through both ways.
#[tokio::test]
async fn two_real_processes_carry_video_under_the_sandbox() {
    two_processes(CallKind::Video).await;
}

async fn two_processes(kind: CallKind) {
    use std::collections::BTreeMap;
    use std::net::SocketAddr;
    use whinchat_media::proto::{FrameData, MediaFrame, SocketId, Track};

    let (a, mut ra) = spawn_process(EXE, &env())
        .await
        .expect("the process starts");
    let (b, mut rb) = spawn_process(EXE, &env())
        .await
        .expect("the process starts");
    for c in [&a, &b] {
        assert_eq!(c.sandbox.profile, "media");
        if sandbox_possible() {
            let r = &c.sandbox;
            assert_eq!(r.seccomp, SeccompState::Kill);
            assert!(r.fs_rules && r.net_rules && r.net_ports.is_empty() && r.hardened);
            assert!(!r.developer_override);
        }
    }
    let clients = [a, b];
    let cfg = SessionConfig {
        kind,
        ice_servers: Vec::new(),
        policy: MediaPolicy::default(),
    };
    for c in &clients {
        c.send(Command::Open {
            session: S,
            config: cfg.clone(),
        })
        .await
        .unwrap();
    }
    clients[0]
        .send(Command::CreateOffer { session: S })
        .await
        .unwrap();

    let ips = ["192.0.2.10", "198.51.100.20"];
    let mut sockets: BTreeMap<SocketAddr, (usize, SocketId)> = BTreeMap::new();
    let mut mine: [BTreeMap<SocketId, SocketAddr>; 2] = [BTreeMap::new(), BTreeMap::new()];
    let mut got: [Vec<i16>; 2] = [Vec::new(), Vec::new()];
    let mut pictures = [0usize; 2];
    let video = kind == CallKind::Video;
    let mut pos = [0usize; 2];
    let mut connected = [false; 2];
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    let started = std::time::Instant::now();
    loop {
        assert!(
            started.elapsed() < Duration::from_secs(40),
            "no tone in time: {} / {} samples, connected {connected:?}",
            got[0].len(),
            got[1].len()
        );
        let (who, event) = tokio::select! {
            Some(e) = ra.recv() => (0usize, e),
            Some(e) = rb.recv() => (1usize, e),
            _ = tick.tick() => {
                for (i, c) in clients.iter().enumerate() {
                    let pcm: Vec<u8> = (pos[i]..pos[i] + 960)
                        .flat_map(|n| {
                            let v = (f64::sin(2.0 * std::f64::consts::PI * 440.0 * n as f64 / 48_000.0)
                                * 8000.0) as i16;
                            v.to_le_bytes()
                        })
                        .collect();
                    let pts_us = (pos[i] as u64) * 1_000_000 / 48_000;
                    pos[i] += 960;
                    let _ = c.try_send(Command::Frame {
                        session: S,
                        frame: MediaFrame { track: Track::Audio, pts_us, data: FrameData::Audio { pcm } },
                    });
                    if video && (pos[i] / 960) % 2 == 0 {
                        let mut i420 = vec![128u8; 320 * 240 * 3 / 2];
                        for (n, v) in i420[..320 * 240].iter_mut().enumerate() {
                            *v = ((n / 8 + pos[i] / 960) % 200) as u8;
                        }
                        let _ = c.try_send(Command::Frame {
                            session: S,
                            frame: MediaFrame {
                                track: Track::Camera,
                                pts_us,
                                data: FrameData::Video { width: 320, height: 240, i420 },
                            },
                        });
                    }
                }
                if got.iter().all(|g| g.len() > 48_000 * 4) && (!video || pictures.iter().all(|&p| p > 25)) {
                    break;
                }
                continue;
            }
        };
        let other = 1 - who;
        match event {
            Event::NetOpen { socket, .. } => {
                let addr: SocketAddr = format!("{}:{}", ips[who], 40_000 + socket.0)
                    .parse()
                    .unwrap();
                sockets.insert(addr, (who, socket));
                mine[who].insert(socket, addr);
                clients[who]
                    .send(Command::NetOpened {
                        session: S,
                        socket,
                        local: Some(addr),
                    })
                    .await
                    .unwrap();
                clients[who]
                    .send(Command::LocalGatheringDone { session: S })
                    .await
                    .unwrap();
            }
            Event::NetSend {
                socket, to, data, ..
            } => {
                let (Some(from), Some(to)) = (mine[who].get(&socket).copied(), to) else {
                    continue;
                };
                if let Some(&(dest, dsock)) = sockets.get(&to) {
                    let _ = clients[dest].try_send(Command::NetRecv {
                        session: S,
                        socket: dsock,
                        from: Some(from),
                        data,
                    });
                }
            }
            Event::Sdp { kind, sdp, .. } => {
                clients[other]
                    .send(Command::SetRemote {
                        session: S,
                        kind,
                        sdp,
                    })
                    .await
                    .unwrap();
                if kind == SdpKind::Offer {
                    clients[other]
                        .send(Command::CreateAnswer { session: S })
                        .await
                        .unwrap();
                }
            }
            Event::LocalCandidate { candidate, .. } => {
                clients[other]
                    .send(Command::AddRemoteCandidate {
                        session: S,
                        candidate,
                    })
                    .await
                    .unwrap();
            }
            Event::EndOfLocalCandidates { .. } => {
                clients[other]
                    .send(Command::EndOfRemoteCandidates { session: S })
                    .await
                    .unwrap();
            }
            Event::State { state, .. } => {
                connected[who] = state == MediaState::Connected;
            }
            Event::Security { security, .. } => assert_eq!(security, CallSecurity::TransportOnly),
            Event::Frame { frame, .. } => match frame.data {
                FrameData::Audio { pcm } => got[who].extend(
                    pcm.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| i16::from_le_bytes(*b)),
                ),
                FrameData::Video { width, height, .. } => {
                    // Full size, or smaller when the estimate says so (half, a quarter).
                    assert!([320, 160, 80].contains(&width) && width * 3 == height * 4);
                    pictures[who] += 1;
                }
            },
            Event::Error { error, .. } => panic!("process {who} reported {error:?}"),
            _ => {}
        }
    }
    for g in &got {
        // Skip the start-up, measure what is left.
        let ratio = tone_ratio(&g[48_000..]);
        assert!(ratio > 0.85, "440 Hz carries {ratio}");
    }
    for c in clients {
        c.shutdown().await;
    }
}

#[tokio::test]
async fn the_same_call_runs_in_process_over_the_same_framing() {
    let (client, mut rx) = spawn_synthetic().await;
    assert_eq!(client.sandbox.profile, "in-process");
    call(&client, &mut rx).await;
    client.shutdown().await;
}

/// `stop` (the lock) ends the engine from a plain reference, without waiting for room in the
/// command channel: the real program and the in-process one end on the closed pipe, not by the
/// kill that follows a while later.
#[tokio::test]
async fn stop_ends_the_engine_at_once_and_not_by_the_kill() {
    let (real, real_rx) = spawn_process(EXE, &env())
        .await
        .expect("the process starts");
    let (synthetic, mut synthetic_rx) = spawn_synthetic().await;
    call(&synthetic, &mut synthetic_rx).await;
    for (client, mut rx) in [(real, real_rx), (synthetic, synthetic_rx)] {
        let started = std::time::Instant::now();
        client.stop();
        client.stop();
        // The events end when the engine has ended and its side of the pipe is gone.
        tokio::time::timeout(Duration::from_secs(10), async {
            while rx.recv().await.is_some() {}
        })
        .await
        .expect("the engine ends");
        assert!(client.is_closed());
        let took = started.elapsed();
        assert!(
            took < Duration::from_millis(1500),
            "ended by the kill: {took:?}"
        );
        // Nothing reaches an engine that was stopped.
        assert!(client.send(Command::GetStats { session: S }).await.is_err());
    }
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
    // Not dumpable: nobody else can read its descriptors or memory through /proc. Its memory
    // is behind the ptrace check, which a dumpable process of the same user passes (the
    // control: `sleep`). Its descriptor directory only changes its owner to root, so that half
    // proves nothing when the test itself runs as root (a CI container).
    let me = std::fs::read_to_string("/proc/self/status").unwrap();
    let mine = |name: &str| me.lines().find_map(|l| l.strip_prefix(name)).map(str::trim);
    let root = mine("Uid:").is_some_and(|v| v.split_whitespace().nth(1) == Some("0"));
    // CAP_SYS_PTRACE (bit 19) passes the check for every process.
    let ptrace_cap = mine("CapEff:")
        .and_then(|v| u64::from_str_radix(v, 16).ok())
        .is_some_and(|caps| caps & (1 << 19) != 0);
    let mut control = Proc::new("sleep").arg("30").spawn().expect("spawns sleep");
    let control_readable = std::fs::File::open(format!("/proc/{}/mem", control.id())).is_ok();
    let _ = control.kill();
    let _ = control.wait();
    if control_readable && !ptrace_cap {
        assert!(std::fs::File::open(format!("/proc/{}/mem", child.id())).is_err());
    } else {
        eprintln!("SKIPPED the /proc/<pid>/mem check: ptrace is not decided by dumpability here");
    }
    if !root {
        assert!(std::fs::read_dir(format!("/proc/{}/fd", child.id())).is_err());
    }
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

/// A program that is no media process: it writes its process id where the test says, sends bytes
/// that are no event, and then ignores everything for five minutes.
fn rogue_exe(dir: &std::path::Path) -> std::path::PathBuf {
    let exe = dir.join("rogue.sh");
    // Written by a child process: a write descriptor of this process would be inherited by the
    // children the other tests fork meanwhile, and the start would fail with ETXTBSY.
    let mut sh = Proc::new("sh")
        .args(["-c", "cat > \"$0\" && chmod 700 \"$0\""])
        .arg(&exe)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    sh.stdin
        .take()
        .unwrap()
        .write_all(
            b"#!/bin/sh\necho $$ > \"$PIDFILE\"\nprintf '\\000\\000\\000\\000'\nexec sleep 300\n",
        )
        .unwrap();
    assert!(sh.wait().unwrap().success());
    exe
}

#[tokio::test(flavor = "multi_thread")]
async fn a_process_that_breaks_the_protocol_does_not_outlive_its_handle() {
    let dir = std::env::temp_dir().join(format!("whinchat-media-rogue-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pid_file = dir.join("pid");
    let exe = rogue_exe(&dir);
    let result = spawn_process(&exe, &[("PIDFILE", pid_file.to_str().unwrap())]).await;
    assert!(result.is_err(), "no `Ready`: no client");
    let pid: u32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // It is told to end by its closed pipe, and killed a moment later.
    let gone = async {
        while std::path::Path::new(&format!("/proc/{pid}")).exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(10), gone).await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ended.is_ok(), "process {pid} is still running");
}
