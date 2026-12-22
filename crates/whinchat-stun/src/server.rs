//! A minimal TURN server without I/O, for tests (feature `test-server`): long-term credentials,
//! `Allocate`, `Refresh`, `CreatePermission`, `ChannelBind`, `Send` and `Data`. It is as strict as
//! the RFC needs for the client's sake and nothing more; it is not a server to run.
//!
//! Faults can be switched on to test the client: a stale nonce, a refused permission, a refused
//! credential, a lifetime, a redirect.

use std::collections::HashMap;
use std::net::SocketAddr;

use crate::msg::{
    Attr, Builder, Class, Kind, Message, Method, channel_data, kind_of, long_term_key,
    parse_channel_data,
};

/// What the server wants done with the result of an input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    /// Bytes for the client (a datagram or stream bytes).
    Client(Vec<u8>),
    /// A datagram the relay sends to a peer.
    Peer(SocketAddr, Vec<u8>),
}

/// Faults for the next requests.
#[derive(Clone, Debug, Default)]
pub struct Faults {
    /// Answer the next authenticated request with `438` and a new nonce.
    pub stale_nonce_once: bool,
    /// Answer every `CreatePermission` and `ChannelBind` with `403`.
    pub refuse_permissions: bool,
    /// Answer every `Allocate` with this error code (after the credentials were checked).
    pub reject_allocate: Option<u16>,
    /// Answer `Allocate` with a redirect.
    pub redirect: bool,
    /// Do not sign responses (a forged success).
    pub unsigned_success: bool,
    /// The lifetime granted, seconds.
    pub lifetime: Option<u32>,
    /// Pretend the allocation expired: every `Refresh` is answered with `437`.
    pub expire: bool,
}

/// The server.
#[derive(Debug)]
pub struct FakeServer {
    pub realm: Vec<u8>,
    pub user: Vec<u8>,
    pub password: Vec<u8>,
    /// What the server says it saw as the client's address.
    pub client_addr: SocketAddr,
    /// The relayed address it allocates.
    pub relayed: SocketAddr,
    pub faults: Faults,
    nonce: Vec<u8>,
    nonce_count: u32,
    allocated: bool,
    permitted: Vec<std::net::IpAddr>,
    channels: HashMap<u16, SocketAddr>,
    /// Requests seen, by method name (for assertions).
    pub seen: Vec<String>,
}

impl FakeServer {
    #[must_use]
    pub fn new(user: &str, password: &str, client_addr: SocketAddr, relayed: SocketAddr) -> Self {
        Self {
            realm: b"turn.example.com".to_vec(),
            user: user.as_bytes().to_vec(),
            password: password.as_bytes().to_vec(),
            client_addr,
            relayed,
            faults: Faults::default(),
            nonce: b"nonce-0".to_vec(),
            nonce_count: 0,
            allocated: false,
            permitted: Vec::new(),
            channels: HashMap::new(),
            seen: Vec::new(),
        }
    }

    fn key(&self) -> [u8; 16] {
        long_term_key(&self.user, &self.realm, &self.password)
    }

    fn error(&self, req: &Message, code: u16, extra_auth: bool, key: Option<&[u8]>) -> Out {
        let mut b = Builder::new(req.method, Class::Error, req.txid);
        b.attr(&Attr::ErrorCode {
            code,
            reason: "test".into(),
        });
        if extra_auth {
            b.attr(&Attr::Realm(self.realm.clone()))
                .attr(&Attr::Nonce(self.nonce.clone()));
        }
        Out::Client(b.finish(key, true))
    }

    /// Handles what the client sent (one datagram, or one frame of a stream); returns what to
    /// do. `Out::Client` packets are unpadded: a stream caller pads `ChannelData` itself.
    pub fn handle(&mut self, packet: &[u8]) -> Vec<Out> {
        match kind_of(packet) {
            Kind::ChannelData => {
                if let Ok((n, data)) = parse_channel_data(packet)
                    && let Some(peer) = self.channels.get(&n)
                {
                    return vec![Out::Peer(*peer, data.to_vec())];
                }
                vec![]
            }
            Kind::Stun => match Message::parse(packet) {
                Ok(m) => self.request(&m, packet),
                Err(_) => vec![],
            },
            Kind::Other => vec![],
        }
    }

