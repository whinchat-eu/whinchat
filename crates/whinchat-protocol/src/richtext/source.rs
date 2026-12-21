//! A [`Document`] written as source syntax (what `parse` reads).
//!
//! This is how a received message reaches the interface: `Message::text` carries
//! source syntax, so what a service sends as HTML or entities, once it passed the
//! allowlist, is shown by the same renderer as everything else. Text is escaped, so a
//! plain `*` of the sender is not a mark.

use super::parse::is_markup;
use super::{Block, Document, Inline};

fn escape_text(t: &str, out: &mut String) {
    let chars: Vec<char> = t.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let prev = i.checked_sub(1).map(|k| chars[k]);
        let next = chars.get(i + 1).copied();
        let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let escape = match c {
            // Only a backslash a mark could follow is doubled: the end of the text (a mark
            // may come after it) or before a character the syntax uses.
            '\\' => next.is_none_or(is_markup),
            '`' | '[' | ']' | '*' => true,
            '_' => !(word(prev) && word(next)),
            '~' => !(prev.is_some() && next.is_some() && prev != Some('~') && next != Some('~')),
            '<' => next == Some('u') || next.is_none(),
            '{' => next == Some('c') || next.is_none(),
            _ => false,
        };
        if escape {
            out.push('\\');
        }
        out.push(c);
    }
}

fn code_span(t: &str, out: &mut String) {
    let t = t.replace('\n', " ");
    // A fence length that no run inside has (and not three: that would open a code block).
    let runs: Vec<usize> = t.split(|c| c != '`').map(str::len).collect();
    let n = (1..).find(|n| *n != 3 && !runs.contains(n)).unwrap_or(1);
    let fence = "`".repeat(n);
    out.push_str(&fence);
    if t.starts_with('`') || t.ends_with('`') {
        out.push(' ');
        out.push_str(&t);
        out.push(' ');
    } else {
        out.push_str(&t);
    }
    out.push_str(&fence);
}

/// Writes `inner` between `mark` and `mark`, spaces at its ends moved outside (a mark
/// that opens before a space is not a mark).
fn wrapped(mark: &str, close: &str, inner: &[Inline], out: &mut String, m: &mut Mention) {
    let mut body = String::new();
    inline(inner, &mut body, true, m);
    let trimmed = body.trim_matches(' ');
    if trimmed.is_empty() {
        out.push_str(&body);
        return;
    }
    let lead = body.len() - body.trim_start_matches(' ').len();
    let tail = body.len() - body.trim_end_matches(' ').len();
    out.push_str(&body[..lead]);
    out.push_str(mark);
    out.push_str(trimmed);
    out.push_str(close);
    out.push_str(&body[body.len() - tail..]);
}

/// How a mention is written: its text and id to what goes into the source.
pub(super) type Mention<'a> = dyn FnMut(&str, &str) -> String + 'a;

fn inline(nodes: &[Inline], out: &mut String, links: bool, m: &mut Mention) {
    for n in nodes {
        match n {
            Inline::Text(t) => escape_text(t, out),
            // A mention is a unit; its marks would not be read as marks, so it stays as shown.
            Inline::Mention { text, id } => out.push_str(&m(text, id)),
            Inline::Bold(i) => wrapped("**", "**", i, out, m),
            Inline::Italic(i) => wrapped("*", "*", i, out, m),
            Inline::Strike(i) => wrapped("~~", "~~", i, out, m),
            Inline::Underline(i) => wrapped("<u>", "</u>", i, out, m),
            Inline::Color { color, inner } => wrapped(
                &format!("{{color:{}}}", color.name()),
                "{/color}",
                inner,
                out,
                m,
            ),
            Inline::Code(t) => code_span(t, out),
            Inline::Link { url, label } if links => {
                out.push('[');
                inline(label, out, false, m);
                out.push_str("](");
                // The characters of the syntax are written as the escapes they stand for.
                for c in url.chars() {
                    match c {
                        '(' => out.push_str("%28"),
                        ')' => out.push_str("%29"),
                        '*' => out.push_str("%2A"),
                        '~' => out.push_str("%7E"),
                        _ => out.push(c),
                    }
                }
                out.push(')');
            }
            Inline::Link { label, .. } => inline(label, out, false, m),
        }
    }
}

/// A line that would be read as a block start gets a backslash.
fn guard_line(line: &mut String) {
    let b = line.as_bytes();
    let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if (1..=9).contains(&digits) && b.get(digits) == Some(&b'.') && b.get(digits + 1) == Some(&b' ')
    {
        line.insert(digits, '\\');
        return;
    }
    let hashes = b.iter().take_while(|c| **c == b'#').count();
    if matches!(b.first(), Some(b'>' | b'-' | b'+'))
        || ((1..=3).contains(&hashes) && b.get(hashes) == Some(&b' '))
    {
        line.insert(0, '\\');
    }
}

impl Document {
    /// The document as source syntax; reading it again gives the same document (up to
    /// the merging of neighbouring text and the trimming `parse` does).
    pub fn to_source(&self) -> String {
        self.to_source_with(&mut |text, _| text.to_string())
    }

    /// As [`to_source`](Self::to_source), writing each mention as `mention(text, id)`
    /// returns it (for services that name people their own way); the result is not
    /// escaped.
    pub fn to_source_with(&self, mention: &mut Mention) -> String {
        let m = mention;
        let mut lines: Vec<String> = Vec::new();
        for block in &self.blocks {
            match block {
                Block::Line(i) => {
                    let mut l = String::new();
                    inline(i, &mut l, true, m);
                    guard_line(&mut l);
                    lines.push(l);
                }
                Block::Heading { level, text } => {
                    let mut l = format!("{} ", "#".repeat(usize::from((*level).clamp(1, 3))));
                    inline(text, &mut l, true, m);
                    lines.push(l);
                }
                Block::Quote(rows) => {
                    for r in rows {
                        let mut l = String::from("> ");
                        inline(r, &mut l, true, m);
                        lines.push(l);
                    }
                }
                Block::Code(t) => {
                    lines.push("```".into());
                    // A line that would close the block is pushed out of reach of the fence.
                    lines.extend(t.split('\n').map(|l| {
                        if l.trim_start_matches(' ').starts_with("```")
                            && l.len() - l.trim_start_matches(' ').len() < 4
                        {
                            format!("    {l}")
                        } else {
                            l.to_string()
                        }
                    }));
                    lines.push("```".into());
                }
                Block::List {
                    ordered,
                    start,
                    items,
                } => {
                    for (k, it) in items.iter().enumerate() {
                        let mut l = if *ordered {
                            format!("{}. ", start.saturating_add(k as u32))
                        } else {
                            "- ".to_string()
                        };
                        inline(it, &mut l, true, m);
                        lines.push(l);
                    }
                }
            }
        }
        lines.join("\n")
    }
}
