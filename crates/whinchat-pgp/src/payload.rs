//! The key payload a person shows as a QR code or sends as text so the other side
//! can compare fingerprints: `whinchat-key:1?fp=<hex>[&uid=<percent-encoded>]`.
//!
//! It carries a fingerprint and a name, never key material: scanning it cannot
//! add a key, it only lets the person compare. The text is untrusted input
//! (a file, the clipboard, a picture of a code): versioned, strict, bounded, and
//! anything unknown or repeated is refused instead of skipped.

use crate::Error;
use crate::keys::normalize_fingerprint;

/// The scheme and version this program writes and reads.
pub const PREFIX: &str = "whinchat-key:1?";
/// The longest payload text read (a QR code of this size is still easy to scan).
pub const MAX_PAYLOAD_BYTES: usize = 512;
/// The longest name in a payload (decoded bytes).
pub const MAX_UID_BYTES: usize = 160;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPayload {
    /// Upper-case hex, 40 or 64 digits.
    pub fingerprint: String,
    /// `Name <address>` as the owner gave it; text only, no control characters.
    pub uid: Option<String>,
}

fn unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')
}

fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for &b in s.as_bytes() {
        if unreserved(b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                out.push(hex(*b.get(i + 1)?)? << 4 | hex(*b.get(i + 2)?)?);
                i += 3;
            }
            c if unreserved(c) => {
                out.push(c);
                i += 1;
            }
            _ => return None,
        }
        if out.len() > MAX_UID_BYTES {
            return None;
        }
    }
    let text = String::from_utf8(out).ok()?;
    // (A name that reorders or hides text could read as another one.)
    (!text
        .chars()
        .any(|c| c.is_control() || crate::keys::is_direction_mark(c)))
    .then_some(text)
}

impl KeyPayload {
    /// The text for a fingerprint (hex, any case) and an optional name. The name is
    /// cut to the limit at a character boundary.
    pub fn encode(fingerprint: &str, uid: Option<&str>) -> Result<String, Error> {
        let fp = normalize_fingerprint(fingerprint).ok_or(Error::Malformed)?;
        let mut text = format!("{PREFIX}fp={fp}");
        if let Some(u) = uid.map(str::trim).filter(|u| !u.is_empty()) {
            let clean: String = u
                .chars()
                .filter(|c| !c.is_control() && !crate::keys::is_direction_mark(*c))
                .collect();
            let mut cut = clean.as_str();
            while cut.len() > MAX_UID_BYTES {
                let end = cut.char_indices().last().map_or(0, |(i, _)| i);
                cut = &cut[..end];
            }
            if !cut.is_empty() {
                text.push_str("&uid=");
                text.push_str(&encode(cut));
            }
        }
        if text.len() > MAX_PAYLOAD_BYTES {
            // 160 bytes of name can grow to 480 once encoded; drop the name before the limit.
            text = format!("{PREFIX}fp={fp}");
        }
        Ok(text)
    }

