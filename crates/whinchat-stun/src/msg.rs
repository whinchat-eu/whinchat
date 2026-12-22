//! STUN messages: parsing, building, integrity, and the `ChannelData` framing.
//!
//! Parsing is strict and total: every length is checked against the buffer before it is used, the
//! number of attributes and the size of the message are bounded, and anything that does not
//! follow RFC 8489 (magic cookie, 4-byte alignment, length, address families, `FINGERPRINT`
//! position and value) is an error, not a guess.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

/// The magic cookie of RFC 8489.
pub const MAGIC: u32 = 0x2112_A442;
/// The length of the STUN header.
pub const HEADER: usize = 20;
/// The largest message or `ChannelData` frame accepted, header included: one `Data` attribute of
/// 32 KiB (the largest chunk the media pipe carries) and room for the other attributes.
pub const MAX_MESSAGE: usize = 32 * 1024 + 1024;
/// The most attributes a message may have.
pub const MAX_ATTRS: usize = 24;
/// The first and the last channel number a client may bind (RFC 8656, section 12).
pub const CHANNEL_MIN: u16 = 0x4000;
pub const CHANNEL_MAX: u16 = 0x4FFF;

/// The transaction id of a message.
pub type TxId = [u8; 12];

/// The class of a STUN message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Request,
    Indication,
    Success,
    Error,
}

/// The method of a STUN message (the ones this crate speaks; anything else is `Other`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Binding,
    Allocate,
    Refresh,
    Send,
    Data,
    CreatePermission,
    ChannelBind,
    Other(u16),
}

impl Method {
    fn code(self) -> u16 {
        match self {
            Self::Binding => 1,
            Self::Allocate => 3,
            Self::Refresh => 4,
            Self::Send => 6,
            Self::Data => 7,
            Self::CreatePermission => 8,
            Self::ChannelBind => 9,
            Self::Other(c) => c,
        }
    }

    fn from_code(c: u16) -> Self {
        match c {
            1 => Self::Binding,
            3 => Self::Allocate,
            4 => Self::Refresh,
            6 => Self::Send,
            7 => Self::Data,
            8 => Self::CreatePermission,
            9 => Self::ChannelBind,
            c => Self::Other(c),
        }
    }
}

fn type_code(method: Method, class: Class) -> u16 {
    let m = method.code();
    let c: u16 = match class {
        Class::Request => 0,
        Class::Indication => 1,
        Class::Success => 2,
        Class::Error => 3,
    };
    ((m & 0xf80) << 2) | ((m & 0x70) << 1) | (m & 0xf) | ((c & 1) << 4) | ((c & 2) << 7)
}

fn split_type(t: u16) -> (Method, Class) {
    let m = (t & 0xf) | ((t >> 1) & 0x70) | ((t >> 2) & 0xf80);
    let c = ((t >> 4) & 1) | ((t >> 7) & 2);
    let class = match c {
        0 => Class::Request,
        1 => Class::Indication,
        2 => Class::Success,
        _ => Class::Error,
    };
    (Method::from_code(m), class)
}

const T_MAPPED: u16 = 0x0001;
const T_USERNAME: u16 = 0x0006;
const T_INTEGRITY: u16 = 0x0008;
const T_ERROR: u16 = 0x0009;
const T_CHANNEL: u16 = 0x000C;
const T_LIFETIME: u16 = 0x000D;
const T_XOR_PEER: u16 = 0x0012;
const T_DATA: u16 = 0x0013;
const T_REALM: u16 = 0x0014;
const T_NONCE: u16 = 0x0015;
const T_XOR_RELAYED: u16 = 0x0016;
const T_FAMILY: u16 = 0x0017;
const T_TRANSPORT: u16 = 0x0019;
const T_DONT_FRAGMENT: u16 = 0x001A;
const T_XOR_MAPPED: u16 = 0x0020;
const T_FINGERPRINT: u16 = 0x8028;

/// The longest `USERNAME` (RFC 8489: 513 bytes).
pub const MAX_USERNAME: usize = 513;
/// The longest `REALM` or `NONCE` (RFC 8489: 127 characters, at most 763 bytes).
pub const MAX_REALM: usize = 763;
/// The longest reason phrase kept from an `ERROR-CODE`.
const MAX_REASON: usize = 128;

/// One attribute. Values that are secret or that are the media itself do not show in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub enum Attr {
    MappedAddress(SocketAddr),
    XorMappedAddress(SocketAddr),
    XorRelayedAddress(SocketAddr),
    XorPeerAddress(SocketAddr),
    Username(Vec<u8>),
    Realm(Vec<u8>),
    Nonce(Vec<u8>),
    ErrorCode {
        code: u16,
        reason: String,
    },
    Lifetime(u32),
    /// 17 is UDP, the only value RFC 8656 allows.
    RequestedTransport(u8),
    ChannelNumber(u16),
    Data(Vec<u8>),
    DontFragment,
    /// 1 is IPv4, 2 is IPv6.
    RequestedAddressFamily(u8),
    MessageIntegrity([u8; 20]),
    Fingerprint(u32),
    /// An attribute this crate does not know (only its type is kept).
    Unknown(u16),
}

