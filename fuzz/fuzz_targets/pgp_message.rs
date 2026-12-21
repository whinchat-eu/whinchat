#![no_main]
//! Reading an OpenPGP message: any bytes inside an armor frame, and a valid message with
//! bytes changed by the input, read with a throwaway key list. Nothing may panic, and what
//! comes out is bounded. The key is made once per run (never a real key).
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use whinchat_pgp::engine::{self, Env, NoSecrets, Outcome};
use whinchat_pgp::keyring::{Keyring, Source};
use whinchat_pgp::testing::{generate, public_armor, secret_armor};

struct Fixture {
    ring: Keyring,
    valid: Vec<u8>,
}

fn fixture() -> &'static Fixture {
    static F: OnceLock<Fixture> = OnceLock::new();
    F.get_or_init(|| {
        let now = std::time::SystemTime::now();
        let (a, b) = (
            generate("a@example.invalid", None),
            generate("b@example.invalid", None),
        );
        let mut ring = Keyring::new();
        ring.import_secret(&secret_armor(&a), now).unwrap();
        ring.import_public(&public_armor(&b), Source::File, now).unwrap();
        let env = Env { keyring: &ring, secrets: &NoSecrets, token: None, now };
        let to = vec![ring.own_public(&ring.own_keys(now)[0].key.fingerprint, now).unwrap()];
        let armor = engine::encrypt(&env, "a short synthetic message", &to, Some(&ring.own_keys(now)[0].key.fingerprint)).unwrap();
        Fixture { ring, valid: armor.into_bytes() }
    })
}

fn read(text: &str) {
    let f = fixture();
    let env = Env {
        keyring: &f.ring,
        secrets: &NoSecrets,
        token: None,
        now: std::time::SystemTime::now(),
    };
    if let Outcome::Decrypted(d) = engine::decrypt(&env, text) {
        assert!(d.text.len() <= engine::MAX_PLAINTEXT);
    }
}

fuzz_target!(|data: &[u8]| {
    // Any bytes as the body of a message.
    let body = data
        .chunks(48)
        .map(|c| c.iter().map(|b| format!("{b:02x}")).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    read(&format!("-----BEGIN PGP MESSAGE-----\n\n{body}\n-----END PGP MESSAGE-----"));
    // Any text as it is.
    if let Some(t) = whinchat_fuzz::text(data) {
        read(t);
    }
    // A valid message with bytes replaced: pairs of (position, value).
    let mut m = fixture().valid.clone();
    for p in data.chunks_exact(3) {
        let at = usize::from(u16::from_le_bytes([p[0], p[1]])) % m.len();
        m[at] = p[2];
    }
    if let Ok(t) = std::str::from_utf8(&m) {
        read(t);
    }
});
