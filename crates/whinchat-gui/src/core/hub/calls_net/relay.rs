//! One TURN allocation of a call: connects to the server (under the [`Gate`]'s plan), runs the
//! sans-IO client of `whinchat_stun`, moves its packets, and reports to the pump. It is what makes
//! a relayed address, and what carries the datagrams to and from the peers through it.
//!
//! Every datagram to or from a peer is checked by the gate again here (a candidate pair to an
//! address that is denied never gets a packet), whatever the media process asked for.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use whinchat_stun::StreamDecoder;
use whinchat_stun::turn::{Config, Event, Failure, Secret, Transport, TurnClient};

use super::gate::{Gate, Plan, Target, Wire};
use super::io::{ConnectError, Datagram, Dialer, Stream, stream_to, udp_to};
use crate::core::calls::NetBlock;

/// What the pump asks of an allocation.
#[derive(Debug)]
pub enum RelayCmd {
    /// A datagram for a peer.
    Send { peer: SocketAddr, data: Vec<u8> },
    /// Release the allocation and end.
    Close,
}

/// What an allocation tells the pump.
#[derive(Debug, PartialEq, Eq)]
pub enum RelayOut {
    Up {
        relayed: SocketAddr,
        lifetime: Duration,
    },
    Data {
        peer: SocketAddr,
        data: Vec<u8>,
    },
    /// The allocation is gone or never was.
    Down(Down),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Down {
    /// The rules refused the server.
    Blocked(NetBlock),
    /// Could not connect, or the server did not answer.
    Unreachable,
    /// The server refused (credentials, quota, ...).
    Refused(Failure),
    /// Closed on request.
    Closed,
}

/// How long the allocation has to come up.
pub const ALLOCATE_DEADLINE: Duration = Duration::from_secs(15);
/// How long a close waits for the server's answer.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// What is needed to allocate.
pub struct Params {
    pub target: Target,
    pub plan: Plan,
    pub username: String,
    pub password: String,
    pub gate: Gate,
    pub dialer: Arc<dyn Dialer>,
}

enum Link {
    Udp {
        sock: Arc<dyn Datagram>,
        server: SocketAddr,
    },
    Stream {
        io: Box<dyn Stream>,
        dec: StreamDecoder,
    },
}

impl Link {
    async fn write(&mut self, packet: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Udp { sock, server } => sock.send_to(packet, *server).await.map(|_| ()),
            // (TLS keeps records in its own buffer until flushed.)
            Self::Stream { io, .. } => {
                io.write_all(packet).await?;
                io.flush().await
            }
        }
    }

    /// The next packets from the server. Cancellation-safe.
    async fn read(&mut self, buf: &mut [u8]) -> std::io::Result<Vec<Vec<u8>>> {
        match self {
            Self::Udp { sock, server } => {
                let (n, from) = sock.recv_from(buf).await?;
                // Only the server we talk to; anything else on the port is not for us.
                Ok(if from == *server {
                    vec![buf[..n].to_vec()]
                } else {
                    vec![]
                })
            }
            Self::Stream { io, dec } => {
                let n = io.read(buf).await?;
                if n == 0 {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
                dec.push(&buf[..n])
                    .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
                let mut frames = Vec::new();
                while let Some(f) = dec
                    .next_frame()
                    .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidData))?
                {
                    frames.push(f);
                }
                Ok(frames)
            }
        }
    }
}

fn connect_down(e: ConnectError) -> Down {
    match e {
        ConnectError::Blocked(b) => Down::Blocked(b),
        ConnectError::Unreachable => Down::Unreachable,
    }
}

/// Runs one allocation until it ends. `cmds` closing counts as [`RelayCmd::Close`].
pub async fn run(p: Params, mut cmds: mpsc::Receiver<RelayCmd>, out: mpsc::Sender<RelayOut>) {
    let result = allocate_and_serve(&p, &mut cmds, &out).await;
    let _ = out.send(RelayOut::Down(result)).await;
}

