//! The TURN client against the in-process server: the allocation, permissions, channels, refresh,
//! the error cases, loss and the hostile inputs.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use whinchat_stun::msg::{Attr, Builder, Class, Method, new_txid};
use whinchat_stun::server::{FakeServer, Out};
use whinchat_stun::turn::{Config, Event, Failure, Secret, Transport, TurnClient};

fn sa(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

fn cfg(t: Transport) -> Config {
    Config::new(Secret::new("alice"), Secret::new("s3cret"), t)
}

fn server() -> FakeServer {
    FakeServer::new(
        "alice",
        "s3cret",
        sa("203.0.113.9:40000"),
        sa("198.51.100.5:50000"),
    )
}

struct Rig {
    client: TurnClient,
    server: FakeServer,
    now: Instant,
    /// What the relay sent to peers.
    to_peers: Vec<(SocketAddr, Vec<u8>)>,
    events: Vec<Event>,
    stream: bool,
}

impl Rig {
    fn new(t: Transport) -> Self {
        Self {
            client: TurnClient::new(cfg(t)),
            server: server(),
            now: Instant::now(),
            to_peers: Vec::new(),
            events: Vec::new(),
            stream: t == Transport::Stream,
        }
    }

    /// Moves packets both ways until nothing is left.
    fn pump(&mut self) {
        for _ in 0..50 {
            let mut moved = false;
            while let Some(p) = self.client.poll_transmit() {
                moved = true;
                for out in self.server.handle(&p) {
                    match out {
                        Out::Client(b) => self.client.handle_packet(self.now, &b),
                        Out::Peer(a, d) => self.to_peers.push((a, d)),
                    }
                }
            }
            while let Some(e) = self.client.poll_event() {
                self.events.push(e);
            }
            if !moved {
                break;
            }
        }
    }

    fn advance(&mut self, by: Duration) {
        self.now += by;
        self.client.handle_timeout(self.now);
        self.pump();
    }

    fn allocate(&mut self) {
        self.client.start(self.now);
        self.pump();
    }

    fn peer_sends(&mut self, peer: SocketAddr, data: &[u8]) {
        for out in self.server.peer_sent(peer, data, self.stream) {
            if let Out::Client(b) = out {
                self.client.handle_packet(self.now, &b);
            }
        }
        self.pump();
    }
}

#[test]
fn allocates_with_long_term_credentials() {
    let mut r = Rig::new(Transport::Udp);
    r.allocate();
    assert!(r.client.is_active());
    assert!(matches!(
        r.events.first(),
        Some(Event::Allocated { relayed, mapped: Some(m), .. })
            if *relayed == sa("198.51.100.5:50000") && *m == sa("203.0.113.9:40000")
    ));
    // Two Allocate requests: the challenge and the signed one.
    assert_eq!(r.server.seen, ["Allocate", "Allocate"]);
}

#[test]
fn wrong_password_ends_with_auth() {
    let mut r = Rig::new(Transport::Udp);
    r.server.password = b"other".to_vec();
    r.allocate();
    assert_eq!(r.events, [Event::Failed(Failure::Auth)]);
    assert!(r.client.is_dead());
}

#[test]
fn permission_then_data_both_ways_and_a_channel() {
    let mut r = Rig::new(Transport::Udp);
    r.allocate();
    let peer = sa("192.0.2.10:6000");
    // The first datagram waits for the permission; it arrives afterwards.
    assert!(r.client.send(r.now, peer, b"one"));
    r.pump();
    assert_eq!(r.to_peers, [(peer, b"one".to_vec())]);
    // The channel was bound after the permission: the next datagram is ChannelData.
    assert!(r.client.send(r.now, peer, b"two"));
    r.pump();
    assert_eq!(r.to_peers[1], (peer, b"two".to_vec()));
    assert!(r.server.seen.contains(&"ChannelBind".to_string()));
    // Back: the server sends ChannelData and the client turns it into an event.
    r.peer_sends(peer, b"reply");
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e, Event::Data { peer: p, data } if *p == peer && data == b"reply"))
    );
}