impl std::fmt::Debug for Attr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MappedAddress(_) => f.write_str("MappedAddress"),
            Self::XorMappedAddress(_) => f.write_str("XorMappedAddress"),
            Self::XorRelayedAddress(_) => f.write_str("XorRelayedAddress"),
            Self::XorPeerAddress(_) => f.write_str("XorPeerAddress"),
            // The user name is a credential, the data is the media, the nonce and the integrity
            // value are session secrets of the exchange: none of them in a log.
            Self::Username(_) => f.write_str("Username(..)"),
            Self::Realm(r) => write!(f, "Realm({} bytes)", r.len()),
            Self::Nonce(_) => f.write_str("Nonce(..)"),
            Self::ErrorCode { code, .. } => write!(f, "ErrorCode({code})"),
            Self::Lifetime(s) => write!(f, "Lifetime({s})"),
            Self::RequestedTransport(t) => write!(f, "RequestedTransport({t})"),
            Self::ChannelNumber(n) => write!(f, "ChannelNumber({n})"),
            Self::Data(d) => write!(f, "Data({} bytes)", d.len()),
            Self::DontFragment => f.write_str("DontFragment"),
            Self::RequestedAddressFamily(x) => write!(f, "RequestedAddressFamily({x})"),
            Self::MessageIntegrity(_) => f.write_str("MessageIntegrity(..)"),
            Self::Fingerprint(_) => f.write_str("Fingerprint"),
            Self::Unknown(t) => write!(f, "Unknown({t:#06x})"),
        }
    }
}

/// Why a buffer is not a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Shorter than a header, or longer than [`MAX_MESSAGE`].
    Size,
    /// The first two bits are not `00`, or the magic cookie is wrong.
    NotStun,
    /// The length field does not match the buffer, or is not a multiple of four.
    Length,
    /// An attribute runs past the end, or its value has the wrong size for its type.
    Attribute,
    /// More than [`MAX_ATTRS`] attributes.
    TooManyAttributes,
    /// `FINGERPRINT` is not last, or its value is wrong.
    Fingerprint,
}

/// A parsed STUN message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub class: Class,
    pub method: Method,
    pub txid: TxId,
    pub attrs: Vec<Attr>,
    /// Where the `MESSAGE-INTEGRITY` attribute starts in the buffer that was parsed, if there is
    /// one: [`Message::verify_integrity`] needs the same buffer.
    integrity_at: Option<usize>,
}

fn read_addr(v: &[u8], xor: Option<&TxId>) -> Option<SocketAddr> {
    let family = *v.get(1)?;
    let port = u16::from_be_bytes([*v.get(2)?, *v.get(3)?]);
    let port = if xor.is_some() {
        port ^ (MAGIC >> 16) as u16
    } else {
        port
    };
    match (family, v.len()) {
        (1, 8) => {
            let mut a = [v[4], v[5], v[6], v[7]];
            if xor.is_some() {
                for (b, m) in a.iter_mut().zip(MAGIC.to_be_bytes()) {
                    *b ^= m;
                }
            }
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(a)), port))
        }
        (2, 20) => {
            let mut a: [u8; 16] = v[4..20].try_into().ok()?;
            if let Some(tx) = xor {
                let mut mask = [0u8; 16];
                mask[..4].copy_from_slice(&MAGIC.to_be_bytes());
                mask[4..].copy_from_slice(tx);
                for (b, m) in a.iter_mut().zip(mask) {
                    *b ^= m;
                }
            }
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(a)), port))
        }
        _ => None,
    }
}

fn write_addr(out: &mut Vec<u8>, addr: SocketAddr, xor: Option<&TxId>) {
    out.push(0);
    let port = if xor.is_some() {
        addr.port() ^ (MAGIC >> 16) as u16
    } else {
        addr.port()
    };
    match addr.ip() {
        IpAddr::V4(a) => {
            out.push(1);
            out.extend_from_slice(&port.to_be_bytes());
            let mut o = a.octets();
            if xor.is_some() {
                for (b, m) in o.iter_mut().zip(MAGIC.to_be_bytes()) {
                    *b ^= m;
                }
            }
            out.extend_from_slice(&o);
        }
        IpAddr::V6(a) => {
            out.push(2);
            out.extend_from_slice(&port.to_be_bytes());
            let mut o = a.octets();
            if let Some(tx) = xor {
                let mut mask = [0u8; 16];
                mask[..4].copy_from_slice(&MAGIC.to_be_bytes());
                mask[4..].copy_from_slice(tx);
                for (b, m) in o.iter_mut().zip(mask) {
                    *b ^= m;
                }
            }
            out.extend_from_slice(&o);
        }
    }
}

fn fingerprint_of(prefix: &[u8]) -> u32 {
    crc32fast::hash(prefix) ^ 0x5354_554e
}