async fn allocate_and_serve(
    p: &Params,
    cmds: &mut mpsc::Receiver<RelayCmd>,
    out: &mpsc::Sender<RelayOut>,
) -> Down {
    let (mut link, transport) = match (p.target.wire, &p.plan) {
        (Wire::Udp, Plan::Direct) => match udp_to(&*p.dialer, &p.gate, &p.target).await {
            Ok((sock, server)) => (Link::Udp { sock, server }, Transport::Udp),
            Err(e) => return connect_down(e),
        },
        (Wire::Udp, Plan::Proxy(_)) => return Down::Blocked(NetBlock::ProxyNoUdp),
        _ => match stream_to(&*p.dialer, &p.gate, &p.target, &p.plan).await {
            Ok(io) => (
                Link::Stream {
                    io,
                    dec: StreamDecoder::new(),
                },
                Transport::Stream,
            ),
            Err(e) => return connect_down(e),
        },
    };
    let mut client = TurnClient::new(Config::new(
        Secret::new(p.username.clone()),
        Secret::new(p.password.clone()),
        transport,
    ));
    let started = Instant::now();
    client.start(started);
    let mut buf = vec![0u8; 64 * 1024];
    let deadline = tokio::time::Instant::now() + ALLOCATE_DEADLINE;
    let mut closing: Option<tokio::time::Instant> = None;
    loop {
        // Everything the client wants to say, then everything it has to tell.
        while let Some(packet) = client.poll_transmit() {
            if link.write(&packet).await.is_err() {
                return Down::Unreachable;
            }
        }
        while let Some(e) = client.poll_event() {
            match e {
                Event::Allocated {
                    relayed, lifetime, ..
                } => {
                    // (The address the server saw is deliberately not passed on: with "hide my
                    // address" the peer must never learn it.)
                    if out.send(RelayOut::Up { relayed, lifetime }).await.is_err() {
                        return Down::Closed;
                    }
                }
                Event::Data { peer, data } => {
                    // The second check: nothing from a denied address reaches the engine.
                    if p.gate.datagram(peer.ip(), true).is_ok()
                        && out.send(RelayOut::Data { peer, data }).await.is_err()
                    {
                        return Down::Closed;
                    }
                }
                Event::Refreshed { .. } | Event::PeerRefused { .. } => {}
                Event::Failed(f) => {
                    return match f {
                        Failure::Timeout => Down::Unreachable,
                        f => Down::Refused(f),
                    };
                }
                Event::Closed => return Down::Closed,
            }
        }
        let next = client
            .poll_timeout()
            .map(|t| tokio::time::Instant::now() + t.saturating_duration_since(Instant::now()));
        let alloc_wait = (!client.is_active() && closing.is_none()).then_some(deadline);
        tokio::select! {
            read = link.read(&mut buf) => match read {
                Ok(frames) => {
                    let now = Instant::now();
                    for f in frames {
                        client.handle_packet(now, &f);
                    }
                }
                Err(_) => return Down::Unreachable,
            },
            cmd = cmds.recv(), if closing.is_none() => match cmd {
                Some(RelayCmd::Send { peer, data }) => {
                    // Per datagram: the destination is checked every time.
                    if p.gate.datagram(peer.ip(), true).is_ok() {
                        client.send(Instant::now(), peer, &data);
                    }
                }
                Some(RelayCmd::Close) | None => {
                    client.close(Instant::now());
                    closing = Some(tokio::time::Instant::now() + CLOSE_WAIT);
                }
            },
            () = sleep_until(next) => client.handle_timeout(Instant::now()),
            () = sleep_until(alloc_wait) => return Down::Unreachable,
            () = sleep_until(closing) => return Down::Closed,
        }
    }
}

/// Sleeps until `at`; never if there is none.
async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending().await,
    }
}

/// The candidate line of a relayed address. The base address (`raddr`) is never given: it would
/// tell the peer which address this device has, which "hide my IP address" must not.
///
/// The priority prefers a relay reached over UDP, then TCP, then TLS (RFC 8445 5.1.2.1: the local
/// preference): a stream adds latency and stalls on a lost segment, so it is the fallback.
#[must_use]
pub fn relay_candidate(relayed: SocketAddr, foundation: u32, wire: Wire) -> String {
    let unspecified = if relayed.is_ipv4() { "0.0.0.0" } else { "::" };
    let rank = match wire {
        Wire::Udp => 0,
        Wire::Tcp => 1,
        Wire::Tls => 2,
    };
    // Type preference 0 (relayed), local preference 65535 - rank, component 1.
    let priority = ((65_535u32 - rank) << 8) + 255;
    format!(
        "candidate:{foundation} 1 udp {priority} {} {} typ relay raddr {unspecified} rport 0",
        relayed.ip(),
        relayed.port()
    )
}

/// The candidate line of a reflexive address learnt from a STUN server on this device's host
/// socket (`base`). Not used under "hide my IP address".
#[must_use]
pub fn srflx_candidate(mapped: SocketAddr, base: SocketAddr, foundation: u32) -> String {
    format!(
        "candidate:{foundation} 1 udp 1677729535 {} {} typ srflx raddr {} rport {}",
        mapped.ip(),
        mapped.port(),
        base.ip(),
        base.port()
    )
}
