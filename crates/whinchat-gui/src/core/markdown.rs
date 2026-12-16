//! A small Markdown reader for message texts, and the safe rich text it writes.
//!
//! Foreign text is data. This module never passes a byte of it through as
//! markup: the text is parsed into a tree of a few node kinds, and the output
//! is written from the tree with every character of the text escaped. The only
//! tags in the output are `b`, `i`, `s`, `tt`, `pre`, `blockquote`, `br` and
//! `a href`, and `href` is an `http` or `https` address that passed
//! [`safe_url`]. That is the whole contract; `tests::the_output_has_only_the_allowed_tags`
//! and the fuzz target `markdown_render` check it.
//!
//! Supported: `**bold**`, `*italic*`, `_italic_`, `~~strike~~`, `` `code` ``, fenced
//! code blocks, `> quote` lines, `- ` list lines, `[text](https://address)` and
//! bare `http(s)://` addresses, `\` before a punctuation mark, and mentions (ranges
//! of the text that are shown in bold). Everything else is plain text.
//!
//! Bounds: only the first [`MAX_MARKDOWN_CHARS`] characters are parsed (the rest
//! is shown as plain text), nesting stops at [`MAX_DEPTH`], an address is cut at
//! [`MAX_URL_CHARS`]. Parsing is total: no input panics.

use whinchat_protocol::Mention;

/// Characters that are parsed; a longer text goes on as plain text.
pub const MAX_MARKDOWN_CHARS: usize = 8000;
/// The deepest nesting of emphasis and links.
pub const MAX_DEPTH: usize = 6;
/// The longest address that becomes a link.
pub const MAX_URL_CHARS: usize = 2000;

/// What a text looks like once rendered.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rendered {
    /// Qt rich text built from the allowed tags only.
    pub html: String,
    /// The text without markup, for screen readers, notifications and copying.
    pub plain: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Text(String),
    Mention(String),
    Bold(Vec<Node>),
    Italic(Vec<Node>),
    Strike(Vec<Node>),
    Code(String),
    Link { url: String, label: Vec<Node> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Block {
    /// A line of inline nodes, possibly after a list bullet.
    Line(Vec<Node>),
    Quote(Vec<Vec<Node>>),
    Fence(String),
}

/// The address when it is one the interface may link: `http` or `https`, a host,
/// no user information, no whitespace, control or direction-changing character.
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
    let host = authority.rsplit_once(':').map_or(authority, |(h, port)| {
        if port.chars().all(|c| c.is_ascii_digit()) {
            h
        } else {
            authority
        }
    });
    let ok_host = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '[' | ']' | ':'));
    ok_host.then(|| s.to_string())
}

/// Characters that reorder text or hide it.
fn is_bidi(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

struct Parser<'a> {
    chars: &'a [char],
    /// For each character, whether a mention covers it.
    mention: &'a [bool],
}

