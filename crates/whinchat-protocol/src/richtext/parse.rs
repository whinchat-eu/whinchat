//! The composer's source syntax to a [`Document`].
//!
//! The syntax is Markdown with two extensions: `<u>text</u>` underlines and
//! `{color:name}text{/color}` colours (names of the fixed palette only). A mark that
//! does not close stays text. Parsing is total: no input panics, only the first
//! [`MAX_PARSE_CHARS`] characters are parsed (the rest becomes plain lines), nesting stops
//! at [`MAX_DEPTH`] and an address is cut at [`MAX_URL_CHARS`].
//!
//! shortcut: a mark that does not close is found by scanning to the end of its line or
//! block, so the work is quadratic in the worst case; the character limit bounds it
//! (8000 squared steps). Upgrade to a stack-based pass when the limit grows.

use super::{Block, Color, Document, Inline};
use crate::model::Mention;

/// Characters that are parsed; a longer text goes on as plain lines.
pub const MAX_PARSE_CHARS: usize = 8000;
/// The deepest nesting of marks and links.
pub const MAX_DEPTH: usize = 6;
/// The longest address that becomes a link.
pub const MAX_URL_CHARS: usize = 2000;
/// The longest `mailto:` address kept.
const MAX_MAIL_CHARS: usize = 320;

/// The address when it is one an interface may link: `http` or `https`, a host, no user
/// information, no whitespace, control or direction-changing character.
pub fn safe_url(s: &str) -> Option<String> {
    let lower = s.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &s[8..]
    } else if lower.starts_with("http://") {
        &s[7..]
    } else {
        return None;
    };
    if s.chars().count() > MAX_URL_CHARS
        || s.chars().any(|c| {
            c.is_control() || c.is_whitespace() || is_bidi(c) || "<>\"'`\\^{}|".contains(c)
        })
    {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    // A port is up to five digits; a colon inside brackets belongs to an IPv6 address.
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !p.contains(']') => (h, p),
        _ => (authority, ""),
    };
    let port_ok = port.len() <= 5
        && port.bytes().all(|c| c.is_ascii_digit())
        && (port.is_empty() || port.parse::<u32>().is_ok_and(|n| n <= 65535));
    (port_ok && host_ok(host)).then(|| s.to_string())
}

/// A host name of letters, digits and hyphens in labels (a hyphen not at the end of a
/// label, ASCII only so that no look-alike letter passes), or an IP address in brackets.
fn host_ok(host: &str) -> bool {
    if let Some(ip) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return !ip.is_empty()
            && ip
                .chars()
                .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.');
    }
    // One dot at the end (a fully qualified name) is fine.
    let name = host.strip_suffix('.').unwrap_or(host);
    !name.is_empty()
        && name.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// [`safe_url`], or a `mailto:` address: the links a message may carry.
pub fn safe_link(s: &str) -> Option<String> {
    if let Some(u) = safe_url(s) {
        return Some(u);
    }
    let rest = s.get(..7).filter(|p| p.eq_ignore_ascii_case("mailto:"))?;
    let addr = &s[rest.len()..];
    let ok = !addr.is_empty()
        && s.chars().count() <= MAX_MAIL_CHARS
        && addr.contains('@')
        // No query: `?bcc=` and `&body=` would fill in a mail the reader did not see.
        && !addr.contains('?')
        && !addr.chars().any(|c| {
            c.is_control() || c.is_whitespace() || is_bidi(c) || "<>\"'`\\^{}|[]()".contains(c)
        });
    ok.then(|| s.to_string())
}

/// Characters that reorder text or hide it.
pub(crate) fn is_bidi(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// The characters a backslash protects: the marks, the brackets of links, and the first
/// character of a block (`> `, `# `, `- `, `+ `, `1. `). Any other backslash is text.
pub(super) fn is_markup(c: char) -> bool {
    matches!(
        c,
        '\\' | '`' | '*' | '_' | '~' | '[' | ']' | '<' | '{' | '>' | '#' | '+' | '-' | '.'
    )
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

struct Parser<'a> {
    chars: &'a [char],
    /// For each character, 0 or the number (1-based) of the mention that covers it.
    mention: &'a [u32],
    ids: &'a [&'a str],
    autolink_on: bool,
}