impl Message {
    /// Parses one complete message (a datagram, or a frame from [`StreamDecoder`]).
    ///
    /// # Errors
    /// [`ParseError`].
    pub fn parse(buf: &[u8]) -> Result<Self, ParseError> {
        if buf.len() < HEADER || buf.len() > MAX_MESSAGE {
            return Err(ParseError::Size);
        }
        if buf[0] & 0xc0 != 0 || buf[4..8] != MAGIC.to_be_bytes() {
            return Err(ParseError::NotStun);
        }
        let len = usize::from(u16::from_be_bytes([buf[2], buf[3]]));
        if len % 4 != 0 || len != buf.len() - HEADER {
            return Err(ParseError::Length);
        }
        let (method, class) = split_type(u16::from_be_bytes([buf[0], buf[1]]));
        let txid: TxId = buf[8..20].try_into().map_err(|_| ParseError::Size)?;
        let mut attrs = Vec::new();
        let mut integrity_at = None;
        let mut fingerprint_seen = false;
        let mut count = 0usize;
        let mut at = HEADER;
        while at < buf.len() {
            if fingerprint_seen {
                // Nothing may follow the fingerprint.
                return Err(ParseError::Fingerprint);
            }
            let head = buf.get(at..at + 4).ok_or(ParseError::Attribute)?;
            let ty = u16::from_be_bytes([head[0], head[1]]);
            let alen = usize::from(u16::from_be_bytes([head[2], head[3]]));
            let padded = alen.div_ceil(4) * 4;
            let value = buf
                .get(at + 4..at + 4 + alen)
                .ok_or(ParseError::Attribute)?;
            if at + 4 + padded > buf.len() {
                return Err(ParseError::Attribute);
            }
            count += 1;
            if count > MAX_ATTRS {
                return Err(ParseError::TooManyAttributes);
            }
            if ty == T_FINGERPRINT {
                if alen != 4 {
                    return Err(ParseError::Attribute);
                }
                // The checksum covers the message with the length field up to and including the
                // fingerprint, which is the whole buffer.
                let want = u32::from_be_bytes([value[0], value[1], value[2], value[3]]);
                if fingerprint_of(&buf[..at]) != want {
                    return Err(ParseError::Fingerprint);
                }
                fingerprint_seen = true;
            } else if integrity_at.is_some() {
                // After `MESSAGE-INTEGRITY` only the fingerprint counts; the rest is ignored
                // (it is not covered by the integrity check).
            } else {
                attrs.push(parse_attr(ty, value, &txid)?);
                if ty == T_INTEGRITY {
                    integrity_at = Some(at);
                }
            }
            at += 4 + padded;
        }
        Ok(Self {
            class,
            method,
            txid,
            attrs,
            integrity_at,
        })
    }

    /// Whether the message carries `MESSAGE-INTEGRITY` and it verifies under `key` (the long-term
    /// key). `raw` must be the buffer this message was parsed from. Constant time.
    #[must_use]
    pub fn verify_integrity(&self, raw: &[u8], key: &[u8]) -> bool {
        let Some(at) = self.integrity_at else {
            return false;
        };
        let Some(Attr::MessageIntegrity(want)) = self
            .attrs
            .iter()
            .find(|a| matches!(a, Attr::MessageIntegrity(_)))
        else {
            return false;
        };
        let Some(prefix) = raw.get(..at) else {
            return false;
        };
        if raw.len() < at + 24 {
            return false;
        }
        // The length field counts up to the end of the integrity attribute.
        let Ok(len) = u16::try_from(at + 24 - HEADER) else {
            return false;
        };
        let Ok(mut mac) = Hmac::<Sha1>::new_from_slice(key) else {
            return false;
        };
        mac.update(&raw[..2]);
        mac.update(&len.to_be_bytes());
        mac.update(&prefix[4..]);
        mac.verify_slice(want).is_ok()
    }

    /// Whether the message has an integrity attribute (verified or not).
    #[must_use]
    pub fn has_integrity(&self) -> bool {
        self.integrity_at.is_some()
    }

    fn find<T>(&self, f: impl Fn(&Attr) -> Option<T>) -> Option<T> {
        self.attrs.iter().find_map(f)
    }

    #[must_use]
    pub fn xor_mapped(&self) -> Option<SocketAddr> {
        self.find(|a| match a {
            Attr::XorMappedAddress(s) => Some(*s),
            _ => None,
        })
    }

    /// The reflexive address of a `Binding` answer: `XOR-MAPPED-ADDRESS`, or the old
    /// `MAPPED-ADDRESS` of RFC 3489 servers.
    #[must_use]
    pub fn mapped(&self) -> Option<SocketAddr> {
        self.xor_mapped().or_else(|| {
            self.find(|a| match a {
                Attr::MappedAddress(s) => Some(*s),
                _ => None,
            })
        })
    }

    #[must_use]
    pub fn relayed(&self) -> Option<SocketAddr> {
        self.find(|a| match a {
            Attr::XorRelayedAddress(s) => Some(*s),
            _ => None,
        })
    }

    #[must_use]
    pub fn peer(&self) -> Option<SocketAddr> {
        self.find(|a| match a {
            Attr::XorPeerAddress(s) => Some(*s),
            _ => None,
        })
    }

