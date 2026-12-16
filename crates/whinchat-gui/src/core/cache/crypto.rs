//! The data key and the cipher of the cache: the AEAD "XChaCha20" with "Poly1305"
//! (`RustCrypto`, pure Rust), a random 192-bit nonce per record, a random
//! 256-bit secret per account.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

pub const KEY_LEN: usize = 32;
pub const NONCE_LEN: usize = 24;
pub const TAG_LEN: usize = 16;

/// The key that encrypts the cache of one account. Zeroed when dropped; its
/// `Debug` shows nothing; it is never written to a file or a log.
#[derive(Clone)]
pub struct DataKey(Zeroizing<[u8; KEY_LEN]>);

impl std::fmt::Debug for DataKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DataKey(..)")
    }
}

impl DataKey {
    /// A new random key; `None` when the system has no randomness.
    pub fn generate() -> Option<Self> {
        let mut k = Zeroizing::new([0u8; KEY_LEN]);
        getrandom::fill(&mut k[..]).ok()?;
        Some(Self(k))
    }

    #[cfg(fuzzing)]
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// Lower-case hex, for the keyring entry; the string is zeroed on drop.
    pub fn to_hex(&self) -> Zeroizing<String> {
        let mut s = Zeroizing::new(String::with_capacity(KEY_LEN * 2));
        for b in self.0.iter() {
            s.push_str(&format!("{b:02x}"));
        }
        s
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        if hex.len() != KEY_LEN * 2 || !hex.is_ascii() {
            return None;
        }
        let mut k = Zeroizing::new([0u8; KEY_LEN]);
        for (i, b) in k.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Self(k))
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new((&*self.0).into())
    }

    /// Encrypts `plain`; returns the random nonce and the ciphertext with its tag.
    /// `None` when the system has no randomness.
    pub fn seal(&self, ad: &[u8], plain: &[u8]) -> Option<([u8; NONCE_LEN], Vec<u8>)> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).ok()?;
        let ct = self
            .cipher()
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: plain,
                    aad: ad,
                },
            )
            .ok()?;
        Some((nonce, ct))
    }

    /// Decrypts and checks a record; `None` when key, nonce, associated data or
    /// bytes differ from what was sealed.
    pub fn open(
        &self,
        ad: &[u8],
        nonce: &[u8; NONCE_LEN],
        ct: &[u8],
    ) -> Option<Zeroizing<Vec<u8>>> {
        self.cipher()
            .decrypt(&XNonce::from(*nonce), Payload { msg: ct, aad: ad })
            .ok()
            .map(Zeroizing::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_and_open_round_trip() {
        let k = DataKey::generate().unwrap();
        let (n, ct) = k.seal(b"ad", b"hello").unwrap();
        assert_eq!(ct.len(), 5 + TAG_LEN);
        assert_eq!(&*k.open(b"ad", &n, &ct).unwrap(), b"hello");
    }

    #[test]
    fn wrong_key_associated_data_nonce_and_flipped_bytes_fail() {
        let (k, other) = (DataKey::generate().unwrap(), DataKey::generate().unwrap());
        let (n, ct) = k.seal(b"ad", b"hello").unwrap();
        assert!(other.open(b"ad", &n, &ct).is_none());
        assert!(k.open(b"AD", &n, &ct).is_none());
        let mut n2 = n;
        n2[0] ^= 1;
        assert!(k.open(b"ad", &n2, &ct).is_none());
        for i in 0..ct.len() {
            let mut bad = ct.clone();
            bad[i] ^= 0x80;
            assert!(k.open(b"ad", &n, &bad).is_none(), "byte {i}");
        }
    }

    #[test]
    fn nonces_are_not_reused() {
        let k = DataKey::generate().unwrap();
        let a = k.seal(b"", b"x").unwrap().0;
        let b = k.seal(b"", b"x").unwrap().0;
        assert_ne!(a, b);
    }

    #[test]
    fn hex_round_trip_and_debug_hides_the_key() {
        let k = DataKey::generate().unwrap();
        let hex = k.to_hex();
        assert_eq!(hex.len(), 64);
        let back = DataKey::from_hex(&hex).unwrap();
        assert_eq!(&*back.to_hex(), &*hex);
        assert_eq!(format!("{k:?}"), "DataKey(..)");
        assert!(DataKey::from_hex("zz").is_none());
        assert!(DataKey::from_hex(&"g".repeat(64)).is_none());
    }
}