    fn request(&mut self, m: &Message, raw: &[u8]) -> Vec<Out> {
        self.seen.push(format!("{:?}", m.method));
        if m.class == Class::Indication {
            if m.method == Method::Send
                && let (Some(peer), Some(data)) = (m.peer(), m.data())
                && self.permitted.contains(&peer.ip())
            {
                return vec![Out::Peer(peer, data.to_vec())];
            }
            return vec![];
        }
        if m.class != Class::Request {
            return vec![];
        }
        let key = self.key();
        let signed_ok = m.has_integrity()
            && m.verify_integrity(raw, &key)
            && m.nonce() == Some(self.nonce.as_slice());
        if !m.has_integrity() {
            return vec![self.error(m, 401, true, None)];
        }
        if m.nonce() != Some(self.nonce.as_slice()) {
            return vec![self.error(m, 438, true, None)];
        }
        if !signed_ok {
            return vec![self.error(m, 401, true, None)];
        }
        if self.faults.stale_nonce_once {
            self.faults.stale_nonce_once = false;
            self.nonce_count += 1;
            self.nonce = format!("nonce-{}", self.nonce_count).into_bytes();
            return vec![self.error(m, 438, true, None)];
        }
        let sign = if self.faults.unsigned_success {
            None
        } else {
            Some(&key[..])
        };
        let mut b = Builder::new(m.method, Class::Success, m.txid);
        match m.method {
            Method::Allocate => {
                if self.faults.redirect {
                    return vec![self.error(m, 300, false, Some(&key))];
                }
                if let Some(code) = self.faults.reject_allocate {
                    return vec![self.error(m, code, false, Some(&key))];
                }
                if self.allocated {
                    return vec![self.error(m, 437, false, Some(&key))];
                }
                self.allocated = true;
                b.attr(&Attr::XorRelayedAddress(self.relayed))
                    .attr(&Attr::XorMappedAddress(self.client_addr))
                    .attr(&Attr::Lifetime(self.faults.lifetime.unwrap_or(600)));
            }
            Method::Refresh => {
                if self.faults.expire || !self.allocated {
                    return vec![self.error(m, 437, false, Some(&key))];
                }
                let life = m
                    .attrs
                    .iter()
                    .find_map(|a| match a {
                        Attr::Lifetime(l) => Some(*l),
                        _ => None,
                    })
                    .unwrap_or(600);
                if life == 0 {
                    self.allocated = false;
                }
                b.attr(&Attr::Lifetime(life));
            }
            Method::CreatePermission | Method::ChannelBind => {
                if !self.allocated {
                    return vec![self.error(m, 437, false, Some(&key))];
                }
                if self.faults.refuse_permissions {
                    return vec![self.error(m, 403, false, Some(&key))];
                }
                let Some(peer) = m.peer() else {
                    return vec![self.error(m, 400, false, Some(&key))];
                };
                self.permitted.push(peer.ip());
                if m.method == Method::ChannelBind {
                    let Some(n) = m.attrs.iter().find_map(|a| match a {
                        Attr::ChannelNumber(n) => Some(*n),
                        _ => None,
                    }) else {
                        return vec![self.error(m, 400, false, Some(&key))];
                    };
                    self.channels.insert(n, peer);
                }
            }
            _ => return vec![self.error(m, 400, false, Some(&key))],
        }
        vec![Out::Client(b.finish(sign, true))]
    }

    /// A datagram arrives at the relayed address from `peer`: what goes to the client.
    pub fn peer_sent(&mut self, peer: SocketAddr, data: &[u8], stream: bool) -> Vec<Out> {
        if !self.allocated || !self.permitted.contains(&peer.ip()) {
            return vec![];
        }
        if let Some((n, _)) = self.channels.iter().find(|(_, a)| **a == peer) {
            return vec![Out::Client(channel_data(*n, data, stream))];
        }
        let mut b = Builder::new(Method::Data, Class::Indication, crate::msg::new_txid());
        b.attr(&Attr::XorPeerAddress(peer))
            .attr(&Attr::Data(data.to_vec()));
        vec![Out::Client(b.finish(None, false))]
    }

    /// Whether the allocation exists.
    #[must_use]
    pub fn is_allocated(&self) -> bool {
        self.allocated
    }
}