    #[must_use]
    pub fn lifetime(&self) -> Option<u32> {
        self.find(|a| match a {
            Attr::Lifetime(s) => Some(*s),
            _ => None,
        })
    }

    #[must_use]
    pub fn realm(&self) -> Option<&[u8]> {
        self.attrs.iter().find_map(|a| match a {
            Attr::Realm(v) => Some(v.as_slice()),
            _ => None,
        })
    }

    #[must_use]
    pub fn nonce(&self) -> Option<&[u8]> {
        self.attrs.iter().find_map(|a| match a {
            Attr::Nonce(v) => Some(v.as_slice()),
            _ => None,
        })
    }

    #[must_use]
    pub fn data(&self) -> Option<&[u8]> {
        self.attrs.iter().find_map(|a| match a {
            Attr::Data(v) => Some(v.as_slice()),
            _ => None,
        })
    }

    /// The `ERROR-CODE` of an error response.
    #[must_use]
    pub fn error_code(&self) -> Option<u16> {
        self.find(|a| match a {
            Attr::ErrorCode { code, .. } => Some(*code),
            _ => None,
        })
    }

    /// Whether an attribute that a receiver must understand (type below `0x8000`) is unknown.
    #[must_use]
    pub fn has_unknown_required(&self) -> bool {
        self.attrs
            .iter()
            .any(|a| matches!(a, Attr::Unknown(t) if *t < 0x8000))
    }
}

fn parse_attr(ty: u16, v: &[u8], txid: &TxId) -> Result<Attr, ParseError> {
    let bad = ParseError::Attribute;
    Ok(match ty {
        T_MAPPED => Attr::MappedAddress(read_addr(v, None).ok_or(bad)?),
        T_XOR_MAPPED => Attr::XorMappedAddress(read_addr(v, Some(txid)).ok_or(bad)?),
        T_XOR_RELAYED => Attr::XorRelayedAddress(read_addr(v, Some(txid)).ok_or(bad)?),
        T_XOR_PEER => Attr::XorPeerAddress(read_addr(v, Some(txid)).ok_or(bad)?),
        T_USERNAME if v.len() <= MAX_USERNAME => Attr::Username(v.to_vec()),
        T_REALM if v.len() <= MAX_REALM => Attr::Realm(v.to_vec()),
        T_NONCE if v.len() <= MAX_REALM => Attr::Nonce(v.to_vec()),
        T_ERROR => {
            if v.len() < 4 || v[0] != 0 || v[1] != 0 {
                return Err(bad);
            }
            let (class, number) = (u16::from(v[2] & 0x07), u16::from(v[3]));
            if !(3..=6).contains(&class) || number > 99 {
                return Err(bad);
            }
            let reason: String = String::from_utf8_lossy(&v[4..])
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_REASON)
                .collect();
            Attr::ErrorCode {
                code: class * 100 + number,
                reason,
            }
        }
        T_LIFETIME if v.len() == 4 => Attr::Lifetime(u32::from_be_bytes([v[0], v[1], v[2], v[3]])),
        T_TRANSPORT if v.len() == 4 => Attr::RequestedTransport(v[0]),
        T_CHANNEL if v.len() == 4 => Attr::ChannelNumber(u16::from_be_bytes([v[0], v[1]])),
        T_DATA => Attr::Data(v.to_vec()),
        T_DONT_FRAGMENT if v.is_empty() => Attr::DontFragment,
        T_FAMILY if v.len() == 4 => Attr::RequestedAddressFamily(v[0]),
        T_INTEGRITY if v.len() == 20 => Attr::MessageIntegrity(v.try_into().map_err(|_| bad)?),
        T_USERNAME | T_REALM | T_NONCE | T_LIFETIME | T_TRANSPORT | T_CHANNEL | T_DONT_FRAGMENT
        | T_FAMILY | T_INTEGRITY => return Err(bad),
        other => Attr::Unknown(other),
    })
}

/// Builds a message.
#[derive(Debug)]
pub struct Builder {
    class: Class,
    method: Method,
    txid: TxId,
    body: Vec<u8>,
}

impl Builder {
    #[must_use]
    pub fn new(method: Method, class: Class, txid: TxId) -> Self {
        Self {
            class,
            method,
            txid,
            body: Vec::new(),
        }
    }

    /// Adds an attribute of any type with these exact bytes (tests and fuzzing build hostile
    /// messages with it).
    pub fn raw(&mut self, ty: u16, value: &[u8]) {
        self.body.extend_from_slice(&ty.to_be_bytes());
        // (A value is at most 64 KiB; callers pass bounded data.)
        self.body
            .extend_from_slice(&u16::try_from(value.len()).unwrap_or(u16::MAX).to_be_bytes());
        self.body.extend_from_slice(value);
        while !self.body.len().is_multiple_of(4) {
            self.body.push(0);
        }
    }

