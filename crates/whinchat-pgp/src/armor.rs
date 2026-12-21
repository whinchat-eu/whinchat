//! Finds OpenPGP messages in the text of a chat message.
//!
//! A chat service carries the armored message as ordinary text and may change
//! it on the way: quote marks (`> `), CRLF line ends, lines wrapped at another
//! width or joined, invisible characters. [`find`] reads such text strictly
//! and in bounded time and gives each block back as canonical armor that the
//! parser can take. Only `-----BEGIN PGP MESSAGE-----` blocks count: keys,
//! signed clear text and everything else is left as text, and nothing here
//! fetches or decrypts anything.
//!
//! Bounds: at most [`MAX_TEXT`] bytes are looked at, at most [`MAX_BLOCKS`]
//! blocks are returned and a block may not be larger than [`MAX_BLOCK`] bytes
//! (a bigger one is reported as [`Armor::TooLarge`], never parsed). The scan
//! is one pass over the lines; there is no regular expression and no
//! backtracking.

use std::ops::Range;

/// The most bytes of a message text that are searched.
pub const MAX_TEXT: usize = 512 * 1024;
/// The most bytes a block may have once its base64 text is joined.
pub const MAX_BLOCK: usize = 256 * 1024;
/// The most blocks returned for one text.
pub const MAX_BLOCKS: usize = 4;
/// The most header lines (`Version: ...`) that are skipped after the begin line.
const MAX_HEADER_LINES: usize = 16;
/// The longest header line.
const MAX_HEADER_LEN: usize = 256;

const BEGIN: &str = "-----BEGIN PGP MESSAGE-----";
const END: &str = "-----END PGP MESSAGE-----";

/// What a block holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Armor {
    /// Canonical armor: begin line, 64-column body, optional checksum, end line.
    Text(String),
    /// More than [`MAX_BLOCK`] bytes; not parsed.
    TooLarge,
}

/// One message found in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// The bytes of the text it covers (from the start of its first line to
    /// the end of its last line, without the line end).
    pub range: Range<usize>,
    pub armor: Armor,
}

/// Characters that services insert or that copy and paste adds; they carry no
/// meaning inside armor.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}'
    )
}

/// The line without a quote prefix, invisible characters and outer white space.
fn clean(line: &str) -> String {
    let stripped: String = line.chars().filter(|c| !is_invisible(*c)).collect();
    stripped
        .trim_start_matches(|c: char| c == '>' || c.is_whitespace())
        .trim_end()
        .to_string()
}

fn base64_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '+' || c == '/'
}

/// A whole body token: base64 text, up to two `=` at its end.
fn base64_token(t: &str) -> bool {
    let data = t.trim_end_matches('=');
    t.len() - data.len() <= 2 && data.chars().all(base64_char)
}

/// A checksum token: `=` and four base64 characters.
fn crc_token(t: &str) -> bool {
    t.len() == 5 && t.starts_with('=') && t[1..].chars().all(base64_char)
}

/// The canonical armor of a body, or `None` when the body is not base64.
fn canonical(lines: &[String]) -> Option<Armor> {
    let mut body = String::new();
    let mut crc: Option<&str> = None;
    let mut tokens = lines.iter().flat_map(|l| l.split_whitespace()).peekable();
    while let Some(t) = tokens.next() {
        if crc.is_some() {
            return None; // something after the checksum
        }
        if tokens.peek().is_none() && crc_token(t) {
            crc = Some(t);
        } else if base64_token(t) {
            // Padding may only end the body.
            if body.ends_with('=') {
                return None;
            }
            body.push_str(t);
        } else {
            return None;
        }
        if body.len() > MAX_BLOCK {
            return Some(Armor::TooLarge);
        }
    }
    // A message needs at least a packet header; the parser checks the rest.
    if body.len() < 8 || !body.len().is_multiple_of(4) {
        return None;
    }
    let mut out = String::with_capacity(body.len() + body.len() / 64 + 80);
    out.push_str(BEGIN);
    out.push_str("\n\n");
    for chunk in body.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).ok()?);
        out.push('\n');
    }
    if let Some(c) = crc {
        out.push_str(c);
        out.push('\n');
    }
    out.push_str(END);
    out.push('\n');
    Some(Armor::Text(out))
}

