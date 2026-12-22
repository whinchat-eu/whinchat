#![no_main]
//! The STUN and TURN parser and client state machine (`whinchat_stun`): bytes from the TURN server
//! or from a peer behind it. Any bytes as one message, as a stream cut anywhere, and as the
//! attributes of a response to the client's own request (so the state machine is driven past the
//! transaction check, with the right key). Never a panic or an unbounded buffer; a message that
//! parses is rebuilt from its attributes and parses again; no packet ever makes the client report
//! something that was not allocated.
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use libfuzzer_sys::fuzz_target;
use whinchat_stun::msg::{self, Attr, Builder, Class, Message, Method, StreamDecoder};
use whinchat_stun::turn::{Config, Event, Secret, Transport, TurnClient};

fn blob_attrs(b: &mut Builder, blob: &[u8]) {
    let mut at = 0;
    let mut n = 0;
    while at + 3 <= blob.len() && n < 20 {
        let ty = u16::from_be_bytes([blob[at], blob[at + 1]]);
        let len = usize::from(blob[at + 2]);
        let end = (at + 3 + len).min(blob.len());
        b.raw(ty, &blob[at + 3..end]);
        at = end;
        n += 1;
    }
}

fn run_client(data: &[u8], transport: Transport) {
    let mut c = TurnClient::new(Config::new(
        Secret::new("u"),
        Secret::new("p"),
        transport,
    ));
    let mut now = Instant::now();
    c.start(now);
    let first = c.poll_transmit().expect("an allocate request");
    let req = Message::parse(&first).expect("the client's request parses");
    // The server's challenge, then the response with fuzzed attributes, signed under the key.
    let mut ch = Builder::new(Method::Allocate, Class::Error, req.txid);
    ch.attr(&Attr::ErrorCode {
        code: 401,
        reason: String::new(),
    })
    .attr(&Attr::Realm(b"r".to_vec()))
    .attr(&Attr::Nonce(b"n".to_vec()));
    c.handle_packet(now, &ch.finish(None, true));
    let key = msg::long_term_key(b"u", b"r", b"p");
    let (selector, blob) = data.split_first().map_or((0, &[][..]), |(s, b)| (*s, b));
    let mut next = c.poll_transmit();
    if let Some(second) = next.take() {
        let req = Message::parse(&second).expect("the signed request parses");
        assert!(req.verify_integrity(&second, &key));
        let class = if selector & 1 == 0 { Class::Success } else { Class::Error };
        let mut b = Builder::new(Method::Allocate, class, req.txid);
        blob_attrs(&mut b, blob);
        c.handle_packet(now, &b.finish(Some(&key), selector & 2 != 0));
    }
    // Whatever the client does next, it stays within its bounds.
    for step in 0..6u8 {
        let peer: SocketAddr = format!("192.0.2.{}:{}", step + 1, 4000 + u16::from(step))
            .parse()
            .expect("an address");
        c.send(now, peer, &blob[..blob.len().min(64)]);
        while let Some(p) = c.poll_transmit() {
            assert!(p.len() <= msg::MAX_MESSAGE + 4);
            if let Ok(m) = Message::parse(&p) {
                // Answer the client's requests with fuzzed attributes, signed.
                if m.class == Class::Request {
                    let mut b = Builder::new(m.method, Class::Success, m.txid);
                    blob_attrs(&mut b, &blob[blob.len() / 2..]);
                    c.handle_packet(now, &b.finish(Some(&key), true));
                }
            }
        }
        now += Duration::from_secs(u64::from(selector) + 1);
        c.handle_timeout(now);
        let _ = c.poll_timeout();
    }
    while let Some(e) = c.poll_event() {
        if let Event::Data { data, .. } = e {
            assert!(data.len() <= msg::MAX_MESSAGE);
        }
    }
}

fuzz_target!(|data: &[u8]| {
    // 1. One message.
    if let Ok(m) = Message::parse(data) {
        let _ = m.verify_integrity(data, b"key");
        let mut b = Builder::new(m.method, m.class, m.txid);
        for a in &m.attrs {
            b.attr(a);
        }
        let again = Message::parse(&b.finish(None, true)).expect("a rebuilt message parses");
        assert_eq!((again.class, again.method, again.txid), (m.class, m.method, m.txid));
    }
    let _ = msg::parse_channel_data(data);
    // 2. A stream cut at an arbitrary place.
    if let Some((cut, rest)) = data.split_first() {
        let mut d = StreamDecoder::new();
        let cut = usize::from(*cut).max(1);
        for chunk in rest.chunks(cut) {
            if d.push(chunk).is_err() {
                break;
            }
            loop {
                match d.next_frame() {
                    Ok(Some(f)) => assert!(f.len() <= msg::MAX_MESSAGE),
                    Ok(None) => break,
                    Err(_) => return,
                }
            }
        }
    }
    // 3. The client, with the data as the datagram first, then as attributes.
    let mut c = TurnClient::new(Config::new(Secret::new("u"), Secret::new("p"), Transport::Udp));
    c.handle_packet(Instant::now(), data);
    run_client(data, Transport::Udp);
    run_client(data, Transport::Stream);
});
