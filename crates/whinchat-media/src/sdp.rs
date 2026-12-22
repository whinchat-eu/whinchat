//! Our own thin validator for what a peer or a server sends before an engine sees it: SDP
//! (RFC 8866) and ICE candidate lines (RFC 8839).
//!
//! An engine parses these with a general parser written for compatibility; this validator is
//! written for refusal. It checks sizes and characters, allows only the attributes a WebRTC call
//! needs (unknown ones are dropped, as SDP allows), refuses plain RTP and SDES (a call without a
//! DTLS fingerprint is no call), and keeps candidates that would make this device send packets to
//! its own host or to link-local services (loopback, link-local, unspecified, multicast, port 0)
//! out of the engine. The result is a *sanitized* text; the engine only gets that.
//!
//! Everything is total: no input panics, and the work is linear in the (bounded) input.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use whinchat_protocol::calls::MAX_SIGNAL_BYTES;

use crate::proto::MAX_CANDIDATE_BYTES;

/// The most lines of an SDP.
pub const MAX_LINES: usize = 1500;
/// The longest line in bytes.
pub const MAX_LINE_BYTES: usize = 2048;
/// The most media sections.
pub const MAX_MEDIA_SECTIONS: usize = 8;
/// The most attribute lines of one media section.
pub const MAX_ATTRIBUTES_PER_SECTION: usize = 300;
/// The most candidates kept from one SDP (the rest are dropped).
pub const MAX_SDP_CANDIDATES: usize = 64;

/// Why an SDP is refused as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SdpError {
    /// More than `MAX_SIGNAL_BYTES`.
    TooLarge,
    TooManyLines,
    LineTooLong,
    /// A character outside printable ASCII (a NUL, a control character, UTF-8).
    BadCharacter,
    /// A line that is not `<type>=<value>`, or an empty line, or a type that is not allowed.
    BadLine,
    /// The first line is not `v=0`.
    MissingVersion,
    TooManySections,
    TooManyAttributes,
    /// A media type other than audio, video and application, or a media line that is not
    /// well-formed.
    BadMedia,
    /// Plain RTP (`RTP/AVP`) or SDES (`a=crypto`, `RTP/SAVP`): only DTLS-SRTP is accepted.
    NotDtlsSrtp,
    /// No `a=fingerprint` for a media section.
    MissingFingerprint,
    BadFingerprint,
    BadConnection,
    BadIce,
}

/// What a valid SDP contains, and its sanitized text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SdpInfo {
    /// The lines that were kept, joined with CRLF. The only text an engine may see.
    pub sanitized: String,
    pub audio: usize,
    pub video: usize,
    pub application: usize,
    /// Candidates kept.
    pub candidates: usize,
    /// Attribute lines dropped (unknown ones, refused candidates).
    pub dropped: usize,
}

/// Attributes a call needs. Anything else is dropped.
const ALLOWED: &[&str] = &[
    "group",
    "msid-semantic",
    "ice-ufrag",
    "ice-pwd",
    "ice-options",
    "ice-lite",
    "fingerprint",
    "setup",
    "mid",
    "extmap",
    "extmap-allow-mixed",
    "sendrecv",
    "sendonly",
    "recvonly",
    "inactive",
    "msid",
    "rtcp",
    "rtcp-mux",
    "rtcp-mux-only",
    "rtcp-rsize",
    "rtpmap",
    "fmtp",
    "rtcp-fb",
    "ssrc",
    "ssrc-group",
    "candidate",
    "end-of-candidates",
    "simulcast",
    "rid",
    "sctp-port",
    "max-message-size",
    "bundle-only",
    "ptime",
    "maxptime",
    "tls-id",
    "content",
];

fn printable(s: &str) -> bool {
    s.bytes().all(|b| (0x20..0x7f).contains(&b))
}

