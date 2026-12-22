#![no_main]
//! What a peer or a server sends to the media process before an engine sees it: SDP and ICE
//! candidate lines (`whinchat_media::sdp`), the STUN/TURN addresses, and frames. Never a panic;
//! a sanitized SDP passes the validator again and unchanged; no candidate that is loopback,
//! link-local, unspecified or multicast, or on port 0, is ever accepted.
use libfuzzer_sys::fuzz_target;
use whinchat_media::proto::ice_url_is_valid;
use whinchat_media::sdp::{address_is_allowed, validate_candidate, validate_sdp};

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    if let Ok(info) = validate_sdp(&text) {
        assert!(info.sanitized.len() <= text.len() * 2 + 2);
        let again = validate_sdp(&info.sanitized).expect("a sanitized SDP is valid");
        assert_eq!(again.sanitized, info.sanitized);
        assert_eq!(again.dropped, 0);
        assert!(info.sanitized.ends_with("\r\n") && info.sanitized.starts_with("v=0\r\n"));
        // No line is an SDES key; the words may stand inside a candidate line's free text.
        assert!(info.sanitized.lines().all(|l| !l.starts_with("a=crypto")));
    }
    if let Ok(c) = validate_candidate(&text) {
        assert!(c.port != 0 && address_is_allowed(c.addr));
        assert!(c.line.starts_with("candidate:"));
        // A normalized line is a fixed point.
        assert_eq!(validate_candidate(&c.line).expect("valid").line, c.line);
    }
    let _ = ice_url_is_valid(&text);
    // The candidate lines inside an otherwise good SDP.
    let wrapped = format!(
        "v=0\r\ns=-\r\na=fingerprint:sha-256 {}\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na={}\r\n",
        vec!["AA"; 32].join(":"),
        text.replace(['\r', '\n'], " ")
    );
    let _ = validate_sdp(&wrapped);
});