    /// Reads a payload. Surrounding white space is ignored; nothing else is forgiven.
    pub fn parse(text: &str) -> Result<Self, Error> {
        if text.len() > MAX_PAYLOAD_BYTES + 64 {
            return Err(Error::TooLarge);
        }
        let t = text.trim();
        if t.is_empty() {
            return Err(Error::Empty);
        }
        if t.len() > MAX_PAYLOAD_BYTES {
            return Err(Error::TooLarge);
        }
        let query = t.strip_prefix(PREFIX).ok_or(Error::Malformed)?;
        let (mut fingerprint, mut uid) = (None, None);
        for pair in query.split('&') {
            let (k, v) = pair.split_once('=').ok_or(Error::Malformed)?;
            match k {
                "fp" if fingerprint.is_none() => {
                    // Strictly hex: no spaces, no `0x`; a person's typing goes through the import dialog.
                    if !v.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(Error::Malformed);
                    }
                    fingerprint = Some(normalize_fingerprint(v).ok_or(Error::Malformed)?);
                }
                "uid" if uid.is_none() => uid = Some(decode(v).ok_or(Error::Malformed)?),
                _ => return Err(Error::Malformed),
            }
        }
        Ok(Self {
            fingerprint: fingerprint.ok_or(Error::Malformed)?,
            // `encode` trims the name, so a payload reads back as itself only when `parse` does too.
            uid: uid
                .map(|u: String| u.trim().to_string())
                .filter(|u| !u.is_empty()),
        })
    }

    /// The address in the name, lower case, when it has one.
    pub fn email(&self) -> Option<String> {
        let u = self.uid.as_deref()?;
        let (a, b) = (u.rfind('<')?, u.rfind('>')?);
        (a + 1 < b).then(|| u[a + 1..b].trim().to_ascii_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP: &str = "0123456789ABCDEF0123456789ABCDEF01234567";

    #[test]
    fn a_name_with_edge_spaces_reads_the_same_as_it_is_written() {
        // Found by the fuzzer: `uid=Demo%20` kept its trailing space, `encode` trimmed it.
        let p = KeyPayload::parse(&format!("whinchat-key:1?fp={FP}&uid=%20Demo%20")).unwrap();
        assert_eq!(p.uid.as_deref(), Some("Demo"));
        let again = KeyPayload::encode(&p.fingerprint, p.uid.as_deref()).unwrap();
        assert_eq!(KeyPayload::parse(&again).unwrap(), p);
        let blank = KeyPayload::parse(&format!("whinchat-key:1?fp={FP}&uid=%20%20")).unwrap();
        assert_eq!(blank.uid, None);
    }

    #[test]
    fn a_payload_round_trips() {
        for uid in [
            None,
            Some("Demo Person <demo@example.invalid>"),
            Some("Zoë Ü <z@example.invalid>"),
        ] {
            let text = KeyPayload::encode(&FP.to_lowercase(), uid).unwrap();
            assert!(text.starts_with(PREFIX));
            let p = KeyPayload::parse(&format!("  {text}\n")).unwrap();
            assert_eq!(p.fingerprint, FP);
            assert_eq!(p.uid.as_deref(), uid);
        }
        let p =
            KeyPayload::parse(&KeyPayload::encode(FP, Some("A <Demo@Example.Invalid>")).unwrap())
                .unwrap();
        assert_eq!(p.email().as_deref(), Some("demo@example.invalid"));
        assert_eq!(
            KeyPayload::parse(&format!("{PREFIX}fp={FP}"))
                .unwrap()
                .email(),
            None
        );
    }

    #[test]
    fn a_long_name_is_cut_and_the_text_stays_within_the_limit() {
        let text = KeyPayload::encode(FP, Some(&"é".repeat(400))).unwrap();
        assert!(text.len() <= MAX_PAYLOAD_BYTES);
        assert!(KeyPayload::parse(&text).is_ok());
        assert!(KeyPayload::encode("not hex", None).is_err());
    }

    #[test]
    fn hostile_payloads_are_refused() {
        let ok = format!("{PREFIX}fp={FP}");
        assert!(KeyPayload::parse(&ok).is_ok());
        let long = format!("{ok}&uid={}", "a".repeat(MAX_PAYLOAD_BYTES));
        let cases: Vec<String> = vec![
            String::new(),
            "   ".into(),
            "whinchat-key:2?fp=".to_string() + FP,
            "whinchat-key:1?".into(),
            format!("{PREFIX}fp={}", &FP[..38]),
            format!("{PREFIX}fp={FP}zz"),
            format!("{PREFIX}fp=0x{FP}"),
            format!("{PREFIX}fp={FP}&fp={FP}"),
            format!("{ok}&x=1"),
            format!("{ok}&uid"),
            format!("{ok}&uid=a b"),
            format!("{ok}&uid=%"),
            format!("{ok}&uid=%G0"),
            format!("{ok}&uid=%0A"),
            format!("{ok}&uid=%FF"),
            // Direction marks and zero-width characters (U+202E, U+200B): a name that hides itself.
            format!("{ok}&uid=Al%E2%80%AEice"),
            format!("{ok}&uid=A%E2%80%8Bb"),
            format!("{ok}&uid=é"),
            format!("{ok}&uid=%41&uid=%42"),
            format!("{ok}&uid={}", "%41".repeat(MAX_UID_BYTES + 1)),
            long,
            format!("{ok}\nwhinchat-key:1?fp={FP}"),
            "\0".repeat(1000),
            format!("{}{FP}", "A".repeat(100_000)),
        ];
        for c in &cases {
            assert!(
                KeyPayload::parse(c).is_err(),
                "{:?}",
                c.chars().take(60).collect::<String>()
            );
        }
    }
}
