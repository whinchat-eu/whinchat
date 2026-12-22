//! The client against a real TURN server (coturn, in a local container, on 127.0.0.1 only): the
//! allocation with long-term credentials, permission, channel binding, a refresh and the data
//! relay in both directions, over UDP and over TCP.
//!
//! The test needs `podman` and the image `docker.io/coturn/coturn` (a public image, no account).
//! Without them it says so and passes: the in-process server of `tests/turn.rs` covers the same
//! ground in every build. The container runs with the host's network namespace so that it can
//! listen on the loopback; nothing outside this machine is contacted. Ports are chosen by the
//! system (port 0), never fixed.

use std::net::SocketAddr;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use whinchat_stun::binding_request;
use whinchat_stun::msg::StreamDecoder;
use whinchat_stun::turn::{Config, Event, Secret, Transport, TurnClient};

/// One container at a time: the containers share the host's network namespace.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const IMAGE: &str = "docker.io/coturn/coturn";

struct Container(String);

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("podman")
            .args(["rm", "-f", &self.0])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn have_image() -> bool {
    Command::new("podman")
        .args(["image", "exists", IMAGE])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

async fn free_port() -> u16 {
    // A port that is free for UDP and TCP now (the system picks it).
    for _ in 0..20 {
        let t = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let p = t.local_addr().unwrap().port();
        if UdpSocket::bind(("127.0.0.1", p)).await.is_ok() {
            return p;
        }
    }
    panic!("no free port");
}

async fn start_coturn() -> Option<(Container, u16)> {
    if !have_image() {
        eprintln!("coturn test skipped: no podman or no image {IMAGE}");
        return None;
    }
    let port = free_port().await;
    let base = free_port().await.saturating_sub(40).max(20_000);
    let name = format!("whinchat-stun-test-{}-{port}", std::process::id());
    let ok = Command::new("podman")
        .args([
            "run",
            "-d",
            "--rm",
            "--name",
            &name,
            "--network",
            "host",
            IMAGE,
            "-n",
            "--no-tls",
            "--lt-cred-mech",
            "--user=alice:s3cret",
            "--realm=test.example.com",
            "--listening-ip=127.0.0.1",
            "--relay-ip=127.0.0.1",
            &format!("--listening-port={port}"),
            &format!("--min-port={base}"),
            &format!("--max-port={}", base + 30),
            "--allow-loopback-peers",
            "--no-multicast-peers",
            "--log-file=stdout",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        eprintln!("coturn test skipped: the container did not start");
        return None;
    }
    let c = Container(name);
    // Ready when it answers a Binding request.
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let server: SocketAddr = ([127, 0, 0, 1], port).into();
    for _ in 0..100 {
        let (id, req) = binding_request();
        sock.send_to(&req, server).await.unwrap();
        let mut buf = [0u8; 1500];
        if let Ok(Ok((n, _))) =
            tokio::time::timeout(Duration::from_millis(200), sock.recv_from(&mut buf)).await
            && whinchat_stun::parse_binding_response(&id, &buf[..n]).is_ok()
        {
            return Some((c, port));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!("coturn test skipped: the server did not come up");
    None
}

enum Link {
    Udp(UdpSocket),
    Tcp(TcpStream, StreamDecoder),
}

impl Link {
    async fn flush(&mut self, c: &mut TurnClient) {
        while let Some(p) = c.poll_transmit() {
            match self {
                Self::Udp(s) => {
                    s.send(&p).await.unwrap();
                }
                Self::Tcp(s, _) => s.write_all(&p).await.unwrap(),
            }
        }
    }

    /// Runs the client for up to `limit` until `want` says an event is what was waited for.
    async fn until(
        &mut self,
        c: &mut TurnClient,
        limit: Duration,
        want: impl Fn(&Event) -> bool,
    ) -> Option<Event> {
        let end = Instant::now() + limit;
        let mut buf = vec![0u8; 65_536];
        loop {
            self.flush(c).await;
            while let Some(e) = c.poll_event() {
                if want(&e) {
                    return Some(e);
                }
            }
            if Instant::now() >= end {
                return None;
            }
            let wait = Duration::from_millis(100);
            match self {
                Self::Udp(s) => {
                    if let Ok(Ok(n)) = tokio::time::timeout(wait, s.recv(&mut buf)).await {
                        c.handle_packet(Instant::now(), &buf[..n]);
                    }
                }
                Self::Tcp(s, dec) => {
                    if let Ok(Ok(n)) = tokio::time::timeout(wait, s.read(&mut buf)).await {
                        assert!(n > 0, "the server closed the connection");
                        dec.push(&buf[..n]).unwrap();
                        while let Some(f) = dec.next_frame().unwrap() {
                            c.handle_packet(Instant::now(), &f);
                        }
                    }
                }
            }
            c.handle_timeout(Instant::now());
        }
    }
}

async fn run(transport: Transport) {
    let _one = ONE_AT_A_TIME.lock().await;
    let Some((_c, port)) = start_coturn().await else {
        return;
    };
    let server: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut link = match transport {
        Transport::Udp => {
            let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            s.connect(server).await.unwrap();
            Link::Udp(s)
        }
        Transport::Stream => Link::Tcp(
            TcpStream::connect(server).await.unwrap(),
            StreamDecoder::new(),
        ),
    };
    let mut client = TurnClient::new(Config::new(
        Secret::new("alice"),
        Secret::new("s3cret"),
        transport,
    ));
    client.start(Instant::now());
    let ev = link
        .until(&mut client, Duration::from_secs(10), |e| {
            matches!(e, Event::Allocated { .. })
        })
        .await
        .expect("allocated");
    let Event::Allocated { relayed, .. } = ev else {
        unreachable!()
    };
    assert_eq!(relayed.ip().to_string(), "127.0.0.1");

    // A peer on the loopback, and the relayed address between us.
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let peer_addr = peer.local_addr().unwrap();
    assert!(client.send(Instant::now(), peer_addr, b"hello"));
    link.until(&mut client, Duration::from_secs(1), |_| false)
        .await;
    let mut buf = [0u8; 1500];
    let (n, from) = tokio::time::timeout(Duration::from_secs(5), peer.recv_from(&mut buf))
        .await
        .expect("the relay forwarded it")
        .unwrap();
    assert_eq!(&buf[..n], b"hello");
    assert_eq!(from, relayed, "the peer sees the relayed address");

    // Back through the permission.
    peer.send_to(b"world", relayed).await.unwrap();
    let got = link
        .until(&mut client, Duration::from_secs(5), |e| {
            matches!(e, Event::Data { .. })
        })
        .await
        .expect("data from the peer");
    assert_eq!(
        got,
        Event::Data {
            peer: peer_addr,
            data: b"world".to_vec()
        }
    );

    // The channel is bound by now: the next datagrams go as ChannelData and still arrive.
    for i in 0..3u8 {
        assert!(client.send(Instant::now(), peer_addr, &[i; 10]));
        link.until(&mut client, Duration::from_millis(300), |_| false)
            .await;
        let (n, _) = tokio::time::timeout(Duration::from_secs(5), peer.recv_from(&mut buf))
            .await
            .expect("forwarded")
            .unwrap();
        assert_eq!(&buf[..n], &[i; 10]);
    }
    peer.send_to(b"over the channel", relayed).await.unwrap();
    let got = link
        .until(&mut client, Duration::from_secs(5), |e| {
            matches!(e, Event::Data { .. })
        })
        .await
        .expect("data over the channel");
    assert!(matches!(got, Event::Data { data, .. } if data == b"over the channel"));

    // A refresh, as the timer would send it.
    client.handle_timeout(Instant::now() + Duration::from_secs(590));
    link.until(&mut client, Duration::from_secs(5), |e| {
        matches!(e, Event::Refreshed { .. })
    })
    .await
    .expect("refreshed");

    // And the end: lifetime zero.
    client.close(Instant::now());
    link.until(&mut client, Duration::from_secs(5), |e| *e == Event::Closed)
        .await
        .expect("closed");
}

#[tokio::test]
async fn a_real_server_over_udp() {
    run(Transport::Udp).await;
}

#[tokio::test]
async fn a_real_server_over_tcp() {
    run(Transport::Stream).await;
}

#[tokio::test]
async fn wrong_credentials_are_refused_by_a_real_server() {
    let _one = ONE_AT_A_TIME.lock().await;
    let Some((_c, port)) = start_coturn().await else {
        return;
    };
    let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    s.connect(("127.0.0.1", port)).await.unwrap();
    let mut link = Link::Udp(s);
    let mut client = TurnClient::new(Config::new(
        Secret::new("alice"),
        Secret::new("wrong"),
        Transport::Udp,
    ));
    client.start(Instant::now());
    let e = link
        .until(&mut client, Duration::from_secs(10), |e| {
            matches!(e, Event::Failed(_))
        })
        .await
        .expect("a failure");
    assert_eq!(e, Event::Failed(whinchat_stun::turn::Failure::Auth));
}