fn ice_chars(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

fn fingerprint_ok(value: &str) -> bool {
    let Some((hash, hex)) = value.split_once(' ') else {
        return false;
    };
    let bytes = match hash.to_ascii_lowercase().as_str() {
        "sha-256" => 32,
        "sha-384" => 48,
        "sha-512" => 64,
        _ => return false,
    };
    let parts: Vec<&str> = hex.split(':').collect();
    parts.len() == bytes
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn connection_ok(value: &str) -> bool {
    let mut it = value.split(' ');
    let (Some("IN"), Some(family), Some(addr), None) = (it.next(), it.next(), it.next(), it.next())
    else {
        return false;
    };
    // `addr/ttl` only for multicast, which no call uses: refuse it with the rest.
    match family {
        "IP4" => addr.parse::<Ipv4Addr>().is_ok(),
        "IP6" => addr.parse::<Ipv6Addr>().is_ok(),
        _ => false,
    }
}

/// Section state while the lines are read.
#[derive(Default)]
struct Section {
    fingerprint: bool,
    attributes: usize,
}

/// Checks `text` and returns it reduced to what a call needs.
///
/// FUZZ: entry point (`media_sdp`).
///
/// # Errors
/// [`SdpError`].
pub fn validate_sdp(text: &str) -> Result<SdpInfo, SdpError> {
    if text.len() > MAX_SIGNAL_BYTES {
        return Err(SdpError::TooLarge);
    }
    let mut out = String::with_capacity(text.len().min(MAX_SIGNAL_BYTES));
    let mut info = SdpInfo {
        sanitized: String::new(),
        audio: 0,
        video: 0,
        application: 0,
        candidates: 0,
        dropped: 0,
    };
    let mut lines = 0usize;
    let mut session = Section::default();
    let mut sections: Vec<Section> = Vec::new();
    let body = text.strip_suffix('\n').unwrap_or(text);
    for raw in body.split('\n') {
        lines += 1;
        if lines > MAX_LINES {
            return Err(SdpError::TooManyLines);
        }
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.len() > MAX_LINE_BYTES {
            return Err(SdpError::LineTooLong);
        }
        if !printable(line) {
            return Err(SdpError::BadCharacter);
        }
        if lines == 1 && line != "v=0" {
            return Err(SdpError::MissingVersion);
        }
        let (kind, value) = match line.as_bytes() {
            [k, b'=', ..] => (*k, &line[2..]),
            _ => return Err(SdpError::BadLine),
        };
        match kind {
            b'v' | b'o' | b's' | b'i' | b't' | b'b' | b'r' | b'z' | b'u' | b'e' | b'p' => {}
            b'c' => {
                if !connection_ok(value) {
                    return Err(SdpError::BadConnection);
                }
            }
            // `k=` carries a key in the clear: never.
            b'm' => {
                let mut it = value.split(' ');
                let (Some(media), Some(port), Some(proto)) = (it.next(), it.next(), it.next())
                else {
                    return Err(SdpError::BadMedia);
                };
                if port
                    .split('/')
                    .next()
                    .is_none_or(|p| p.parse::<u16>().is_err())
                {
                    return Err(SdpError::BadMedia);
                }
                let dtls = proto.contains("DTLS") || proto.contains("SAVPF");
                match (media, proto) {
                    ("audio" | "video", p) if p.starts_with("UDP/TLS/RTP/SAVP") => {
                        if media == "audio" {
                            info.audio += 1;
                        } else {
                            info.video += 1;
                        }
                    }
                    ("application", p) if p.contains("DTLS/SCTP") => info.application += 1,
                    ("audio" | "video" | "application", _) if !dtls => {
                        return Err(SdpError::NotDtlsSrtp);
                    }
                    _ => return Err(SdpError::BadMedia),
                }
                if sections.len() == MAX_MEDIA_SECTIONS {
                    return Err(SdpError::TooManySections);
                }
                sections.push(Section::default());
            }
            b'a' => {
                let section = sections.last_mut().unwrap_or(&mut session);
                section.attributes += 1;
                if section.attributes > MAX_ATTRIBUTES_PER_SECTION {
                    return Err(SdpError::TooManyAttributes);
                }
                let (name, arg) = match value.split_once(':') {
                    Some((n, a)) => (n, Some(a)),
                    None => (value, None),
                };
                if name == "crypto" {
                    return Err(SdpError::NotDtlsSrtp);
                }
                if !ALLOWED.contains(&name) {
                    info.dropped += 1;
                    continue;
                }
                match (name, arg) {
                    ("fingerprint", Some(a)) => {
                        if !fingerprint_ok(a) {
                            return Err(SdpError::BadFingerprint);
                        }
                        section.fingerprint = true;
                    }
                    ("fingerprint", None) => return Err(SdpError::BadFingerprint),
                    ("ice-ufrag", Some(a)) if !ice_chars(a, 4, 256) => {
                        return Err(SdpError::BadIce);
                    }
                    ("ice-pwd", Some(a)) if !ice_chars(a, 22, 256) => {
                        return Err(SdpError::BadIce);
                    }
                    ("candidate", Some(a)) => {
                        let keep = info.candidates < MAX_SDP_CANDIDATES
                            && validate_candidate(&format!("candidate:{a}")).is_ok();
                        if keep {
                            info.candidates += 1;
                        } else {
                            info.dropped += 1;
                            continue;
                        }
                    }
                    ("candidate", None) => {
                        info.dropped += 1;
                        continue;
                    }
                    _ => {}
                }
            }
            _ => return Err(SdpError::BadLine),
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    if lines == 0 || !out.starts_with("v=0\r\n") {
        return Err(SdpError::MissingVersion);
    }
    if sections.is_empty() {
        return Err(SdpError::BadMedia);
    }
    // DTLS needs a fingerprint for every section: its own or the session's.
    if !sections
        .iter()
        .all(|s| s.fingerprint || session.fingerprint)
    {
        return Err(SdpError::MissingFingerprint);
    }
    info.sanitized = out;
    Ok(info)
}

/// The kinds of candidate (RFC 8839).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateType {
    Host,
    Srflx,
    Prflx,
    Relay,
}

/// Why a candidate line is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateError {
    TooLong,
    Syntax,
    /// A host name instead of an address (mDNS names cannot be resolved here, and a name would
    /// make the engine's side resolve it).
    NotAnAddress,
    /// An address this device must never send to: loopback, link-local, unspecified, multicast,
    /// broadcast; or port 0.
    ForbiddenAddress,
}

/// A candidate that passed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub typ: CandidateType,
    pub addr: IpAddr,
    pub port: u16,
    pub tcp: bool,
    pub priority: u32,
    /// The normalized line (`candidate:...`, no `a=`).
    pub line: String,
}

/// Whether this device may send packets to `addr`.
#[must_use]
pub fn address_is_allowed(addr: IpAddr) -> bool {
    match addr {
        IpAddr::V4(a) => {
            !(a.is_unspecified()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_multicast()
                || a.is_broadcast()
                || a.octets()[0] == 0)
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return address_is_allowed(IpAddr::V4(v4));
            }
            !(a.is_unspecified()
                || a.is_loopback()
                || a.is_multicast()
                // fe80::/10
                || (a.segments()[0] & 0xffc0) == 0xfe80)
        }
    }
}

