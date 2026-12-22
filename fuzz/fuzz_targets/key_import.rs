#![no_main]
//! The key payload (QR code or pasted text, `whinchat_pgp::payload`) and revocation
//! certificates (`Keyring::apply_revocation`) as untrusted input: never a panic; what
//! parses has a 40 or 64 digit upper-case fingerprint and a name within its limit, and
//! writes out and parses again as the same payload; the text limit holds.
use libfuzzer_sys::fuzz_target;
use std::time::SystemTime;
use whinchat_pgp::keyring::Keyring;
use whinchat_pgp::payload::{KeyPayload, MAX_PAYLOAD_BYTES, MAX_UID_BYTES};

fuzz_target!(|data: &[u8]| {
    if let Some(text) = whinchat_fuzz::text(data)
        && let Ok(p) = KeyPayload::parse(text)
    {
        assert!(text.trim().len() <= MAX_PAYLOAD_BYTES);
        assert!(matches!(p.fingerprint.len(), 40 | 64));
        assert!(
            p.fingerprint
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
        );
        if let Some(u) = &p.uid {
            assert!(u.len() <= MAX_UID_BYTES && !u.chars().any(char::is_control));
        }
        let again = KeyPayload::encode(&p.fingerprint, p.uid.as_deref()).expect("encodes");
        assert_eq!(KeyPayload::parse(&again).expect("reads back"), p);
        let _ = p.email();
    }
    // An empty list holds no key a certificate could revoke: it must say no, never panic.
    let mut ring = Keyring::new();
    assert!(ring.apply_revocation(data, SystemTime::now()).is_err());
});