impl Parser<'_> {
    fn at(&self, i: usize, to: usize, token: &str) -> bool {
        for (k, t) in (i..).zip(token.chars()) {
            if k >= to || self.chars[k] != t {
                return false;
            }
        }
        true
    }

    /// Whether the backslash at `i` protects the character after it. It protects a
    /// character the syntax uses ([`is_markup`]); the marks of a block (`> `, `# `, `- `,
    /// `+ `, `1. `) only where a block starts (`from` is the start of the line), so
    /// `C:\-x` stays as typed. Two backslashes stand for one only before such a character
    /// again (or a mention or the end), so a path like `\\server\share` goes out as typed.
    fn escapes(&self, i: usize, from: usize, to: usize) -> bool {
        if i + 1 >= to || self.mention[i + 1] != 0 {
            return false;
        }
        match self.chars[i + 1] {
            '\\' => i + 2 >= to || self.mention[i + 2] != 0 || is_markup(self.chars[i + 2]),
            '>' | '#' | '+' | '-' => i == from,
            '.' => i > from && self.chars[i - 1].is_ascii_digit(),
            c => is_markup(c),
        }
    }

    fn inline(&self, from: usize, to: usize, depth: usize, links: bool) -> Vec<Inline> {
        let mut out: Vec<Inline> = Vec::new();
        let mut text = String::new();
        let mut i = from;
        macro_rules! flush {
            () => {
                if !text.is_empty() {
                    out.push(Inline::Text(std::mem::take(&mut text)));
                }
            };
        }
        while i < to {
            let c = self.chars[i];
            // A mention is one unit, whatever marks it holds.
            if self.mention[i] != 0 {
                let k = self.mention[i];
                let mut j = i;
                while j < to && self.mention[j] == k {
                    j += 1;
                }
                flush!();
                out.push(Inline::Mention {
                    text: self.chars[i..j].iter().collect(),
                    id: self
                        .ids
                        .get(k as usize - 1)
                        .copied()
                        .unwrap_or_default()
                        .to_string(),
                });
                i = j;
                continue;
            }
            if c == '\\' && self.escapes(i, from, to) {
                text.push(self.chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '`' {
                let n = self.run(i, to, '`');
                if let Some(close) = self.find_run(i + n, to, '`', n) {
                    flush!();
                    let inner: String = self.chars[i + n..close].iter().collect();
                    out.push(Inline::Code(inner.trim_matches(' ').to_string()));
                    i = close + n;
                    continue;
                }
                text.extend(std::iter::repeat_n('`', n));
                i += n;
                continue;
            }
            if depth < MAX_DEPTH {
                if let Some((node, next)) = self.emphasis(i, to, depth, links) {
                    flush!();
                    out.push(node);
                    i = next;
                    continue;
                }
                if links
                    && c == '['
                    && let Some((node, next)) = self.link(i, to, depth)
                {
                    flush!();
                    out.push(node);
                    i = next;
                    continue;
                }
                if let Some((node, next)) = self.extension(i, to, depth, links) {
                    flush!();
                    out.push(node);
                    i = next;
                    continue;
                }
            }
            if links
                && self.autolink_on
                && (c == 'h' || c == 'H')
                && (i == from || !is_word(self.chars[i - 1]))
                && let Some((url, next)) = self.autolink(i, to)
            {
                flush!();
                out.push(Inline::Link {
                    label: vec![Inline::Text(url.clone())],
                    url,
                });
                i = next;
                continue;
            }
            text.push(c);
            i += 1;
        }
        flush!();
        out
    }

    /// The length of the run of `c` at `i`.
    fn run(&self, i: usize, to: usize, c: char) -> usize {
        self.chars[i..to].iter().take_while(|x| **x == c).count()
    }

    /// The start of the first run of exactly `n` times `c` in `from..to`.
    fn find_run(&self, from: usize, to: usize, c: char, n: usize) -> Option<usize> {
        let mut i = from;
        while i < to {
            if self.chars[i] == c {
                let len = self.run(i, to, c);
                if len == n {
                    return Some(i);
                }
                i += len;
            } else {
                i += 1;
            }
        }
        None
    }

    /// `<u>…</u>` and `{color:name}…{/color}`.
    fn extension(&self, i: usize, to: usize, depth: usize, links: bool) -> Option<(Inline, usize)> {
        let (open_len, color, open, close) = match self.chars[i] {
            '<' if self.at(i, to, "<u>") => (3, None, "<u>", "</u>"),
            '{' if self.at(i, to, "{color:") => {
                let end = (i + 7..to.min(i + 7 + 16)).find(|k| self.chars[*k] == '}')?;
                let name: String = self.chars[i + 7..end].iter().collect();
                (
                    end + 1 - i,
                    Some(Color::from_name(&name)?),
                    "{color:",
                    "{/color}",
                )
            }
            _ => return None,
        };
        let start = i + open_len;
        let close_at = self.find_matching(start, to, open, close)?;
        let inner = self.inline(start, close_at, depth + 1, links);
        let node = match color {
            Some(color) => Inline::Color { color, inner },
            None => Inline::Underline(inner),
        };
        Some((node, close_at + close.chars().count()))
    }

    /// The `close` token that ends the element opened before `from`, counting nested
    /// `open` tokens; code spans and escapes hide their contents.
    fn find_matching(&self, from: usize, to: usize, open: &str, close: &str) -> Option<usize> {
        let mut depth = 0usize;
        let mut j = from;
        while j < to {
            if self.mention[j] != 0 {
                j += 1;
                continue;
            }
            match self.chars[j] {
                '`' => {
                    let k = self.run(j, to, '`');
                    j = self.find_run(j + k, to, '`', k).map_or(j + k, |c| c + k);
                    continue;
                }
                '\\' => {
                    j += 2;
                    continue;
                }
                _ => {}
            }
            if self.at(j, to, close) {
                if depth == 0 {
                    return Some(j);
                }
                depth -= 1;
                j += close.chars().count();
            } else if self.at(j, to, open) {
                depth += 1;
                j += open.chars().count();
            } else {
                j += 1;
            }
        }
        None
    }

    fn emphasis(&self, i: usize, to: usize, depth: usize, links: bool) -> Option<(Inline, usize)> {
        let c = self.chars[i];
        let (n, kind) = match c {
            '*' | '_' if i + 1 < to && self.chars[i + 1] == c => (2, c),
            '*' | '_' => (1, c),
            '~' if i + 1 < to && self.chars[i + 1] == '~' => (2, '~'),
            _ => return None,
        };
        // `_` opens only at a word start, so `snake_case_name` stays as it is.
        if kind == '_' && i > 0 && is_word(self.chars[i - 1]) {
            return None;
        }
        let start = i + n;
        if start >= to || self.chars[start].is_whitespace() {
            return None;
        }
        // First a closing run of exactly the length of the opening one, then (for
        // `***x***`) the end of a longer run.
        for exact in [true, false] {
            let mut j = start;
            while j < to {
                if self.mention[j] != 0 {
                    j += 1;
                    continue;
                }
                match self.chars[j] {
                    '`' => {
                        // Code spans inside emphasis hide their markers.
                        let k = self.run(j, to, '`');
                        j = self
                            .find_run(j + k, to, '`', k)
                            .map_or(j + k, |close| close + k);
                        continue;
                    }
                    '\\' => {
                        j += 2;
                        continue;
                    }
                    c if c == kind => {
                        let len = self.run(j, to, kind);
                        let fits = if exact { len == n } else { len > n };
                        if fits && j > start && !self.chars[j - 1].is_whitespace() {
                            let close = j + len - n;
                            if kind != '_' || close + n >= to || !is_word(self.chars[close + n]) {
                                let inner = self.inline(start, close, depth + 1, links);
                                let node = match (n, kind) {
                                    (2, '~') => Inline::Strike(inner),
                                    (2, _) => Inline::Bold(inner),
                                    _ => Inline::Italic(inner),
                                };
                                return Some((node, close + n));
                            }
                        }
                        j += len;
                        continue;
                    }
                    _ => {}
                }
                j += 1;
            }
        }
        None
    }

    fn link(&self, i: usize, to: usize, depth: usize) -> Option<(Inline, usize)> {
        // The label ends at the first `]` that is followed by `(`.
        let mut close = i + 1;
        while close < to && (self.mention[close] != 0 || self.chars[close] != ']') {
            if self.chars[close] == '\\' {
                close += 1;
            }
            close += 1;
        }
        if close + 1 >= to || self.chars[close] != ']' || self.chars[close + 1] != '(' {
            return None;
        }
        let url_from = close + 2;
        let mut depth_paren = 0usize;
        let mut end = url_from;
        while end < to {
            match self.chars[end] {
                '(' => depth_paren += 1,
                ')' if depth_paren == 0 => break,
                ')' => depth_paren -= 1,
                c if c.is_whitespace() => return None,
                _ => {}
            }
            // A person's name is no part of an address.
            if self.mention[end] != 0 {
                return None;
            }
            end += 1;
        }
        if end >= to {
            return None;
        }
        let url = safe_link(&self.chars[url_from..end].iter().collect::<String>())?;
        let label = self.inline(i + 1, close, depth + 1, false);
        if label.is_empty() {
            return None;
        }
        Some((Inline::Link { url, label }, end + 1))
    }

    fn autolink(&self, i: usize, to: usize) -> Option<(String, usize)> {
        let rest: String = self.chars[i..to.min(i + 8)].iter().collect();
        let lower = rest.to_ascii_lowercase();
        if !lower.starts_with("http://") && !lower.starts_with("https://") {
            return None;
        }
        let mut end = i;
        while end < to
            && end - i <= MAX_URL_CHARS
            && !self.chars[end].is_whitespace()
            && self.mention[end] == 0
            && !"<>\"'`".contains(self.chars[end])
        {
            end += 1;
        }
        // Closing punctuation belongs to the sentence, a bracket only when it was opened.
        while end > i {
            let last = self.chars[end - 1];
            let opened = |open: char| {
                self.chars[i..end].iter().filter(|c| **c == open).count()
                    >= self.chars[i..end].iter().filter(|c| **c == last).count()
            };
            let trim = match last {
                '.' | ',' | ';' | ':' | '!' | '?' | '*' | '_' | '~' => true,
                ')' => !opened('('),
                ']' => !opened('['),
                _ => false,
            };
            if !trim {
                break;
            }
            end -= 1;
        }
        let url = safe_url(&self.chars[i..end].iter().collect::<String>())?;
        Some((url, end))
    }
}

/// What a list under construction holds.
struct OpenList {
    ordered: bool,
    start: u32,
    items: Vec<Vec<Inline>>,
}

fn flush_quote(out: &mut Vec<Block>, quote: &mut Vec<Vec<Inline>>) {
    if !quote.is_empty() {
        out.push(Block::Quote(std::mem::take(quote)));
    }
}

fn flush_list(out: &mut Vec<Block>, list: &mut Option<OpenList>) {
    if let Some(l) = list.take() {
        out.push(Block::List {
            ordered: l.ordered,
            start: l.start,
            items: l.items,
        });
    }
}

/// `1. ` at the start of `line`: the number and the length of the marker.
fn ordered_marker(line: &[char]) -> Option<(u32, usize)> {
    let digits = line.iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0
        || digits > 9
        || line.get(digits) != Some(&'.')
        || line.get(digits + 1) != Some(&' ')
    {
        return None;
    }
    let n = line[..digits].iter().collect::<String>().parse().ok()?;
    Some((n, digits + 2))
}

/// Splits `chars` into lines and lines into blocks.
fn blocks(p: &Parser<'_>) -> Vec<Block> {
    let mut out = Vec::new();
    let mut quote: Vec<Vec<Inline>> = Vec::new();
    let mut list: Option<OpenList> = None;
    let mut fence: Option<String> = None;
    let mut start = 0;
    let n = p.chars.len();
    while start <= n {
        let end = p.chars[start..]
            .iter()
            .position(|c| *c == '\n')
            .map_or(n, |k| start + k);
        let line = &p.chars[start..end];
        let line = if line.last() == Some(&'\r') {
            &line[..line.len() - 1]
        } else {
            line
        };
        let line_end = start + line.len();
        let trimmed_at = start + line.iter().take_while(|c| **c == ' ').count().min(3);
        let is_fence = p.chars[trimmed_at..line_end].starts_with(&['`', '`', '`']);
        let first_free = !line.is_empty() && p.mention[start] == 0;
        if let Some(body) = fence.as_mut() {
            if is_fence {
                out.push(Block::Code(std::mem::take(body)));
                fence = None;
            } else {
                if !body.is_empty() {
                    body.push('\n');
                }
                body.extend(line);
            }
        } else if is_fence {
            flush_quote(&mut out, &mut quote);
            flush_list(&mut out, &mut list);
            fence = Some(String::new());
        } else if first_free && line[0] == '>' {
            flush_list(&mut out, &mut list);
            let mut from = start + 1;
            if p.chars.get(from) == Some(&' ') && from < line_end {
                from += 1;
            }
            quote.push(p.inline(from, line_end, 0, true));
        } else {
            flush_quote(&mut out, &mut quote);
            let bullet = first_free
                && line.len() >= 2
                && matches!(line[0], '-' | '*' | '+')
                && line[1] == ' ';
            let numbered = if first_free && !bullet {
                ordered_marker(line)
            } else {
                None
            };
            let hashes = line.iter().take_while(|c| **c == '#').count();
            if bullet || numbered.is_some() {
                let (ordered, number, marker) = match numbered {
                    Some((num, len)) => (true, num, len),
                    None => (false, 1, 2),
                };
                if list.as_ref().is_some_and(|l| l.ordered != ordered) {
                    flush_list(&mut out, &mut list);
                }
                let open = list.get_or_insert(OpenList {
                    ordered,
                    start: number,
                    items: Vec::new(),
                });
                open.items.push(p.inline(start + marker, line_end, 0, true));
            } else if first_free
                && (1..=3).contains(&hashes)
                && line.get(hashes) == Some(&' ')
                && line[hashes + 1..].iter().any(|c| !c.is_whitespace())
            {
                flush_list(&mut out, &mut list);
                out.push(Block::Heading {
                    level: hashes as u8,
                    text: p.inline(start + hashes + 1, line_end, 0, true),
                });
            } else {
                flush_list(&mut out, &mut list);
                out.push(Block::Line(p.inline(start, line_end, 0, true)));
            }
        }
        if end >= n {
            break;
        }
        start = end + 1;
    }
    if let Some(body) = fence {
        out.push(Block::Code(body));
    }
    flush_quote(&mut out, &mut quote);
    flush_list(&mut out, &mut list);
    out
}

impl Document {
    /// Reads `source` (the syntax is described in the module text). `mentions` count
    /// characters (Unicode scalar values) of `source`; each is one unit that no mark
    /// can cut, and a range outside the text is ignored. With `autolink`, a bare
    /// `http(s)` address becomes a link (what a reader of a message wants; a composer
    /// sends bare addresses as the plain text they are).
    pub fn parse(source: &str, mentions: &[Mention], autolink: bool) -> Document {
        let all: Vec<char> = source.trim_end_matches(['\n', '\r', ' ']).chars().collect();
        let parsed = all.len().min(MAX_PARSE_CHARS);
        let mut mention = vec![0u32; parsed];
        let mut ids: Vec<&str> = Vec::new();
        for m in mentions {
            let end = m.start.saturating_add(m.len).min(parsed);
            if m.len > 0 && m.start < end && ids.len() < u32::MAX as usize {
                ids.push(m.account_or_user_id.0.as_str());
                let k = ids.len() as u32;
                for slot in &mut mention[m.start..end] {
                    // The first range that covers a character keeps it.
                    if *slot == 0 {
                        *slot = k;
                    }
                }
            }
        }
        let parser = Parser {
            chars: &all[..parsed],
            mention: &mention,
            ids: &ids,
            autolink_on: autolink,
        };
        let mut doc = Document {
            blocks: blocks(&parser),
        };
        // What was not parsed is plain text, line breaks kept; the first piece goes on the
        // line the limit cut.
        if all.len() > parsed {
            let rest: String = all[parsed..].iter().collect();
            for (k, l) in rest.split('\n').enumerate() {
                let text = Inline::Text(l.trim_end_matches('\r').to_string());
                match (k, doc.blocks.last_mut()) {
                    (0, Some(Block::Line(line))) => line.push(text),
                    _ => doc.blocks.push(Block::Line(vec![text])),
                }
            }
        }
        doc
    }
}
