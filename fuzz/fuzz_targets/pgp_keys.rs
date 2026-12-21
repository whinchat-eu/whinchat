#![no_main]
//! Keys from outside: files and pasted text, Web Key Directory and key server answers, the
//! stored key list, and the addresses typed for lookups. Nothing may panic; the limits hold.
use libfuzzer_sys::fuzz_target;
use whinchat_pgp::discovery::{self, Query, ServerBase, ServerKind};
use whinchat_pgp::keyring::{Keyring, Source};
use whinchat_pgp::keys;

fuzz_target!(|data: &[u8]| {
    let now = std::time::SystemTime::now();
    if let Ok(certs) = keys::parse_certs(data) {
        assert!(certs.len() <= keys::MAX_CERTS_PER_IMPORT);
    }
    let mut ring = Keyring::new();
    let _ = ring.import_public(data, Source::File, now);
    let _ = ring.import_secret(data, now);
    let _ = ring.import_agent_key(data, now);
    let _ = ring.contacts(now);
    let _ = ring.own_keys(now);
    let _ = ring.pending(now);
    if let Ok(r) = Keyring::from_bytes(data) {
        let _ = r.contacts(now);
        let _ = r.to_bytes();
    }
    let _ = discovery::accept_wkd(data, "bob@example.invalid", now);
    let _ = discovery::accept_keyserver(data, &Query::Address("bob@example.invalid".into()), now);
    let _ = discovery::accept_keyserver(data, &Query::Fingerprint("AB".repeat(20)), now);
    if let Some(text) = whinchat_fuzz::text(data) {
        let _ = discovery::wkd_urls(text);
        let _ = keys::normalize_fingerprint(text);
        if let Ok(q) = Query::parse(text) {
            if let Ok(b) = ServerBase::parse("https://keys.example.invalid") {
                for k in [ServerKind::Hkp, ServerKind::Vks] {
                    let url = discovery::keyserver_url(&b, k, &q);
                    assert!(url.starts_with("https://keys.example.invalid/"));
                    assert!(!url.contains(' ') && !url.contains('\n'));
                }
            }
        }
        if let Ok(b) = ServerBase::parse(text) {
            // What is accepted is https, or http for this computer, with no credentials.
            assert!(b.as_str().starts_with("https://") || b.as_str().starts_with("http://"));
            assert!(!b.as_str().contains('@'));
        }
    }
});