#[test]
fn data_indication_only_from_a_permitted_peer() {
    let mut r = Rig::new(Transport::Udp);
    r.allocate();
    // A forged Data indication from a peer without a permission is dropped.
    let mut b = Builder::new(Method::Data, Class::Indication, new_txid());
    b.attr(&Attr::XorPeerAddress(sa("192.0.2.77:1")))
        .attr(&Attr::Data(b"x".to_vec()));
    r.client.handle_packet(r.now, &b.finish(None, false));
    r.pump();
    assert!(!r.events.iter().any(|e| matches!(e, Event::Data { .. })));
    assert_eq!(r.client.dropped, 1);
}

#[test]
fn stale_nonce_is_retried_with_the_new_one() {
    let mut r = Rig::new(Transport::Udp);
    r.allocate();
    r.server.faults.stale_nonce_once = true;
    let peer = sa("192.0.2.10:6000");
    r.client.send(r.now, peer, b"x");
    r.pump();
    assert_eq!(r.to_peers, [(peer, b"x".to_vec())]);
    assert!(r.client.is_active());
}

#[test]
fn refresh_happens_before_the_lifetime_ends() {
    let mut r = Rig::new(Transport::Udp);
    r.server.faults.lifetime = Some(120);
    r.allocate();
    let due = r.client.poll_timeout().expect("a refresh is scheduled");
    assert!(due > r.now && due <= r.now + Duration::from_secs(120));
    r.advance(Duration::from_secs(70));
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e, Event::Refreshed { .. }))
    );
    assert!(r.server.seen.contains(&"Refresh".to_string()));
}

#[test]
fn refresh_mismatch_ends_the_allocation() {
    let mut r = Rig::new(Transport::Udp);
    r.server.faults.lifetime = Some(120);
    r.allocate();
    r.server.faults.expire = true;
    r.advance(Duration::from_secs(70));
    assert!(r.events.contains(&Event::Failed(Failure::Mismatch)));
}

#[test]
fn rejected_allocation_and_redirect() {
    for (fault, want) in [
        (Some(486), Failure::Rejected(486)),
        (Some(508), Failure::Rejected(508)),
    ] {
        let mut r = Rig::new(Transport::Udp);
        r.server.faults.reject_allocate = fault;
        r.allocate();
        assert_eq!(r.events, [Event::Failed(want)]);
    }
    let mut r = Rig::new(Transport::Udp);
    r.server.faults.redirect = true;
    r.allocate();
    assert_eq!(r.events, [Event::Failed(Failure::BadResponse)]);
}

#[test]
fn a_refused_permission_refuses_only_that_peer() {
    let mut r = Rig::new(Transport::Udp);
    r.allocate();
    r.server.faults.refuse_permissions = true;
    let peer = sa("192.0.2.10:6000");
    r.client.send(r.now, peer, b"x");
    r.pump();
    assert!(r.events.contains(&Event::PeerRefused { peer }));
    assert!(r.client.is_active());
    assert!(r.to_peers.is_empty());
}

#[test]
fn an_unsigned_success_is_not_believed() {
    let mut r = Rig::new(Transport::Udp);
    r.server.faults.unsigned_success = true;
    r.allocate();
    // The forged success was dropped: the client did not believe it.
    assert!(!r.client.is_active());
    assert!(r.client.dropped >= 1);
    assert!(
        !r.events
            .iter()
            .any(|e| matches!(e, Event::Allocated { .. }))
    );
}

#[test]
fn loss_is_survived_by_retransmission_and_total_loss_times_out() {
    // The first two datagrams to the server are lost.
    let mut r = Rig::new(Transport::Udp);
    r.client.start(r.now);
    let mut lost = 0;
    for _ in 0..40 {
        while let Some(p) = r.client.poll_transmit() {
            if lost < 2 {
                lost += 1;
                continue;
            }
            for out in r.server.handle(&p) {
                if let Out::Client(b) = out {
                    r.client.handle_packet(r.now, &b);
                }
            }
        }
        while let Some(e) = r.client.poll_event() {
            r.events.push(e);
        }
        if r.client.is_active() {
            break;
        }
        r.now += Duration::from_millis(500) * 4;
        r.client.handle_timeout(r.now);
    }
    assert!(r.client.is_active(), "{:?}", r.events);

    // Everything is lost: the allocation fails with a timeout, after a bounded time.
    let mut c = TurnClient::new(cfg(Transport::Udp));
    let mut now = Instant::now();
    c.start(now);
    let mut sent = 0;
    for _ in 0..100 {
        while c.poll_transmit().is_some() {
            sent += 1;
        }
        let Some(t) = c.poll_timeout() else { break };
        now = t;
        c.handle_timeout(now);
    }
    assert_eq!(c.poll_event(), Some(Event::Failed(Failure::Timeout)));
    assert_eq!(sent, 7, "one request and six repetitions");
    assert!(c.is_dead());
}