/// Checks one candidate line: `candidate:` and then foundation, component, transport, priority,
/// address, port, `typ`, the type and optional extensions (an `a=` prefix is tolerated).
///
/// FUZZ: entry point (`media_sdp`).
///
/// # Errors
/// [`CandidateError`].
pub fn validate_candidate(line: &str) -> Result<Candidate, CandidateError> {
    if line.len() > MAX_CANDIDATE_BYTES {
        return Err(CandidateError::TooLong);
    }
    if !printable(line) {
        return Err(CandidateError::Syntax);
    }
    let line = line.strip_prefix("a=").unwrap_or(line);
    let Some(rest) = line.strip_prefix("candidate:") else {
        return Err(CandidateError::Syntax);
    };
    let f: Vec<&str> = rest.split(' ').collect();
    if f.len() < 8 || f[6] != "typ" {
        return Err(CandidateError::Syntax);
    }
    let foundation_ok = (1..=32).contains(&f[0].len())
        && f[0]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/');
    let component_ok = matches!(f[1], "1" | "2");
    let tcp = match f[2].to_ascii_lowercase().as_str() {
        "udp" => false,
        "tcp" => true,
        _ => return Err(CandidateError::Syntax),
    };
    let Ok(priority) = f[3].parse::<u32>() else {
        return Err(CandidateError::Syntax);
    };
    let Ok(port) = f[5].parse::<u16>() else {
        return Err(CandidateError::Syntax);
    };
    let typ = match f[7] {
        "host" => CandidateType::Host,
        "srflx" => CandidateType::Srflx,
        "prflx" => CandidateType::Prflx,
        "relay" => CandidateType::Relay,
        _ => return Err(CandidateError::Syntax),
    };
    if !foundation_ok || !component_ok {
        return Err(CandidateError::Syntax);
    }
    // Extensions come in name/value pairs; the names we know get their values checked, the rest
    // are bounded by the line length.
    let ext = &f[8..];
    if !ext.len().is_multiple_of(2) {
        return Err(CandidateError::Syntax);
    }
    for pair in ext.chunks(2) {
        let ok = match pair[0] {
            "raddr" => pair[1].parse::<IpAddr>().is_ok(),
            "rport" | "generation" | "network-id" | "network-cost" => {
                pair[1].parse::<u32>().is_ok()
            }
            "tcptype" => matches!(pair[1], "active" | "passive" | "so"),
            "ufrag" => ice_chars(pair[1], 1, 256),
            _ => true,
        };
        if !ok {
            return Err(CandidateError::Syntax);
        }
    }
    let Ok(addr) = f[4].parse::<IpAddr>() else {
        return Err(CandidateError::NotAnAddress);
    };
    if port == 0 || !address_is_allowed(addr) {
        return Err(CandidateError::ForbiddenAddress);
    }
    Ok(Candidate {
        typ,
        addr,
        port,
        tcp,
        priority,
        line: line.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP: &str = "a=fingerprint:sha-256 00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF";
    const CAND: &str = "candidate:1 1 udp 2130706431 192.0.2.10 50000 typ host";

    fn offer() -> String {
        [
            "v=0",
            "o=- 4611731400430051336 2 IN IP4 127.0.0.1",
            "s=-",
            "t=0 0",
            "a=group:BUNDLE 0 1",
            "a=msid-semantic: WMS",
            FP,
            "a=setup:actpass",
            "a=ice-ufrag:abcd",
            "a=ice-pwd:abcdefghijklmnopqrstuv",
            "m=audio 9 UDP/TLS/RTP/SAVPF 111",
            "c=IN IP4 0.0.0.0",
            "a=mid:0",
            "a=sendrecv",
            "a=rtcp-mux",
            "a=rtpmap:111 opus/48000/2",
            "a=fmtp:111 minptime=10;useinbandfec=1",
            &format!("a={CAND}"),
            "a=end-of-candidates",
            "m=video 9 UDP/TLS/RTP/SAVPF 96",
            "c=IN IP4 0.0.0.0",
            "a=mid:1",
            "a=rtpmap:96 VP8/90000",
            "",
        ]
        .join("\r\n")
    }

    #[test]
    fn a_normal_offer_passes_and_keeps_its_lines() {
        let info = validate_sdp(&offer()).unwrap();
        assert_eq!((info.audio, info.video, info.application), (1, 1, 0));
        assert_eq!((info.candidates, info.dropped), (1, 0));
        assert_eq!(info.sanitized, offer());
        // LF only is accepted and comes out as CRLF.
        let lf = offer().replace("\r\n", "\n");
        assert_eq!(validate_sdp(&lf).unwrap().sanitized, offer());
    }

    #[test]
    fn unknown_attributes_are_dropped_and_counted() {
        let text = offer().replace(
            "a=mid:0\r\n",
            "a=mid:0\r\na=x-evil:boom\r\na=imageattr:96 send *\r\n",
        );
        let info = validate_sdp(&text).unwrap();
        assert_eq!(info.dropped, 2);
        assert!(!info.sanitized.contains("x-evil") && !info.sanitized.contains("imageattr"));
    }

    #[test]
    fn plain_rtp_sdes_and_missing_fingerprints_are_refused() {
        let plain = offer().replace("UDP/TLS/RTP/SAVPF 111", "RTP/AVP 111");
        assert_eq!(validate_sdp(&plain), Err(SdpError::NotDtlsSrtp));
        let sdes = offer().replace("a=mid:0", "a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:abc");
        assert_eq!(validate_sdp(&sdes), Err(SdpError::NotDtlsSrtp));
        let none = offer().replace(&format!("{FP}\r\n"), "");
        assert_eq!(validate_sdp(&none), Err(SdpError::MissingFingerprint));
        let bad = offer().replace("00:11:22:33", "00:11:22");
        assert_eq!(validate_sdp(&bad), Err(SdpError::BadFingerprint));
        let weak = offer().replace("sha-256", "md5");
        assert_eq!(validate_sdp(&weak), Err(SdpError::BadFingerprint));
    }

    #[test]
    fn a_fingerprint_may_sit_in_each_section_instead_of_the_session() {
        let moved = offer().replace(&format!("{FP}\r\n"), "");
        let moved = moved
            .replace("a=mid:0\r\n", &format!("a=mid:0\r\n{FP}\r\n"))
            .replace("a=mid:1\r\n", &format!("a=mid:1\r\n{FP}\r\n"));
        assert!(validate_sdp(&moved).is_ok());
    }

    #[test]
    fn hostile_shapes_are_refused() {
        assert_eq!(validate_sdp(""), Err(SdpError::MissingVersion));
        assert_eq!(validate_sdp("v=1\r\n"), Err(SdpError::MissingVersion));
        assert_eq!(validate_sdp("v=0\r\n"), Err(SdpError::BadMedia));
        assert_eq!(
            validate_sdp(&offer().replace("s=-", "s=\u{0}")),
            Err(SdpError::BadCharacter)
        );
        assert_eq!(
            validate_sdp(&offer().replace("s=-", "s=\u{e4}")),
            Err(SdpError::BadCharacter)
        );
        assert_eq!(
            validate_sdp(&offer().replace("s=-", "garbage")),
            Err(SdpError::BadLine)
        );
        assert_eq!(
            validate_sdp(&offer().replace("s=-", "k=clear:secret")),
            Err(SdpError::BadLine)
        );
        assert_eq!(
            validate_sdp(&offer().replace("s=-\r\n", "\r\n")),
            Err(SdpError::BadLine)
        );
        assert_eq!(
            validate_sdp(&offer().replace("c=IN IP4 0.0.0.0", "c=IN IP4 evil.example")),
            Err(SdpError::BadConnection)
        );
        assert_eq!(
            validate_sdp(&offer().replace("m=video 9", "m=text 9")),
            Err(SdpError::BadMedia)
        );
        assert_eq!(
            validate_sdp(&offer().replace("a=ice-ufrag:abcd", "a=ice-ufrag:a b")),
            Err(SdpError::BadIce)
        );
    }

    #[test]
    fn the_limits_hold() {
        let big = format!("{}a=x:{}\r\n", offer(), "y".repeat(MAX_SIGNAL_BYTES));
        assert_eq!(validate_sdp(&big), Err(SdpError::TooLarge));
        let long = format!("{}a=x:{}\r\n", offer(), "y".repeat(MAX_LINE_BYTES));
        assert_eq!(validate_sdp(&long), Err(SdpError::LineTooLong));
        let many = format!("{}{}", offer(), "a=sendrecv\r\n".repeat(MAX_LINES));
        assert!(matches!(
            validate_sdp(&many),
            Err(SdpError::TooManyLines | SdpError::TooManyAttributes)
        ));
        let attrs = format!(
            "{}{}",
            offer(),
            "a=sendrecv\r\n".repeat(MAX_ATTRIBUTES_PER_SECTION)
        );
        assert_eq!(validate_sdp(&attrs), Err(SdpError::TooManyAttributes));
        let sections = (0..=MAX_MEDIA_SECTIONS)
            .map(|i| format!("m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:{i}\r\n"))
            .collect::<String>();
        let text = format!("v=0\r\ns=-\r\n{FP}\r\n{sections}");
        assert_eq!(validate_sdp(&text), Err(SdpError::TooManySections));
    }

    #[test]
    fn candidates_in_an_sdp_are_filtered_and_capped() {
        let evil = [
            "a=candidate:2 1 udp 1 127.0.0.1 9999 typ host",
            "a=candidate:3 1 udp 1 169.254.169.254 80 typ host",
            "a=candidate:4 1 udp 1 abcd.local 9999 typ host",
            "a=candidate:5 1 udp 1 192.0.2.1 0 typ host",
            "a=candidate",
        ];
        let text = offer().replace(
            "a=end-of-candidates\r\n",
            &format!("{}\r\na=end-of-candidates\r\n", evil.join("\r\n")),
        );
        let info = validate_sdp(&text).unwrap();
        assert_eq!((info.candidates, info.dropped), (1, evil.len()));
        let flood = (0..200)
            .map(|i| {
                format!(
                    "a=candidate:{i} 1 udp 1 192.0.2.{} 9 typ host\r\n",
                    i % 250 + 1
                )
            })
            .collect::<String>();
        let text = offer().replace("a=end-of-candidates\r\n", &flood);
        let info = validate_sdp(&text).unwrap();
        assert_eq!(info.candidates, MAX_SDP_CANDIDATES);
    }

    #[test]
    fn good_candidates_parse() {
        for (line, typ, tcp) in [
            (CAND, CandidateType::Host, false),
            (
                "candidate:842163049 1 udp 1677729535 198.51.100.7 46154 typ srflx raddr 10.0.0.2 rport 46154 generation 0 ufrag abcd network-id 1",
                CandidateType::Srflx,
                false,
            ),
            (
                "a=candidate:3 1 tcp 1518280447 192.0.2.3 9 typ host tcptype active",
                CandidateType::Host,
                true,
            ),
            (
                "candidate:4 1 udp 41885439 2001:db8::5 3478 typ relay raddr :: rport 0",
                CandidateType::Relay,
                false,
            ),
        ] {
            let c = validate_candidate(line).unwrap_or_else(|e| panic!("{line}: {e:?}"));
            assert_eq!((c.typ, c.tcp), (typ, tcp), "{line}");
            assert!(c.line.starts_with("candidate:"));
        }
    }

    #[test]
    fn bad_candidates_are_refused_with_their_reason() {
        let e = |l: &str| validate_candidate(l).unwrap_err();
        assert_eq!(e("nonsense"), CandidateError::Syntax);
        assert_eq!(
            e("candidate:1 1 udp 1 192.0.2.1 9 typ"),
            CandidateError::Syntax
        );
        assert_eq!(
            e("candidate:1 3 udp 1 192.0.2.1 9 typ host"),
            CandidateError::Syntax
        );
        assert_eq!(
            e("candidate:1 1 sctp 1 192.0.2.1 9 typ host"),
            CandidateError::Syntax
        );
        assert_eq!(
            e("candidate:1 1 udp x 192.0.2.1 9 typ host"),
            CandidateError::Syntax
        );
        assert_eq!(
            e("candidate:1 1 udp 1 192.0.2.1 70000 typ host"),
            CandidateError::Syntax
        );
        assert_eq!(
            e("candidate:1 1 udp 1 192.0.2.1 9 typ evil"),
            CandidateError::Syntax
        );
        assert_eq!(
            e("candidate:1 1 udp 1 192.0.2.1 9 typ host raddr"),
            CandidateError::Syntax
        );
        assert_eq!(
            e("candidate:1 1 udp 1 192.0.2.1 9 typ host tcptype x"),
            CandidateError::Syntax
        );
        assert_eq!(
            e("candidate:1 1 udp 1 host.example 9 typ host"),
            CandidateError::NotAnAddress
        );
        for forbidden in [
            "127.0.0.1",
            "127.1.2.3",
            "0.0.0.0",
            "169.254.1.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
        ] {
            assert_eq!(
                e(&format!("candidate:1 1 udp 1 {forbidden} 9 typ host")),
                CandidateError::ForbiddenAddress,
                "{forbidden}"
            );
        }
        assert_eq!(
            e("candidate:1 1 udp 1 192.0.2.1 0 typ host"),
            CandidateError::ForbiddenAddress
        );
        assert_eq!(
            e(&format!(
                "candidate:1 1 udp 1 192.0.2.1 9 typ host x{}",
                "y".repeat(600)
            )),
            CandidateError::TooLong
        );
        assert_eq!(
            e("candidate:1 1 udp 1 192.0.2.1 9 typ host \u{1}"),
            CandidateError::Syntax
        );
        // Private LAN addresses are allowed: calls inside a network are legitimate. Whether this
        // device may *send* there is the interface's policy.
        assert!(validate_candidate("candidate:1 1 udp 1 10.1.2.3 9 typ host").is_ok());
    }

    #[test]
    fn random_text_never_panics() {
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let alphabet = b"v=0\r\nam:s -.1/:ABCDEFcandidate typ host udp 192.0.2.1 fingerprint sha-256 UDP/TLS/RTP/SAVPF\0\xff";
        for _ in 0..3000 {
            let len = (next() % 400) as usize;
            let bytes: Vec<u8> = (0..len)
                .map(|_| alphabet[(next() as usize) % alphabet.len()])
                .collect();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let _ = validate_sdp(&text);
            let _ = validate_candidate(&text);
            let _ = validate_sdp(&format!("v=0\r\n{text}"));
        }
    }
}
