//! The origin marker of a mirrored event.
//!
//! `wcb1.<event hash>.<account tag>`: the first 16 bytes of a SHA-256 over
//! the source account and the source event id (length-prefixed, with a
//! domain tag), and the first 4 bytes of one over the source account alone.
//! The hash lets the sync find the copy of a source event again without
//! reading anything of the source; the account tag lets one pair manage its
//! own copies and leave those of another pair alone. Neither says anything
//! about the event (a hash is not encryption: whoever knows the account id
//! and an event id can check a guess, which is why the marker is stored in
//! the target calendar only as a property of the block).

use sha2::{Digest, Sha256};

/// The prefix of every marker this program makes.
pub const PREFIX: &str = "wcb1";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn digest(domain: &str, parts: &[&str]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(domain.as_bytes());
    for p in parts {
        h.update((p.len() as u64).to_be_bytes());
        h.update(p.as_bytes());
    }
    h.finalize().into()
}

/// A parsed marker.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Marker {
    /// 32 hex digits.
    pub event: String,
    /// 8 hex digits.
    pub account: String,
}

/// The tag of a source account.
pub fn account_tag(source_account: &str) -> String {
    hex(&digest("whinchat/origin/account/v1", &[source_account])[..4])
}

/// The marker of the copy of `source_event` of `source_account`.
pub fn make(source_account: &str, source_event: &str) -> String {
    let event = hex(&digest("whinchat/origin/event/v1", &[source_account, source_event])[..16]);
    format!("{PREFIX}.{event}.{}", account_tag(source_account))
}

/// Reads a marker; `None` for anything this program did not make.
pub fn parse(s: &str) -> Option<Marker> {
    let mut it = s.split('.');
    let (p, event, account) = (it.next()?, it.next()?, it.next()?);
    let hex_of = |t: &str, n: usize| {
        t.len() == n && t.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    (it.next().is_none() && p == PREFIX && hex_of(event, 32) && hex_of(account, 8)).then(|| {
        Marker {
            event: event.to_string(),
            account: account.to_string(),
        }
    })
}

/// Whether `marker` is one of this program's made for `source_account`.
pub fn is_from(marker: &str, source_account: &str) -> bool {
    parse(marker).is_some_and(|m| m.account == account_tag(source_account))
}