#[test]
fn stream_transport_does_not_retransmit_and_pads_channel_data() {
    let mut r = Rig::new(Transport::Stream);
    r.allocate();
    let peer = sa("192.0.2.10:6000");
    r.client.send(r.now, peer, b"abc");
    r.pump();
    r.client.send(r.now, peer, b"abc");
    let frame = r.client.poll_transmit().unwrap();
    assert_eq!(frame.len() % 4, 0, "padded on a stream");
    // No retransmission on a stream: a missing answer times out once, at 20 s.
    let mut c = TurnClient::new(cfg(Transport::Stream));
    let now = Instant::now();
    c.start(now);
    assert!(c.poll_transmit().is_some());
    c.handle_timeout(now + Duration::from_secs(5));
    assert!(c.poll_transmit().is_none());
    c.handle_timeout(now + Duration::from_secs(21));
    assert_eq!(c.poll_event(), Some(Event::Failed(Failure::Timeout)));
}

#[test]
fn close_sends_a_zero_lifetime_refresh_and_reports_closed() {
    let mut r = Rig::new(Transport::Udp);
    r.allocate();
    r.client.close(r.now);
    r.pump();
    assert!(r.events.contains(&Event::Closed));
    assert!(!r.server.is_allocated());
    // Closing something that never started is closed at once.
    let mut c = TurnClient::new(cfg(Transport::Udp));
    c.close(Instant::now());
    assert_eq!(c.poll_event(), Some(Event::Closed));
}

#[test]
fn the_peer_table_and_the_queue_are_bounded() {
    let mut r = Rig::new(Transport::Udp);
    r.allocate();
    let mut taken = 0;
    for i in 0..100u16 {
        if r.client
            .send(r.now, sa(&format!("192.0.2.1:{}", 1000 + i)), b"x")
        {
            taken += 1;
        }
    }
    assert_eq!(taken, whinchat_stun::turn::MAX_PEERS);
    let peer = sa("192.0.2.2:1");
    let mut queued = 0;
    for _ in 0..100 {
        // (The first request is in flight, the rest only queue: no permission yet.)
        if r.client.send(r.now, peer, b"x") {
            queued += 1;
        }
    }
    assert!(queued <= whinchat_stun::turn::MAX_QUEUED + 1);
    // Oversized datagrams are refused.
    assert!(
        !r.client
            .send(r.now, peer, &vec![0; whinchat_stun::turn::MAX_DATA + 1])
    );
}

#[test]
fn garbage_before_during_and_after_is_dropped() {
    let mut c = TurnClient::new(cfg(Transport::Udp));
    let now = Instant::now();
    c.handle_packet(now, b"hello");
    c.start(now);
    for junk in [&b""[..], b"\x00\x01", &[0x40, 1, 0, 0][..], &[0xff; 64][..]] {
        c.handle_packet(now, junk);
    }
    assert!(c.dropped >= 5);
    // A response with a transaction id nobody asked.
    let b = Builder::new(Method::Allocate, Class::Success, [9; 12]);
    c.handle_packet(now, &b.finish(None, true));
    assert!(!c.is_active());
}

#[test]
fn no_credential_appears_in_debug_output() {
    let c = TurnClient::new(cfg(Transport::Udp));
    let s = format!("{c:?} {:?}", cfg(Transport::Udp));
    assert!(!s.contains("alice") && !s.contains("s3cret"), "{s}");
}
