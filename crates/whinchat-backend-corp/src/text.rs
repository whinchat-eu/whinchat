// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! String helpers that are safe on any input, including text from the
//! network (message HTML, service replies, addresses).
//!
//! A `&str` can only be cut on a character boundary: `&s[..n]` panics when
//! byte `n` falls inside a multi-byte character, and `&s[i + 1..i + 3]`
//! does the same after a `%` followed by "é". These helpers work on bytes
//! or check boundaries, so they never panic.

/// Whether `c` is a control character or one that reorders or hides text
/// (bidi marks and overrides, zero-width space, word joiner, BOM): what
/// shouldn't be shown from a name or label someone else picked. The
/// joiners emoji and scripts need (U+200C, U+200D) are not among them.
pub fn hides_or_reorders(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061C}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// `s` cut to at most `max` bytes, never inside a character (for logging
/// the start of a service's reply).
pub fn truncate_utf8(s: &str, max: usize) -> &str {
    &s[..s.floor_char_boundary(max)]
}

/// The value of one hex digit.
fn hex_digit(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// The byte a `%XY` escape at `b[i]` stands for.
fn escape_at(b: &[u8], i: usize) -> Option<u8> {
    let hi = hex_digit(*b.get(i + 1)?)?;
    let lo = hex_digit(*b.get(i + 2)?)?;
    Some((hi << 4) | lo)
}

/// `s` with its `%XY` escapes undone. A `%` that doesn't start a valid
/// escape is kept as it is, and bytes that aren't UTF-8 become U+FFFD; `+`
/// stays `+` (this is a path or address, not a form).
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = escape_at(b, i)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `s` with its `%XY` escapes undone, or None when a `%` doesn't start a
/// valid escape or the result isn't UTF-8.
pub fn percent_decode_strict(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(escape_at(b, i)?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    #[test]
    fn a_percent_before_a_multibyte_character_does_not_panic() {
        // "%aé" panicked in every copy that sliced `&s[i + 1..i + 3]`.
        assert_eq!(percent_decode("%aé"), "%aé");
        assert_eq!(percent_decode("x%é"), "x%é");
        assert_eq!(percent_decode("%éa"), "%éa");
        assert_eq!(percent_decode_strict("%aé"), None);
        assert_eq!(percent_decode_strict("x%é"), None);
    }

    #[test]
    fn escapes_are_undone() {
        assert_eq!(percent_decode("OST%20Notebook"), "OST Notebook");
        assert_eq!(percent_decode("caf%C3%A9"), "café");
        assert_eq!(percent_decode("a+b%2B"), "a+b+");
        assert_eq!(percent_decode("Q%26A"), "Q&A");
        assert_eq!(percent_decode_strict("caf%c3%a9"), Some("café".into()));
        assert_eq!(percent_decode_strict("plain"), Some("plain".into()));
    }

    #[test]
    fn broken_escapes_are_kept_or_refused() {
        for s in ["%", "%4", "50%", "%zz", "%+1", "%-1", "a%%41"] {
            assert_eq!(percent_decode_strict(s), None, "{s}");
        }
        assert_eq!(percent_decode("%"), "%");
        assert_eq!(percent_decode("%4"), "%4");
        assert_eq!(percent_decode("50%"), "50%");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode("%+1"), "%+1");
        assert_eq!(percent_decode("a%%41"), "a%A");
        assert_eq!(percent_decode("%41%"), "A%");
    }

    #[test]
    fn bytes_that_are_not_utf8() {
        assert_eq!(percent_decode("a%FFb"), "a\u{FFFD}b");
        assert_eq!(percent_decode_strict("a%FFb"), None);
    }

    #[test]
    fn truncation_stops_before_a_split_character() {
        let s = "aé"; // bytes: a, 0xC3, 0xA9
        assert_eq!(truncate_utf8(s, 0), "");
        assert_eq!(truncate_utf8(s, 1), "a");
        assert_eq!(truncate_utf8(s, 2), "a");
        assert_eq!(truncate_utf8(s, 3), "aé");
        assert_eq!(truncate_utf8(s, 300), "aé");
        // A service body with a multi-byte character across the old cut
        // (`&body[..body.len().min(300)]` panicked on this).
        let body = format!("{}é tail", "x".repeat(299));
        assert_eq!(truncate_utf8(&body, 300), "x".repeat(299));
        let emoji = format!("{}😀", "y".repeat(198));
        assert_eq!(truncate_utf8(&emoji, 200), "y".repeat(198));
        assert_eq!(truncate_utf8("😀", 3), "");
        assert_eq!(truncate_utf8("😀", 4), "😀");
        assert_eq!(truncate_utf8("", 5), "");
    }
}