/// The messages in `text`, in order. See the module text for what is tolerated.
pub fn find(text: &str) -> Vec<Block> {
    let mut end = text.len().min(MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let text = &text[..end];
    let mut blocks = Vec::new();
    let mut offset = 0;
    // The open block: where it began, and its cleaned lines after the begin line.
    let mut open: Option<(usize, Vec<String>, usize)> = None;
    for raw in text.split('\n') {
        let line_start = offset;
        let line_end = offset + raw.trim_end_matches('\r').len();
        offset += raw.len() + 1;
        let line = clean(raw);
        if let Some(after) = line.strip_prefix(BEGIN) {
            // A second begin line restarts the block; the first was never closed.
            let rest = after.trim().to_string();
            let mut lines = Vec::new();
            if !rest.is_empty() {
                lines.push(rest);
            }
            open = Some((line_start, lines, 0));
            // The whole message on one line (a service joined the lines).
            if line.ends_with(END) && line.len() > BEGIN.len() + END.len() {
                let inner = line[BEGIN.len()..line.len() - END.len()].trim().to_string();
                open = None;
                if let Some(armor) = canonical(&drop_headers(vec![inner])) {
                    blocks.push(Block {
                        range: line_start..line_end,
                        armor,
                    });
                    if blocks.len() == MAX_BLOCKS {
                        return blocks;
                    }
                }
            }
        } else if let Some((start, lines, size)) = open.as_mut() {
            if line.ends_with(END) {
                let before = line[..line.len() - END.len()].trim().to_string();
                if !before.is_empty() {
                    lines.push(before);
                }
                let (start, lines) = (*start, std::mem::take(lines));
                open = None;
                if let Some(armor) = canonical(&drop_headers(lines)) {
                    blocks.push(Block {
                        range: start..line_end,
                        armor,
                    });
                    if blocks.len() == MAX_BLOCKS {
                        return blocks;
                    }
                }
            } else {
                *size += line.len();
                if *size > 2 * MAX_BLOCK {
                    // Far past any valid block: stop collecting, report it too large.
                    blocks.push(Block {
                        range: *start..line_end,
                        armor: Armor::TooLarge,
                    });
                    open = None;
                    if blocks.len() == MAX_BLOCKS {
                        return blocks;
                    }
                } else if !line.is_empty() {
                    lines.push(line);
                }
            }
        }
    }
    blocks
}

/// Removes header lines (`Name: value`; a colon is not a base64 character) from
/// the start of the body, up to a few of them.
fn drop_headers(lines: Vec<String>) -> Vec<String> {
    let mut skipped = 0;
    lines
        .into_iter()
        .filter(|l| {
            let header = skipped < MAX_HEADER_LINES && l.len() <= MAX_HEADER_LEN && l.contains(':');
            if header {
                skipped += 1;
            }
            !header
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "wV4DAAAAAAAAAAASAQdAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\nAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\n=AbCd";

    fn armored() -> String {
        format!("{BEGIN}\n\n{BODY}\n{END}\n")
    }

    fn only(text: &str) -> String {
        let b = find(text);
        assert_eq!(b.len(), 1, "{text:?}");
        match &b[0].armor {
            Armor::Text(t) => t.clone(),
            Armor::TooLarge => panic!("too large"),
        }
    }

    #[test]
    fn finds_a_plain_block_and_its_range() {
        let t = format!("hello\n{}\nbye", armored());
        let b = find(&t);
        assert_eq!(b.len(), 1);
        assert_eq!(&t[b[0].range.clone()], armored().trim_end());
    }

    #[test]
    fn canonical_armor_is_stable() {
        let a = only(&armored());
        assert_eq!(only(&a), a);
    }

    #[test]
    fn tolerates_quotes_crlf_invisible_characters_and_wrapping() {
        let want = only(&armored());
        let quoted: String = armored().lines().map(|l| format!("> {l}\n")).collect();
        assert_eq!(only(&quoted), want);
        assert_eq!(only(&armored().replace('\n', "\r\n")), want);
        let zw = armored()
            .replace("-----BEGIN", "-----\u{200B}BEGIN")
            .replace('A', "A\u{200B}");
        assert_eq!(only(&zw), want);
        // Joined into one line, and wrapped at 20 columns.
        assert_eq!(only(&armored().replace('\n', " ")), want);
        let (data, crc) = BODY.rsplit_once('\n').unwrap();
        let narrow = format!(
            "{BEGIN}\n\n{}\n{crc}\n{END}",
            data.replace('\n', "")
                .as_bytes()
                .chunks(20)
                .map(|c| std::str::from_utf8(c).unwrap())
                .collect::<Vec<_>>()
                .join("\n")
        );
        assert_eq!(only(&narrow), want);
    }

    #[test]
    fn skips_header_lines_and_works_without_the_blank_line() {
        let want = only(&armored());
        let h = format!("{BEGIN}\nVersion: Example 1\nComment: x y\n\n{BODY}\n{END}");
        assert_eq!(only(&h), want);
        let h2 = format!("{BEGIN}\nVersion: Example 1\n{BODY}\n{END}");
        assert_eq!(only(&h2), want);
    }

    #[test]
    fn rejects_what_is_not_a_message() {
        for t in [
            "",
            "-----BEGIN PGP MESSAGE-----",
            "-----BEGIN PGP MESSAGE-----\nAAAA\n",
            "-----BEGIN PGP PUBLIC KEY BLOCK-----\nAAAAAAAAAAAA\n-----END PGP PUBLIC KEY BLOCK-----",
            "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\nhi\n-----BEGIN PGP SIGNATURE-----\nAAAAAAAAAAAA\n-----END PGP SIGNATURE-----",
            "-----BEGIN PGP MESSAGE-----\n\nAAAA AAAA !!!!\n-----END PGP MESSAGE-----",
            "-----BEGIN PGP MESSAGE-----\n\nAAA=AAAAAAAA\n-----END PGP MESSAGE-----",
            "-----BEGIN PGP MESSAGE-----\n\nAAAAAAAAAAAAA\n-----END PGP MESSAGE-----",
            "text -----BEGIN PGP MESSAGE-----\n\nAAAAAAAAAAAA\n-----END PGP MESSAGE-----",
        ] {
            assert!(find(t).is_empty(), "{t:?}");
        }
    }

    #[test]
    fn a_second_begin_restarts_and_several_blocks_are_found() {
        let t = format!("{BEGIN}\n\nAAAA\n{}\n{}", armored(), armored());
        assert_eq!(find(&t).len(), 2);
        let many = armored().repeat(MAX_BLOCKS + 3);
        assert_eq!(find(&many).len(), MAX_BLOCKS);
    }

    #[test]
    fn size_limits_hold() {
        let big = format!("{BEGIN}\n\n{}\n{END}", "A".repeat(MAX_BLOCK + 8));
        let b = find(&big);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].armor, Armor::TooLarge);
        // A huge unterminated block does not take time or memory beyond the bound.
        let huge = format!("{BEGIN}\n{}", "AAAA\n".repeat(400_000));
        assert!(find(&huge).len() <= 1);
        // Text beyond the scan limit is not searched.
        let late = format!("{}{}", " ".repeat(MAX_TEXT + 10), armored());
        assert!(find(&late).is_empty());
    }

    #[test]
    fn never_splits_a_character() {
        let t = format!("{}é", "x".repeat(MAX_TEXT - 1));
        assert!(find(&t).is_empty());
    }
}