    /// Adds an attribute. `MessageIntegrity`, `Fingerprint` and `Unknown` are added by
    /// [`Builder::finish`] or not at all.
    pub fn attr(&mut self, attr: &Attr) -> &mut Self {
        let mut v = Vec::new();
        let ty = match attr {
            Attr::MappedAddress(a) => {
                write_addr(&mut v, *a, None);
                T_MAPPED
            }
            Attr::XorMappedAddress(a) => {
                write_addr(&mut v, *a, Some(&self.txid));
                T_XOR_MAPPED
            }
            Attr::XorRelayedAddress(a) => {
                write_addr(&mut v, *a, Some(&self.txid));
                T_XOR_RELAYED
            }
            Attr::XorPeerAddress(a) => {
                write_addr(&mut v, *a, Some(&self.txid));
                T_XOR_PEER
            }
            Attr::Username(b) => {
                v.extend_from_slice(b);
                T_USERNAME
            }
            Attr::Realm(b) => {
                v.extend_from_slice(b);
                T_REALM
            }
            Attr::Nonce(b) => {
                v.extend_from_slice(b);
                T_NONCE
            }
            Attr::ErrorCode { code, reason } => {
                v.extend_from_slice(&[0, 0, (code / 100) as u8, (code % 100) as u8]);
                v.extend_from_slice(reason.as_bytes());
                T_ERROR
            }
            Attr::Lifetime(s) => {
                v.extend_from_slice(&s.to_be_bytes());
                T_LIFETIME
            }
            Attr::RequestedTransport(t) => {
                v.extend_from_slice(&[*t, 0, 0, 0]);
                T_TRANSPORT
            }
            Attr::ChannelNumber(n) => {
                v.extend_from_slice(&n.to_be_bytes());
                v.extend_from_slice(&[0, 0]);
                T_CHANNEL
            }
            Attr::Data(d) => {
                v.extend_from_slice(d);
                T_DATA
            }
            Attr::DontFragment => T_DONT_FRAGMENT,
            Attr::RequestedAddressFamily(f) => {
                v.extend_from_slice(&[*f, 0, 0, 0]);
                T_FAMILY
            }
            Attr::MessageIntegrity(_) | Attr::Fingerprint(_) | Attr::Unknown(_) => return self,
        };
        self.raw(ty, &v);
        self
    }

    /// The bytes of the message, with `MESSAGE-INTEGRITY` under `key` when one is given and a
    /// `FINGERPRINT` when asked for.
    #[must_use]
    pub fn finish(&self, key: Option<&[u8]>, fingerprint: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + self.body.len() + 32);
        out.extend_from_slice(&type_code(self.method, self.class).to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&MAGIC.to_be_bytes());
        out.extend_from_slice(&self.txid);
        out.extend_from_slice(&self.body);
        let set_len = |out: &mut Vec<u8>| {
            let len = u16::try_from(out.len() - HEADER).unwrap_or(u16::MAX);
            out[2..4].copy_from_slice(&len.to_be_bytes());
        };
        if let Some(key) = key {
            // The length field already counts the integrity attribute while it is computed.
            out.extend_from_slice(&[0, 0, 0, 0]);
            out.extend_from_slice(&[0; 20]);
            set_len(&mut out);
            let at = out.len() - 24;
            if let Ok(mut mac) = Hmac::<Sha1>::new_from_slice(key) {
                mac.update(&out[..at]);
                let tag = mac.finalize().into_bytes();
                out[at..at + 4].copy_from_slice(&[0x00, 0x08, 0x00, 0x14]);
                out[at + 4..].copy_from_slice(&tag);
            }
        }
        if fingerprint {
            out.extend_from_slice(&[0x80, 0x28, 0x00, 0x04, 0, 0, 0, 0]);
            set_len(&mut out);
            let at = out.len() - 8;
            let crc = fingerprint_of(&out[..at]);
            out[at + 4..].copy_from_slice(&crc.to_be_bytes());
        }
        set_len(&mut out);
        out
    }
}

/// A random transaction id.
#[must_use]
pub fn new_txid() -> TxId {
    let mut t = [0u8; 12];
    // (The system's random source does not fail in practice; a zero id would only make a
    // response unmatchable, never accepted wrongly.)
    let _ = getrandom::fill(&mut t);
    t
}

/// The long-term credential key of RFC 8489: `MD5(username ":" realm ":" password)`.
#[must_use]
pub fn long_term_key(username: &[u8], realm: &[u8], password: &[u8]) -> [u8; 16] {
    use md5::{Digest, Md5};
    let mut h = Md5::new();
    h.update(username);
    h.update(b":");
    h.update(realm);
    h.update(b":");
    h.update(password);
    h.finalize().into()
}

/// Wraps `data` into a `ChannelData` frame. `pad` rounds the frame up to a multiple of four
/// (required on a stream, optional on a datagram).
#[must_use]
pub fn channel_data(channel: u16, data: &[u8], pad: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + data.len() + 3);
    out.extend_from_slice(&channel.to_be_bytes());
    out.extend_from_slice(&u16::try_from(data.len()).unwrap_or(u16::MAX).to_be_bytes());
    out.extend_from_slice(data);
    while pad && !out.len().is_multiple_of(4) {
        out.push(0);
    }
    out
}

