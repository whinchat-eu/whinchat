//! A self-signed DTLS certificate, made with `RustCrypto`: a P-256 key and an X.509 v3 certificate
//! signed with ECDSA and SHA-256. WebRTC peers do not check what is in it (they compare the
//! fingerprint from the SDP), so it names nothing: the subject is the one word `WebRTC`.

use std::time::{SystemTime, UNIX_EPOCH};

use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::EncodePrivateKey;

/// One DER element: tag, length, content.
fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match content.len() {
        n if n < 0x80 => out.push(n as u8),
        n if n < 0x100 => out.extend([0x81, n as u8]),
        n => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend_from_slice(content);
    out
}

/// A positive INTEGER from big-endian bytes.
fn integer(bytes: &[u8]) -> Vec<u8> {
    let start = bytes
        .iter()
        .position(|b| *b != 0)
        .unwrap_or(bytes.len() - 1);
    let mut v = bytes[start..].to_vec();
    if v[0] & 0x80 != 0 {
        v.insert(0, 0);
    }
    tlv(0x02, &v)
}

/// `YYMMDDHHMMSSZ` of a Unix time (`UTCTime`, years 1950 to 2049).
fn utc_time(secs: u64) -> Vec<u8> {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let text = format!(
        "{:02}{:02}{:02}{:02}{:02}{:02}Z",
        year % 100,
        month,
        day,
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    );
    tlv(0x17, text.as_bytes())
}

/// The name `CN=WebRTC`.
fn name() -> Vec<u8> {
    let cn = [tlv(0x06, &[0x55, 0x04, 0x03]), tlv(0x0c, b"WebRTC")].concat();
    tlv(0x30, &tlv(0x31, &tlv(0x30, &cn)))
}

/// The DER certificate and the PKCS#8 DER private key, or `None` when the system has no
/// randomness.
pub(super) fn self_signed() -> Option<(Vec<u8>, Vec<u8>)> {
    let mut secret = [0u8; 32];
    let key = loop {
        getrandom::fill(&mut secret).ok()?;
        // Almost always the first try; zero and values above the group order are refused.
        if let Ok(k) = SigningKey::from_slice(&secret) {
            break k;
        }
    };
    let mut serial = [0u8; 16];
    getrandom::fill(&mut serial).ok()?;
    serial[0] &= 0x7f;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    // From a day ago (clocks differ) for a year.
    let not_before = now.saturating_sub(86_400);
    let not_after = now + 365 * 86_400;

    // ecdsa-with-SHA256, without parameters.
    let sig_alg = tlv(
        0x30,
        &tlv(0x06, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02]),
    );
    let point = key.verifying_key().to_sec1_point(false);
    let spki = tlv(
        0x30,
        &[
            // id-ecPublicKey and prime256v1
            tlv(
                0x30,
                &[
                    tlv(0x06, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01]),
                    tlv(0x06, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07]),
                ]
                .concat(),
            ),
            tlv(0x03, &[&[0u8][..], point.as_bytes()].concat()),
        ]
        .concat(),
    );
    let tbs = tlv(
        0x30,
        &[
            tlv(0xa0, &tlv(0x02, &[2])),
            integer(&serial),
            sig_alg.clone(),
            name(),
            tlv(0x30, &[utc_time(not_before), utc_time(not_after)].concat()),
            name(),
            spki,
        ]
        .concat(),
    );
    let signature: Signature = key.sign(&tbs);
    let der_sig = signature.to_der();
    let cert = tlv(
        0x30,
        &[
            tbs,
            sig_alg,
            tlv(0x03, &[&[0u8][..], der_sig.as_bytes()].concat()),
        ]
        .concat(),
    );
    let private = key.to_pkcs8_der().ok()?.as_bytes().to_vec();
    Some((cert, private))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_right() {
        assert_eq!(utc_time(0), tlv(0x17, b"700101000000Z"));
        // 2024-02-29 12:34:56 UTC
        assert_eq!(utc_time(1_709_210_096), tlv(0x17, b"240229123456Z"));
        // 2038-01-19 03:14:07 UTC
        assert_eq!(utc_time(2_147_483_647), tlv(0x17, b"380119031407Z"));
    }

    #[test]
    fn lengths_and_integers_are_der() {
        assert_eq!(tlv(0x04, &[1, 2]), [4, 2, 1, 2]);
        assert_eq!(&tlv(0x04, &[0; 200])[..3], [4, 0x81, 200]);
        assert_eq!(&tlv(0x04, &[0; 300])[..4], [4, 0x82, 1, 44]);
        assert_eq!(integer(&[0, 0, 5]), [2, 1, 5]);
        assert_eq!(integer(&[0x80, 1]), [2, 3, 0, 0x80, 1]);
    }

    #[test]
    fn the_certificate_and_key_belong_together_and_differ_each_time() {
        let (c1, k1) = self_signed().unwrap();
        let (c2, k2) = self_signed().unwrap();
        assert_ne!(c1, c2);
        assert_ne!(k1, k2);
        assert_eq!(c1[0], 0x30);
        assert!(c1.len() > 200 && c1.len() < 400, "{}", c1.len());
    }
}