impl Parser<'_> {
    fn inline(&self, from: usize, to: usize, depth: usize, links: bool) -> Vec<Node> {
        let mut out: Vec<Node> = Vec::new();
        let mut text = String::new();
        let mut i = from;
        macro_rules! flush {
            () => {
                if !text.is_empty() {
                    out.push(Node::Text(std::mem::take(&mut text)));
                }
            };
        }
        while i < to {
            let c = self.chars[i];
            // A mention is shown as it is, in bold.
            if self.mention[i] {
                let mut j = i;
                while j < to && self.mention[j] {
                    j += 1;
                }
                flush!();
                out.push(Node::Mention(self.chars[i..j].iter().collect()));
                i = j;
                continue;
            }
            if c == '\\'
                && i + 1 < to
                && self.chars[i + 1].is_ascii_punctuation()
                && !self.mention[i + 1]
            {
                text.push(self.chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '`' {
                let n = self.run(i, to, '`');
                if let Some(close) = self.find_run(i + n, to, '`', n) {
                    flush!();
                    let inner: String = self.chars[i + n..close].iter().collect();
                    out.push(Node::Code(inner.trim_matches(' ').to_string()));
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
            }
            if links
                && (c == 'h' || c == 'H')
                && (i == from || !is_word(self.chars[i - 1]))
                && let Some((url, next)) = self.autolink(i, to)
            {
                flush!();
                out.push(Node::Link {
                    label: vec![Node::Text(url.clone())],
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

    fn emphasis(&self, i: usize, to: usize, depth: usize, links: bool) -> Option<(Node, usize)> {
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
                                    (2, '~') => Node::Strike(inner),
                                    (2, _) => Node::Bold(inner),
                                    _ => Node::Italic(inner),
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

    fn link(&self, i: usize, to: usize, depth: usize) -> Option<(Node, usize)> {
        // The label ends at the first `]` that is followed by `(`.
        let mut close = i + 1;
        while close < to && self.chars[close] != ']' {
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
            end += 1;
        }
        if end >= to {
            return None;
        }
        let url = safe_url(&self.chars[url_from..end].iter().collect::<String>())?;
        let label = self.inline(i + 1, close, depth + 1, false);
        if label.is_empty() {
            return None;
        }
        Some((Node::Link { url, label }, end + 1))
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
            && !self.mention[end]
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

/// Splits `chars` into lines and lines into blocks.
fn blocks(p: &Parser<'_>) -> Vec<Block> {
    let mut out = Vec::new();
    let mut quote: Vec<Vec<Node>> = Vec::new();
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
        if let Some(body) = fence.as_mut() {
            if is_fence {
                out.push(Block::Fence(std::mem::take(body)));
                fence = None;
            } else {
                if !body.is_empty() {
                    body.push('\n');
                }
                body.extend(line);
            }
        } else if is_fence {
            flush_quote(&mut out, &mut quote);
            fence = Some(String::new());
        } else if p.chars[start..line_end].first() == Some(&'>') {
            let mut from = start + 1;
            if p.chars.get(from) == Some(&' ') && from < line_end {
                from += 1;
            }
            quote.push(p.inline(from, line_end, 0, true));
        } else {
            flush_quote(&mut out, &mut quote);
            let mut from = start;
            let bullet = line.len() >= 2
                && matches!(line[0], '-' | '*' | '+')
                && line[1] == ' '
                && !p.mention[start];
            let mut nodes = Vec::new();
            if bullet {
                nodes.push(Node::Text("\u{2022} ".to_string()));
                from += 2;
            }
            nodes.extend(p.inline(from, line_end, 0, true));
            out.push(Block::Line(nodes));
        }
        if end >= n {
            break;
        }
        start = end + 1;
    }
    if let Some(body) = fence {
        out.push(Block::Fence(body));
    }
    flush_quote(&mut out, &mut quote);
    out
}

fn flush_quote(out: &mut Vec<Block>, quote: &mut Vec<Vec<Node>>) {
    if !quote.is_empty() {
        out.push(Block::Quote(std::mem::take(quote)));
    }
}

/// Characters with a meaning in rich text.
fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            // A control character is never shown (tab and the line break are kept apart).
            c if c.is_control() && c != '\t' => {}
            c if is_bidi(c) => {}
            c => out.push(c),
        }
    }
}

fn plain_of(s: &str, out: &mut String) {
    out.extend(
        s.chars()
            .filter(|c| (!c.is_control() || *c == '\t') && !is_bidi(*c)),
    );
}

fn write_nodes(nodes: &[Node], html: &mut String, plain: &mut String) {
    for node in nodes {
        match node {
            Node::Text(t) => {
                escape(t, html);
                plain_of(t, plain);
            }
            Node::Mention(t) => {
                html.push_str("<b>");
                escape(t, html);
                html.push_str("</b>");
                plain_of(t, plain);
            }
            Node::Bold(inner) => wrap("b", inner, html, plain),
            Node::Italic(inner) => wrap("i", inner, html, plain),
            Node::Strike(inner) => wrap("s", inner, html, plain),
            Node::Code(t) => {
                html.push_str("<tt>");
                escape(t, html);
                html.push_str("</tt>");
                plain_of(t, plain);
            }
            Node::Link { url, label } => {
                html.push_str("<a href=\"");
                escape(url, html);
                html.push_str("\">");
                let before = plain.len();
                write_nodes(label, html, plain);
                html.push_str("</a>");
                // The reader of the plain text sees where a link with its own label goes.
                if plain[before..] != *url {
                    plain.push_str(" (");
                    plain_of(url, plain);
                    plain.push(')');
                }
            }
        }
    }
}

fn wrap(tag: &str, inner: &[Node], html: &mut String, plain: &mut String) {
    html.push('<');
    html.push_str(tag);
    html.push('>');
    write_nodes(inner, html, plain);
    html.push_str("</");
    html.push_str(tag);
    html.push('>');
}

/// Renders `text`. `mentions` count characters (Unicode scalar values) of
/// `text`; a range outside the text is ignored.
pub fn render(text: &str, mentions: &[Mention]) -> Rendered {
    let all: Vec<char> = text.trim_end_matches(['\n', '\r', ' ']).chars().collect();
    let mut mention = vec![false; all.len().min(MAX_MARKDOWN_CHARS)];
    for m in mentions {
        let end = m.start.saturating_add(m.len).min(mention.len());
        if m.len > 0 && m.start < end {
            mention[m.start..end].fill(true);
        }
    }
    let parsed = all.len().min(MAX_MARKDOWN_CHARS);
    let parser = Parser {
        chars: &all[..parsed],
        mention: &mention,
    };
    let mut html = String::new();
    let mut plain = String::new();
    let list = blocks(&parser);
    let mut first = true;
    for block in &list {
        match block {
            Block::Line(nodes) => {
                if !first {
                    html.push_str("<br>");
                    plain.push('\n');
                }
                write_nodes(nodes, &mut html, &mut plain);
            }
            Block::Quote(lines) => {
                if !first {
                    plain.push('\n');
                }
                html.push_str("<blockquote>");
                for (k, nodes) in lines.iter().enumerate() {
                    if k > 0 {
                        html.push_str("<br>");
                        plain.push('\n');
                    }
                    write_nodes(nodes, &mut html, &mut plain);
                }
                html.push_str("</blockquote>");
            }
            Block::Fence(body) => {
                if !first {
                    plain.push('\n');
                }
                html.push_str("<pre>");
                escape(body, &mut html);
                html.push_str("</pre>");
                plain_of(body, &mut plain);
            }
        }
        first = false;
    }
    // What was not parsed is plain text, line breaks kept.
    if all.len() > parsed {
        let rest: String = all[parsed..].iter().collect();
        for (k, line) in rest.split('\n').enumerate() {
            if k > 0 {
                html.push_str("<br>");
                plain.push('\n');
            }
            escape(line, &mut html);
            plain_of(line, &mut plain);
        }
    }
    Rendered { html, plain }
}

/// The text with its markup taken away; the same as `render(..).plain`.
pub fn strip(text: &str) -> String {
    render(text, &[]).plain
}

/// `Err` names the first thing in `html` that the contract does not allow.
#[allow(dead_code)] // used by the tests and the fuzz target
pub fn check_tags(html: &str) -> Result<(), String> {
    const ALLOWED: [&str; 8] = ["b", "i", "s", "tt", "pre", "blockquote", "br", "a"];
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        let after = &rest[at + 1..];
        let end = after.find('>').ok_or("an open tag")?;
        let tag = &after[..end];
        let name = tag.trim_start_matches('/');
        let (name, attrs) = name.split_once(' ').unwrap_or((name, ""));
        if !ALLOWED.contains(&name) {
            return Err(format!("tag {name}"));
        }
        if name == "a" && !tag.starts_with('/') {
            let href = attrs
                .strip_prefix("href=\"")
                .and_then(|h| h.strip_suffix('"'))
                .ok_or("a without a plain href")?;
            if href.contains('"') || href.contains('<') || href.contains('>') {
                return Err("an href with markup".into());
            }
            let unescaped = href.replace("&amp;", "&");
            if safe_url(&unescaped).is_none() {
                return Err(format!("href {href}"));
            }
        } else if !attrs.is_empty() {
            return Err(format!("attributes on {name}"));
        }
        rest = &after[end + 1..];
    }
    if rest.contains('>') {
        return Err("a stray >".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::AccountId;

    fn html(s: &str) -> String {
        render(s, &[]).html
    }

    #[test]
    fn plain_text_is_escaped() {
        assert_eq!(
            html("a < b && c > \"d\""),
            "a &lt; b &amp;&amp; c &gt; &quot;d&quot;"
        );
        assert_eq!(
            html("<script>alert(1)</script>"),
            "&lt;script&gt;alert(1)&lt;/script&gt;"
        );
        assert_eq!(
            html("<b>x</b> <img src=x onerror=y>"),
            "&lt;b&gt;x&lt;/b&gt; &lt;img src=x onerror=y&gt;"
        );
    }

    #[test]
    fn the_basic_marks_work() {
        assert_eq!(
            html("**bold** and *it* and _it_ and ~~gone~~"),
            "<b>bold</b> and <i>it</i> and <i>it</i> and <s>gone</s>"
        );
        assert_eq!(html("use `a < b` here"), "use <tt>a &lt; b</tt> here");
        assert_eq!(
            html("**bold *and italic***"),
            "<b>bold <i>and italic</i></b>"
        );
    }

    #[test]
    fn a_mark_that_does_not_close_stays_text() {
        assert_eq!(html("2 * 3 = 6 and 4 * 5"), "2 * 3 = 6 and 4 * 5");
        assert_eq!(html("**open"), "**open");
        assert_eq!(html("snake_case_name stays"), "snake_case_name stays");
        assert_eq!(html("a ` b"), "a ` b");
        assert_eq!(html("** **"), "** **");
    }

    #[test]
    fn a_backslash_escapes_a_mark() {
        assert_eq!(html(r"\*not bold\*"), "*not bold*");
        assert_eq!(html(r"path\to"), r"path\to");
    }

    #[test]
    fn code_hides_the_marks_inside() {
        assert_eq!(html("`**x**`"), "<tt>**x**</tt>");
        assert_eq!(html("``a`b``"), "<tt>a`b</tt>");
        assert_eq!(html("```\n**x** <b>\n```"), "<pre>**x** &lt;b&gt;</pre>");
        assert_eq!(html("```\nunclosed"), "<pre>unclosed</pre>");
    }

    #[test]
    fn links_need_a_safe_address() {
        assert_eq!(
            html("[the page](https://example.invalid/a?b=1&c=2)"),
            "<a href=\"https://example.invalid/a?b=1&amp;c=2\">the page</a>"
        );
        for bad in [
            "[x](javascript:alert(1))",
            "[x](file:///etc/passwd)",
            "[x](https://user@example.invalid/)",
            "[x](https://exa mple.invalid/)",
            "[x](data:text/html,x)",
            "[x](//example.invalid)",
            "[x](https:///nohost)",
        ] {
            assert!(!html(bad).contains(">x</a>"), "{bad}");
        }
        assert_eq!(
            html("see https://example.invalid/x."),
            "see <a href=\"https://example.invalid/x\">https://example.invalid/x</a>."
        );
        assert_eq!(
            html("(https://example.invalid/a_(b))"),
            "(<a href=\"https://example.invalid/a_(b)\">https://example.invalid/a_(b)</a>)"
        );
        assert_eq!(html("xhttps://example.invalid"), "xhttps://example.invalid");
    }

    #[test]
    fn a_link_label_is_never_a_link() {
        let h = html("[https://a.invalid/](https://b.invalid/)");
        assert_eq!(h.matches("<a ").count(), 1);
        assert!(h.contains("href=\"https://b.invalid/\""));
    }

    #[test]
    fn plain_text_says_where_a_link_goes() {
        assert_eq!(
            render("[docs](https://example.invalid/d)", &[]).plain,
            "docs (https://example.invalid/d)"
        );
        assert_eq!(
            render("https://example.invalid/d", &[]).plain,
            "https://example.invalid/d"
        );
        assert_eq!(strip("**a** `b` ~~c~~"), "a b c");
    }

    #[test]
    fn quotes_lists_and_lines() {
        assert_eq!(
            html("> one\n> two\nthree"),
            "<blockquote>one<br>two</blockquote><br>three"
        );
        assert_eq!(html("- a\n- b"), "\u{2022} a<br>\u{2022} b");
        assert_eq!(html("a\n\nb"), "a<br><br>b");
        assert_eq!(html("a\r\nb"), "a<br>b");
    }

    #[test]
    fn mentions_are_shown_in_bold_by_character_position() {
        // "Hi @Zoë, ok" with a 2-byte character before the end of the name.
        let m = [Mention {
            start: 3,
            len: 4,
            account_or_user_id: AccountId("u".into()),
        }];
        assert_eq!(render("Hi @Zoë, ok", &m).html, "Hi <b>@Zoë</b>, ok");
        // Markup characters inside a mention are not marks.
        let m = [Mention {
            start: 0,
            len: 5,
            account_or_user_id: AccountId("u".into()),
        }];
        assert_eq!(render("@a*b* c*", &m).html, "<b>@a*b*</b> c*");
        // Ranges outside the text are ignored, never a panic.
        let m = [
            Mention {
                start: 99,
                len: 4,
                account_or_user_id: AccountId("u".into()),
            },
            Mention {
                start: 2,
                len: usize::MAX,
                account_or_user_id: AccountId("u".into()),
            },
        ];
        let _ = render("abc", &m);
    }

    #[test]
    fn control_and_direction_characters_are_dropped() {
        assert_eq!(html("a\u{202E}b\u{0}c\u{1b}d"), "abcd");
        assert!(!render("a\u{202E}b", &[]).plain.contains('\u{202E}'));
    }

    #[test]
    fn long_and_deep_input_stays_bounded() {
        let deep = "*".repeat(5000);
        let _ = html(&deep);
        let nest = "**a *b ".repeat(2000);
        let _ = html(&nest);
        let long = "x".repeat(MAX_MARKDOWN_CHARS + 500) + "\n**late**";
        let h = html(&long);
        // The rest after the limit is plain text.
        assert!(h.ends_with("**late**") && h.contains("<br>"));
        let brackets = "[a](".repeat(3000);
        let _ = html(&brackets);
        let ticks = "`a".repeat(4000);
        let _ = html(&ticks);
        let tildes = "~~a ".repeat(2500);
        let _ = html(&tildes);
    }

    #[test]
    fn the_output_has_only_the_allowed_tags() {
        let samples = [
            "<a href=\"x\">y</a> **b** [l](https://example.invalid/?a=\"b\")",
            "> <script>\n```\n</pre><b>\n```\n- <i>",
            "[x](https://example.invalid/a&b) &lt; &amp; & <",
            "https://example.invalid/<script>",
            "**<b>**",
            "` <tt> `",
        ];
        for s in samples {
            let h = html(s);
            assert_eq!(check_tags(&h), Ok(()), "{s:?} gave {h:?}");
        }
        // The checker itself refuses what it should.
        for bad in [
            "<script>",
            "<b onclick=x>",
            "<a href=\"javascript:x\">",
            "<img>",
            "a > b",
        ] {
            assert!(check_tags(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_small_deterministic_fuzz_keeps_the_contract() {
        let alphabet: Vec<char> = "ab *_~`[]()<>\"'&\\\n>-httpsx:/.@\u{202E}é"
            .chars()
            .collect();
        let mut seed = 7u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap_or(0)
        };
        for _ in 0..3000 {
            let len = next() % 60;
            let s: String = (0..len)
                .map(|_| alphabet[next() % alphabet.len()])
                .collect();
            let r = render(&s, &[]);
            assert_eq!(check_tags(&r.html), Ok(()), "{s:?} gave {:?}", r.html);
        }
    }
}
