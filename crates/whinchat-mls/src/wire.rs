//! The text form of an MLS message in a chat: a neutral hint line and a marker line.
//!
//! ```text
//! [Whinchat: encrypted message. It can be read in Whinchat (experimental).]
//! whinchat-mls:1:msg:<URL-safe base64 without padding>
//! ```
//!
//! The text comes from the service, so it is untrusted: the reader is strict and bounded and
//! refuses anything it does not fully understand (it is then shown as the service sent it).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The most text looked at.
pub const MAX_TEXT: usize = 64 * 1024;
/// The most bytes of an MLS message.
pub const MAX_PAYLOAD: usize = 48 * 1024;
const PREFIX: &str = "whinchat-mls:1:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An invitation: the inviter's `KeyPackage`.
    Invite,
    /// The acceptance: a `Welcome` for the inviter's key package.
    Accept,
    /// A `PrivateMessage`: a text or a key renewal.
    Msg,
    /// The invitation is declined.
    Decline,
    /// The session is ended.
    End,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Invite => "invite",
            Self::Accept => "accept",
            Self::Msg => "msg",
            Self::Decline => "decline",
            Self::End => "end",
        }
    }

    fn of(s: &str) -> Option<Self> {
        Some(match s {
            "invite" => Self::Invite,
            "accept" => Self::Accept,
            "msg" => Self::Msg,
            "decline" => Self::Decline,
            "end" => Self::End,
            _ => return None,
        })
    }

    /// Whether the kind carries an MLS message.
    fn has_payload(self) -> bool {
        matches!(self, Self::Invite | Self::Accept | Self::Msg)
    }

    /// The line a person without Whinchat reads.
    pub fn hint(self) -> &'static str {
        match self {
            Self::Invite => {
                "[Whinchat: invitation to an end-to-end encrypted chat (experimental). It can be accepted in Whinchat.]"
            }
            Self::Accept => "[Whinchat: the invitation to an encrypted chat was accepted.]",
            Self::Msg => {
                "[Whinchat: encrypted message. It can be read in Whinchat (experimental).]"
            }
            Self::Decline => "[Whinchat: the invitation to an encrypted chat was declined.]",
            Self::End => "[Whinchat: the encrypted chat was ended.]",
        }
    }
}

/// A parsed wire message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wire {
    pub kind: Kind,
    /// The TLS-encoded MLS message; empty for `Decline` and `End`.
    pub payload: Vec<u8>,
}

/// The text for a wire message.
pub fn encode(kind: Kind, payload: &[u8]) -> String {
    format!(
        "{}\n{PREFIX}{}:{}",
        kind.hint(),
        kind.name(),
        URL_SAFE_NO_PAD.encode(payload)
    )
}

/// Whether the text looks like a wire message at all (cheap; no decoding).
pub fn looks_like(text: &str) -> bool {
    text.len() <= MAX_TEXT && text.contains(PREFIX)
}

/// Reads a wire message; `None` for anything else.
pub fn parse(text: &str) -> Option<Wire> {
    if text.len() > MAX_TEXT {
        return None;
    }
    let mut found = None;
    for line in text.lines() {
        let line = line.trim_matches(|c: char| c == ' ' || c == '\t' || c == '\r');
        if let Some(rest) = line.strip_prefix(PREFIX) {
            if found.is_some() {
                return None;
            }
            found = Some(rest);
        } else if line.contains(PREFIX) {
            return None;
        }
    }
    let (kind, b64) = found?.split_once(':')?;
    let kind = Kind::of(kind)?;
    if b64.len() > MAX_PAYLOAD.div_ceil(3) * 4 {
        return None;
    }
    // Only the canonical form: the decoder refuses padding, other alphabets and non-zero tail bits.
    let payload = URL_SAFE_NO_PAD.decode(b64).ok()?;
    if payload.len() > MAX_PAYLOAD || kind.has_payload() == payload.is_empty() {
        return None;
    }
    Some(Wire { kind, payload })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_hint() {
        let t = encode(Kind::Msg, b"\x00\x01payload");
        assert!(t.starts_with("[Whinchat: encrypted message."));
        assert_eq!(
            parse(&t),
            Some(Wire {
                kind: Kind::Msg,
                payload: b"\x00\x01payload".to_vec()
            })
        );
        let end = encode(Kind::End, b"");
        assert_eq!(parse(&end).map(|w| w.kind), Some(Kind::End));
        // CRLF and indentation of a service that re-wraps.
        let crlf = t.replace('\n', "\r\n  ");
        assert!(parse(&crlf).is_some());
    }

    #[test]
    fn hostile_text_is_refused() {
        let good = encode(Kind::Invite, b"abc");
        let marker = good.lines().nth(1).unwrap().to_string();
        for bad in [
            String::new(),
            "whinchat-mls:1:".into(),
            "whinchat-mls:1:msg:".into(),
            "whinchat-mls:2:msg:YWJj".into(),
            "whinchat-mls:1:other:YWJj".into(),
            "whinchat-mls:1:msg:YWJj=".into(),
            "whinchat-mls:1:msg:YW+j".into(),
            "whinchat-mls:1:msg:YWJ".into(),
            "whinchat-mls:1:end:YWJj".into(),
            "whinchat-mls:1:msg:YWJj extra".into(),
            format!("{marker}\n{marker}"),
            format!("quoted > {marker}"),
            format!("whinchat-mls:1:msg:{}", "A".repeat(MAX_TEXT)),
            "whinchat-mls:1:msg:ÄÖÜ".into(),
        ] {
            assert_eq!(parse(&bad), None, "{bad:.80}");
        }
        assert!(parse(&format!("some text\n{marker}\nmore")).is_some());
    }
}