/// A `ChannelData` frame taken apart: the channel and the data (the padding of a datagram is
/// not part of the data).
///
/// # Errors
/// [`ParseError`].
pub fn parse_channel_data(buf: &[u8]) -> Result<(u16, &[u8]), ParseError> {
    if buf.len() < 4 || buf.len() > MAX_MESSAGE {
        return Err(ParseError::Size);
    }
    let channel = u16::from_be_bytes([buf[0], buf[1]]);
    if !(CHANNEL_MIN..=CHANNEL_MAX).contains(&channel) {
        return Err(ParseError::NotStun);
    }
    let len = usize::from(u16::from_be_bytes([buf[2], buf[3]]));
    let data = buf.get(4..4 + len).ok_or(ParseError::Length)?;
    Ok((channel, data))
}

/// What the first byte of a packet says it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Stun,
    ChannelData,
    Other,
}

#[must_use]
pub fn kind_of(buf: &[u8]) -> Kind {
    match buf.first().map(|b| b >> 6) {
        Some(0) => Kind::Stun,
        Some(1) => Kind::ChannelData,
        _ => Kind::Other,
    }
}

/// Splits a byte stream (TCP, TLS) into STUN messages and `ChannelData` frames. The buffer is
/// bounded: a frame larger than [`MAX_MESSAGE`] or a byte that starts neither kind of frame ends
/// the stream (it cannot be resynchronised).
#[derive(Debug, Default)]
pub struct StreamDecoder {
    buf: Vec<u8>,
    broken: bool,
}

impl StreamDecoder {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds received bytes.
    ///
    /// # Errors
    /// [`ParseError`]: the stream is out of step and must be closed.
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), ParseError> {
        if self.broken {
            return Err(ParseError::Length);
        }
        // The buffer never holds more than one frame and the chunk that completes it.
        if self.buf.len() + bytes.len() > 2 * MAX_MESSAGE + 4 {
            self.broken = true;
            return Err(ParseError::Size);
        }
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    /// The next complete frame (STUN message bytes, or a `ChannelData` frame without the stream
    /// padding), if there is one.
    ///
    /// # Errors
    /// [`ParseError`]: the stream is out of step and must be closed.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, ParseError> {
        if self.broken {
            return Err(ParseError::Length);
        }
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let len = usize::from(u16::from_be_bytes([self.buf[2], self.buf[3]]));
        let (total, keep) = match kind_of(&self.buf) {
            Kind::Stun => (HEADER + len, HEADER + len),
            Kind::ChannelData => (4 + len.div_ceil(4) * 4, 4 + len),
            Kind::Other => {
                self.broken = true;
                return Err(ParseError::NotStun);
            }
        };
        if keep > MAX_MESSAGE {
            self.broken = true;
            return Err(ParseError::Size);
        }
        if self.buf.len() < total {
            return Ok(None);
        }
        let frame = self.buf[..keep].to_vec();
        self.buf.drain(..total);
        Ok(Some(frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tx() -> TxId {
        [7; 12]
    }

    #[test]
    fn type_codes_follow_the_rfc() {
        // RFC 8489 examples: Binding request 0x0001, success 0x0101, error 0x0111; Allocate
        // request 0x0003, success 0x0103; Data indication 0x0017; ChannelBind request 0x0009.
        assert_eq!(type_code(Method::Binding, Class::Request), 0x0001);
        assert_eq!(type_code(Method::Binding, Class::Success), 0x0101);
        assert_eq!(type_code(Method::Binding, Class::Error), 0x0111);
        assert_eq!(type_code(Method::Allocate, Class::Success), 0x0103);
        assert_eq!(type_code(Method::Data, Class::Indication), 0x0017);
        assert_eq!(type_code(Method::Send, Class::Indication), 0x0016);
        assert_eq!(type_code(Method::ChannelBind, Class::Request), 0x0009);
        for m in [
            Method::Binding,
            Method::Allocate,
            Method::Refresh,
            Method::Send,
            Method::Data,
            Method::CreatePermission,
            Method::ChannelBind,
        ] {
            for c in [
                Class::Request,
                Class::Indication,
                Class::Success,
                Class::Error,
            ] {
                assert_eq!(split_type(type_code(m, c)), (m, c));
            }
        }
    }

    fn decode(s: &str) -> Vec<u8> {
        let s: String = s.chars().filter(char::is_ascii_hexdigit).collect();
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn rfc5769_sample_request() {
        // RFC 5769 section 2.1, verbatim. Short-term password "VOkJxbRl1RmTxUk/WvJxBt".
        let packet = decode(
            "000100582112a442b7e7a701bc34d686fa87dfae\
             802200105354554e20746573742063 6c69656e74\
             002400046e0001ff\
             80290008932ff9b151263b36\
             000600096576746a3a68367659202020\
             000800149aeaa70cbfd8cb56781ef2b5b2d3f249c1b571a2\
             80280004e57a3bcf",
        );
        let m = Message::parse(&packet).expect("parses");
        assert_eq!((m.class, m.method), (Class::Request, Method::Binding));
        assert!(m.verify_integrity(&packet, b"VOkJxbRl1RmTxUk/WvJxBt"));
        assert!(!m.verify_integrity(&packet, b"another password"));
        // One flipped bit anywhere breaks the fingerprint, hence the parse.
        let mut bad = packet.clone();
        bad[30] ^= 1;
        assert!(Message::parse(&bad).is_err());
    }

    #[test]
    fn xor_mapped_address_round_trip_v4_and_v6() {
        for addr in [
            "192.0.2.1:32853".parse::<SocketAddr>().unwrap(),
            "[2001:db8:1234:5678:11:2233:4455:6677]:32853"
                .parse()
                .unwrap(),
        ] {
            let mut b = Builder::new(Method::Binding, Class::Success, tx());
            b.attr(&Attr::XorMappedAddress(addr));
            let bytes = b.finish(None, true);
            let m = Message::parse(&bytes).expect("parses");
            assert_eq!(m.xor_mapped(), Some(addr));
        }
    }

    #[test]
    fn integrity_round_trip_and_tamper() {
        let key = long_term_key(b"user", b"example.org", b"secret");
        let mut b = Builder::new(Method::Allocate, Class::Request, tx());
        b.attr(&Attr::RequestedTransport(17))
            .attr(&Attr::Username(b"user".to_vec()))
            .attr(&Attr::Realm(b"example.org".to_vec()))
            .attr(&Attr::Nonce(b"abc".to_vec()));
        let bytes = b.finish(Some(&key), true);
        let m = Message::parse(&bytes).expect("parses");
        assert!(m.verify_integrity(&bytes, &key));
        assert!(!m.verify_integrity(&bytes, b"other"));
        // Without a fingerprint too.
        let bytes = b.finish(Some(&key), false);
        let m = Message::parse(&bytes).expect("parses");
        assert!(m.verify_integrity(&bytes, &key));
        // Altering a covered byte (the nonce) is caught by the integrity check.
        let mut t = bytes.clone();
        let at = t.len() - 24 - 4;
        t[at] ^= 0x20;
        let m = Message::parse(&t).expect("still well formed");
        assert!(!m.verify_integrity(&t, &key));
    }

    #[test]
    fn long_term_key_is_md5() {
        // MD5("user:realm:pass") = 8493fbc53ba582fb4c044c456bdc40eb (RFC 8489, appendix B style).
        let k = long_term_key(b"user", b"realm", b"pass");
        assert_eq!(
            k.iter().map(|b| format!("{b:02x}")).collect::<String>(),
            "8493fbc53ba582fb4c044c456bdc40eb"
        );
    }

    #[test]
    fn error_code_round_trip() {
        let mut b = Builder::new(Method::Allocate, Class::Error, tx());
        b.attr(&Attr::ErrorCode {
            code: 438,
            reason: "Stale Nonce".into(),
        });
        let m = Message::parse(&b.finish(None, false)).unwrap();
        assert_eq!(m.error_code(), Some(438));
    }

    #[test]
    fn hostile_messages_are_errors() {
        let good = {
            let mut b = Builder::new(Method::Binding, Class::Request, tx());
            b.attr(&Attr::Username(b"abc".to_vec()));
            b.finish(None, false)
        };
        assert!(Message::parse(&good).is_ok());
        // Too short, too long.
        assert_eq!(Message::parse(&good[..19]), Err(ParseError::Size));
        assert_eq!(
            Message::parse(&vec![0; MAX_MESSAGE + 1]),
            Err(ParseError::Size)
        );
        // Not STUN: top bits, cookie.
        let mut m = good.clone();
        m[0] |= 0x40;
        assert_eq!(Message::parse(&m), Err(ParseError::NotStun));
        let mut m = good.clone();
        m[4] ^= 1;
        assert_eq!(Message::parse(&m), Err(ParseError::NotStun));
        // Length field: odd, larger, smaller than the buffer.
        for len in [1u16, 4, 100, 0xffff] {
            let mut m = good.clone();
            m[2..4].copy_from_slice(&len.to_be_bytes());
            assert!(Message::parse(&m).is_err(), "{len}");
        }
        // An attribute that runs past the end.
        let mut m = good.clone();
        m[22..24].copy_from_slice(&0x00ffu16.to_be_bytes());
        assert_eq!(Message::parse(&m), Err(ParseError::Attribute));
        // Address attribute with a wrong family and a wrong length.
        for value in [
            vec![0, 3, 0, 0, 1, 2, 3, 4],
            vec![0, 1, 0, 0, 1, 2, 3],
            vec![],
        ] {
            let mut b = Builder::new(Method::Binding, Class::Success, tx());
            b.raw(T_XOR_MAPPED, &value);
            assert_eq!(
                Message::parse(&b.finish(None, false)),
                Err(ParseError::Attribute)
            );
        }
        // Error codes outside 300..699.
        for code in [[0u8, 0, 2, 0], [0, 0, 7, 0], [0, 0, 3, 100], [1, 0, 4, 0]] {
            let mut b = Builder::new(Method::Binding, Class::Error, tx());
            b.raw(T_ERROR, &code);
            assert!(Message::parse(&b.finish(None, false)).is_err());
        }
        // Too many attributes.
        let mut b = Builder::new(Method::Binding, Class::Request, tx());
        for _ in 0..=MAX_ATTRS {
            b.raw(0x8022, b"abcd");
        }
        assert_eq!(
            Message::parse(&b.finish(None, false)),
            Err(ParseError::TooManyAttributes)
        );
        // An attribute after the fingerprint.
        let mut f = {
            let b = Builder::new(Method::Binding, Class::Request, tx());
            b.finish(None, true)
        };
        f.extend_from_slice(&[0x80, 0x22, 0, 0]);
        let len = u16::try_from(f.len() - HEADER).unwrap();
        f[2..4].copy_from_slice(&len.to_be_bytes());
        assert_eq!(Message::parse(&f), Err(ParseError::Fingerprint));
        // An oversized username.
        let mut b = Builder::new(Method::Binding, Class::Request, tx());
        b.raw(T_USERNAME, &[b'a'; MAX_USERNAME + 1]);
        assert_eq!(
            Message::parse(&b.finish(None, false)),
            Err(ParseError::Attribute)
        );
    }

    #[test]
    fn every_prefix_and_bit_flip_of_a_message_is_handled() {
        let key = long_term_key(b"u", b"r", b"p");
        let mut b = Builder::new(Method::CreatePermission, Class::Request, tx());
        b.attr(&Attr::XorPeerAddress("198.51.100.4:7".parse().unwrap()))
            .attr(&Attr::Data(vec![1, 2, 3, 4, 5]));
        let bytes = b.finish(Some(&key), true);
        for n in 0..bytes.len() {
            let _ = Message::parse(&bytes[..n]);
        }
        // Any flipped bit makes the fingerprint (a parse error) or the integrity check fail,
        // except in the attributes after the integrity value, which are not covered by it.
        let covered = bytes.len() - 8 - 24;
        for i in 0..bytes.len() * 8 {
            let mut m = bytes.clone();
            m[i / 8] ^= 1 << (i % 8);
            if let Ok(parsed) = Message::parse(&m) {
                assert!(
                    !parsed.verify_integrity(&m, &key) || i / 8 >= covered,
                    "bit {i}"
                );
            }
        }
    }

    #[test]
    fn channel_data_round_trip() {
        let f = channel_data(0x4001, b"hello", true);
        assert_eq!(f.len() % 4, 0);
        assert_eq!(parse_channel_data(&f).unwrap(), (0x4001, &b"hello"[..]));
        assert!(parse_channel_data(&channel_data(0x3fff, b"x", false)).is_err());
        assert!(parse_channel_data(&channel_data(0x5000, b"x", false)).is_err());
        // A length that is larger than the frame.
        let mut g = channel_data(0x4001, b"hello", false);
        g[3] = 200;
        assert_eq!(parse_channel_data(&g), Err(ParseError::Length));
    }

    #[test]
    fn stream_decoder_splits_mixed_frames_byte_by_byte() {
        let stun = Builder::new(Method::Binding, Class::Request, tx()).finish(None, true);
        let cd = channel_data(0x4002, b"abcde", true);
        let mut all = stun.clone();
        all.extend_from_slice(&cd);
        all.extend_from_slice(&stun);
        let mut d = StreamDecoder::new();
        let mut frames = Vec::new();
        for b in &all {
            d.push(&[*b]).unwrap();
            while let Some(f) = d.next_frame().unwrap() {
                frames.push(f);
            }
        }
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0], stun);
        assert_eq!(parse_channel_data(&frames[1]).unwrap().1, b"abcde");
    }

    #[test]
    fn stream_decoder_refuses_garbage_and_huge_frames() {
        let mut d = StreamDecoder::new();
        d.push(&[0xff, 0, 0, 0]).unwrap();
        assert_eq!(d.next_frame(), Err(ParseError::NotStun));
        assert!(d.push(&[0]).is_err());
        // A STUN header that announces more than the maximum.
        let mut d = StreamDecoder::new();
        let mut h = vec![0, 1, 0xff, 0xfc];
        h.extend_from_slice(&MAGIC.to_be_bytes());
        h.extend_from_slice(&[0; 12]);
        d.push(&h).unwrap();
        assert_eq!(d.next_frame(), Err(ParseError::Size));
        // Pushing without end is bounded.
        let mut d = StreamDecoder::new();
        let chunk = vec![0u8; MAX_MESSAGE];
        let mut failed = false;
        for _ in 0..4 {
            failed |= d.push(&chunk).is_err();
        }
        assert!(failed);
    }

    #[test]
    fn debug_never_shows_credentials_or_media() {
        let a = Attr::Username(b"secret-user".to_vec());
        let d = Attr::Data(b"media bytes".to_vec());
        let s = format!("{a:?} {d:?}");
        assert!(!s.contains("secret") && !s.contains("media bytes"), "{s}");
    }
}
