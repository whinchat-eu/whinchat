//! HTML to and from a [`Document`].
//!
//! Reading ([`Document::from_html`]) is the allowlist sanitizer for incoming rich text of
//! every service that sends HTML (Matrix `formatted_body`, Teams message bodies): it
//! tokenizes the text (tags, attributes and entities as a browser reads them, as far as
//! this subset needs), builds the document from the few elements it knows and drops
//! everything else. Elements it does not know keep their text; script, style and the like
//! lose their content. Links keep only `http`, `https` and `mailto` addresses, colours
//! become the nearest colour of the palette or none, no attribute survives that this
//! module does not read, and what is written again by [`Document::to_html`] is escaped
//! from the model, so no markup of the input can reach the output. Input beyond
//! [`MAX_HTML_BYTES`] is cut, nesting beyond a fixed depth is flattened, so the work is
//! linear in the size of the input.

use super::parse::{is_bidi, safe_link};
use super::{Block, Color, Document, Inline};

/// The most bytes of HTML read; the rest is ignored.
pub const MAX_HTML_BYTES: usize = 256 * 1024;
/// How many elements may be open at once; deeper ones are read as text.
const MAX_ELEMS: usize = 200;
/// How many inline marks may be open at once (bold in italic in a link, ...).
const MAX_MARKS: usize = 8;
/// The most blocks of one document.
const MAX_BLOCKS: usize = 20_000;
/// The most attributes of a tag that are kept.
const MAX_ATTRS: usize = 16;
/// The longest attribute value kept, in bytes.
const MAX_ATTR_BYTES: usize = 4096;
/// The addresses of all links of one text together.
const MAX_LINK_BYTES: usize = 64 * 1024;
/// How often an open mark is opened again on the next line; a line break inside a long
/// element would otherwise write its marks once per line.
const MAX_REOPEN: usize = 2048;

/// The HTML dialect written by [`Document::to_html`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    /// `org.matrix.custom.html`: `strong`, `em`, `del`, `span data-mx-color`.
    Matrix,
    /// Teams chat: `b`, `i`, `s`, `span style="color:"`, one `p` for a run of lines.
    Teams,
}

fn esc(out: &mut String, t: &str, dialect: Dialect) {
    for c in t.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\t' | '\n' => out.push(' '),
            c if c.is_control() || is_bidi(c) => {}
            // Teams: the private-use characters are the placeholders of mentions.
            '\u{e000}'..='\u{e001}' if dialect == Dialect::Teams => {}
            c => out.push(c),
        }
    }
}

struct Html<'a> {
    out: String,
    dialect: Dialect,
    mention: &'a mut dyn FnMut(&str, &str, &mut String),
}

impl Html<'_> {
    fn tag(&mut self, name: &str, inner: impl FnOnce(&mut Self)) {
        self.out.push('<');
        self.out.push_str(name);
        self.out.push('>');
        inner(self);
        self.out.push_str("</");
        self.out.push_str(name);
        self.out.push('>');
    }

    fn inline(&mut self, nodes: &[Inline]) {
        let teams = self.dialect == Dialect::Teams;
        for n in nodes {
            match n {
                Inline::Text(t) => esc(&mut self.out, t, self.dialect),
                Inline::Mention { text, id } => (self.mention)(text, id, &mut self.out),
                Inline::Bold(i) => self.tag(if teams { "b" } else { "strong" }, |h| h.inline(i)),
                Inline::Italic(i) => self.tag(if teams { "i" } else { "em" }, |h| h.inline(i)),
                Inline::Underline(i) => self.tag("u", |h| h.inline(i)),
                Inline::Strike(i) => self.tag(if teams { "s" } else { "del" }, |h| h.inline(i)),
                Inline::Code(t) => {
                    let d = self.dialect;
                    self.tag("code", |h| esc(&mut h.out, t, d));
                }
                Inline::Link { url, label } => {
                    self.out.push_str("<a href=\"");
                    esc(&mut self.out, url, self.dialect);
                    self.out.push_str("\">");
                    self.inline(label);
                    self.out.push_str("</a>");
                }
                Inline::Color { color, inner } => {
                    let hex = color.hex();
                    if teams {
                        self.out.push_str(&format!("<span style=\"color:{hex}\">"));
                    } else {
                        self.out
                            .push_str(&format!("<span data-mx-color=\"{hex}\">"));
                    }
                    self.inline(inner);
                    self.out.push_str("</span>");
                }
            }
        }
    }

    fn lines(&mut self, rows: &[&Vec<Inline>]) {
        for (k, r) in rows.iter().enumerate() {
            if k > 0 {
                self.out.push_str("<br>");
            }
            self.inline(r);
        }
    }
}

impl Document {
    /// The document as HTML of `dialect`. A mention is written by `mention` (text, id,
    /// output): the dialects differ in how they name a person. Every character of the
    /// text is escaped.
    pub fn to_html(
        &self,
        dialect: Dialect,
        mention: &mut dyn FnMut(&str, &str, &mut String),
    ) -> String {
        let mut h = Html {
            out: String::new(),
            dialect,
            mention,
        };
        let mut run: Vec<&Vec<Inline>> = Vec::new();
        let flush = |h: &mut Html<'_>, run: &mut Vec<&Vec<Inline>>| {
            if run.is_empty() {
                return;
            }
            if dialect == Dialect::Teams {
                h.out.push_str("<p>");
                h.lines(run);
                h.out.push_str("</p>");
            } else {
                h.lines(run);
            }
            run.clear();
        };
        for b in &self.blocks {
            if let Block::Line(i) = b {
                run.push(i);
                continue;
            }
            flush(&mut h, &mut run);
            match b {
                Block::Line(_) => {}
                Block::Heading { level, text } => {
                    let name = format!("h{}", (*level).clamp(1, 3));
                    h.tag(&name, |h| h.inline(text));
                }
                Block::Quote(rows) => {
                    let rows: Vec<&Vec<Inline>> = rows.iter().collect();
                    h.tag("blockquote", |h| h.lines(&rows));
                }
                Block::Code(t) => h.tag("pre", |h| {
                    h.tag("code", |h| esc_pre(&mut h.out, t, dialect));
                }),
                Block::List {
                    ordered,
                    start,
                    items,
                } => {
                    if *ordered {
                        if *start == 1 {
                            h.out.push_str("<ol>");
                        } else {
                            h.out.push_str(&format!("<ol start=\"{start}\">"));
                        }
                    } else {
                        h.out.push_str("<ul>");
                    }
                    for it in items {
                        h.tag("li", |h| h.inline(it));
                    }
                    h.out.push_str(if *ordered { "</ol>" } else { "</ul>" });
                }
            }
        }
        flush(&mut h, &mut run);
        h.out
    }
}

/// Code block text: the line breaks stay.
fn esc_pre(out: &mut String, t: &str, dialect: Dialect) {
    for (k, line) in t.split('\n').enumerate() {
        if k > 0 {
            out.push('\n');
        }
        esc(out, line, dialect);
    }
}

// ---- reading ----

enum Tok<'a> {
    Text(&'a str),
    Open {
        name: String,
        attrs: Vec<(String, String)>,
    },
    Close(String),
}

struct Tokens<'a> {
    s: &'a str,
    i: usize,
}

impl Tokens<'_> {
    fn skip_to(&mut self, pat: &str, from: usize) {
        self.i = self.s[from..]
            .find(pat)
            .map_or(self.s.len(), |k| from + k + pat.len());
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Tok<'a>;

    fn next(&mut self) -> Option<Tok<'a>> {
        let b = self.s.as_bytes();
        loop {
            if self.i >= b.len() {
                return None;
            }
            if b[self.i] != b'<' {
                let end = self.s[self.i..].find('<').map_or(b.len(), |k| self.i + k);
                let t = &self.s[self.i..end];
                self.i = end;
                return Some(Tok::Text(t));
            }
            let at = self.i;
            match b.get(at + 1) {
                Some(b'!') if self.s[at..].starts_with("<!--") => {
                    self.skip_to("-->", at + 4);
                }
                Some(b'!' | b'?') => self.skip_to(">", at),
                Some(b'/') => {
                    let name_end = self.s[at + 2..]
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == ':'))
                        .map_or(b.len(), |k| at + 2 + k);
                    let name = self.s[at + 2..name_end].to_ascii_lowercase();
                    self.skip_to(">", name_end);
                    if !name.is_empty() {
                        return Some(Tok::Close(name));
                    }
                }
                Some(c) if c.is_ascii_alphabetic() => {
                    let name_end = self.s[at + 1..]
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == ':'))
                        .map_or(b.len(), |k| at + 1 + k);
                    let name = self.s[at + 1..name_end].to_ascii_lowercase();
                    let mut attrs = Vec::new();
                    let mut p = name_end;
                    loop {
                        while p < b.len() && (b[p].is_ascii_whitespace() || b[p] == b'/') {
                            p += 1;
                        }
                        if p >= b.len() {
                            break;
                        }
                        if b[p] == b'>' {
                            p += 1;
                            break;
                        }
                        let n_end = self.s[p..]
                            .find(|c: char| c.is_ascii_whitespace() || matches!(c, '=' | '>' | '/'))
                            .map_or(b.len(), |k| p + k);
                        let n_end =
                            n_end.max(p + self.s[p..].chars().next().map_or(1, char::len_utf8));
                        let key = self.s[p..n_end].to_ascii_lowercase();
                        p = n_end;
                        while p < b.len() && b[p].is_ascii_whitespace() {
                            p += 1;
                        }
                        let mut value = String::new();
                        if b.get(p) == Some(&b'=') {
                            p += 1;
                            while p < b.len() && b[p].is_ascii_whitespace() {
                                p += 1;
                            }
                            let (from, to);
                            if matches!(b.get(p), Some(b'"' | b'\'')) {
                                let q = b[p] as char;
                                from = p + 1;
                                to = self.s[from..].find(q).map_or(b.len(), |k| from + k);
                                p = (to + 1).min(b.len());
                            } else {
                                from = p;
                                to = self.s[from..]
                                    .find(|c: char| c.is_ascii_whitespace() || c == '>')
                                    .map_or(b.len(), |k| from + k);
                                p = to;
                            }
                            if to - from <= MAX_ATTR_BYTES {
                                value = decode(&self.s[from..to]);
                            }
                        }
                        if attrs.len() < MAX_ATTRS {
                            attrs.push((key, value));
                        }
                    }
                    self.i = p;
                    return Some(Tok::Open { name, attrs });
                }
                _ => {
                    // A `<` that opens nothing is text.
                    self.i = at + 1;
                    return Some(Tok::Text("<"));
                }
            }
        }
    }
}

/// Entities of text and attribute values: the named ones HTML mail uses and numeric ones.
fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest
            .char_indices()
            .take(12)
            .find(|(_, c)| *c == ';')
            .map(|(k, _)| k);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                _ => {
                    let num = name.strip_prefix('#')?;
                    let code = match num.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16).ok()?,
                        None => num.parse().ok()?,
                    };
                    char::from_u32(code).filter(|c| !c.is_control())?
                }
            };
            Some((c, e + 1))
        });
        if let Some((c, len)) = decoded {
            out.push(c);
            rest = &rest[len..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

#[derive(Clone)]
enum MarkKind {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    Link(String),
    Color(Color),
    /// A mark that is not written again (see `MAX_REOPEN`): its text stays, unformatted.
    Inert,
}

struct Mark {
    kind: MarkKind,
    children: Vec<Inline>,
}

enum Ctx {
    Quote(Vec<Vec<Inline>>),
    List {
        ordered: bool,
        start: u32,
        items: Vec<Vec<Inline>>,
    },
}

#[derive(PartialEq)]
enum Role {
    Plain,
    Mark,
    Quote,
    List,
    Heading(u8),
}

struct Elem {
    name: String,
    role: Role,
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    ctx: Vec<Ctx>,
    marks: Vec<Mark>,
    cur: Vec<Inline>,
    elems: Vec<Elem>,
    pre: Option<String>,
    skip: Option<(String, usize)>,
    overflow: usize,
    link_bytes: usize,
    reopened: usize,
}

const DROP: [&str; 14] = [
    "script", "style", "title", "head", "template", "noscript", "iframe", "object", "applet",
    "svg", "math", "textarea", "select", "mx-reply",
];
const VOID: [&str; 12] = [
    "area", "base", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "wbr",
];
const BLOCK: [&str; 17] = [
    "p", "div", "section", "article", "header", "footer", "table", "tr", "thead", "tbody", "tfoot",
    "details", "summary", "dl", "dt", "dd", "figure",
];

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn css_color(attrs: &[(String, String)]) -> Option<Color> {
    if let Some(c) = attr(attrs, "data-mx-color").and_then(Color::from_css) {
        return Some(c);
    }
    if let Some(style) = attr(attrs, "style") {
        for decl in style.split(';') {
            if let Some((k, v)) = decl.split_once(':')
                && k.trim().eq_ignore_ascii_case("color")
            {
                return Color::from_css(v.trim_end_matches("!important"));
            }
        }
    }
    attr(attrs, "color").and_then(Color::from_css)
}

fn plain_text(nodes: &[Inline], out: &mut String) {
    for n in nodes {
        match n {
            Inline::Text(t) | Inline::Code(t) => out.push_str(t),
            Inline::Mention { text, .. } => out.push_str(text),
            Inline::Bold(i) | Inline::Italic(i) | Inline::Underline(i) | Inline::Strike(i) => {
                plain_text(i, out);
            }
            Inline::Link { label, .. } => plain_text(label, out),
            Inline::Color { inner, .. } => plain_text(inner, out),
        }
    }
}

fn trim_line(line: &mut Vec<Inline>) {
    if let Some(Inline::Text(t)) = line.first_mut() {
        *t = t.trim_start().to_string();
    }
    if let Some(Inline::Text(t)) = line.last_mut() {
        *t = t.trim_end().to_string();
    }
    line.retain(|n| !matches!(n, Inline::Text(t) if t.is_empty()));
}

fn rows_of(b: Block) -> Vec<Vec<Inline>> {
    match b {
        Block::Line(l) => vec![l],
        Block::Heading { text, .. } => vec![vec![Inline::Bold(text)]],
        Block::Quote(rows) => rows,
        Block::Code(t) => t
            .split('\n')
            .map(|l| vec![Inline::Text(l.to_string())])
            .collect(),
        Block::List {
            ordered,
            start,
            items,
        } => items
            .into_iter()
            .enumerate()
            .map(|(k, mut it)| {
                let p = if ordered {
                    format!("{}. ", start.saturating_add(k as u32))
                } else {
                    "- ".to_string()
                };
                it.insert(0, Inline::Text(p));
                it
            })
            .collect(),
    }
}

impl Builder {
    fn target(&mut self) -> &mut Vec<Inline> {
        match self.marks.last_mut() {
            Some(m) => &mut m.children,
            None => &mut self.cur,
        }
    }

    fn push_text(&mut self, t: &str) {
        if t.is_empty() {
            return;
        }
        let at_start = self.marks.iter().all(|m| m.children.is_empty()) && self.cur.is_empty();
        let in_code = self.marks.iter().any(|m| matches!(m.kind, MarkKind::Code));
        let mut s = String::with_capacity(t.len());
        let mut space = false;
        for c in t.chars() {
            if c.is_whitespace() && !in_code || c == '\n' || c == '\t' {
                space = true;
            } else if c.is_control() || is_bidi(c) {
            } else {
                if space {
                    s.push(' ');
                    space = false;
                }
                s.push(c);
            }
        }
        if space {
            s.push(' ');
        }
        let t = self.target();
        let after_space = matches!(t.last(), Some(Inline::Text(l)) if l.ends_with(' '));
        let s = if (at_start || after_space) && s.starts_with(' ') {
            s[1..].to_string()
        } else {
            s
        };
        if s.is_empty() {
            return;
        }
        match self.target().last_mut() {
            Some(Inline::Text(l)) => l.push_str(&s),
            _ => self.target().push(Inline::Text(s)),
        }
    }

    fn close_mark(&mut self) {
        let Some(m) = self.marks.pop() else { return };
        if m.children.is_empty() {
            return;
        }
        let c = m.children;
        let node = match m.kind {
            MarkKind::Bold => Inline::Bold(c),
            MarkKind::Italic => Inline::Italic(c),
            MarkKind::Underline => Inline::Underline(c),
            MarkKind::Strike => Inline::Strike(c),
            MarkKind::Color(color) => Inline::Color { color, inner: c },
            MarkKind::Link(url) => Inline::Link { url, label: c },
            MarkKind::Inert => {
                self.target().extend(c);
                return;
            }
            MarkKind::Code => {
                let mut t = String::new();
                plain_text(&c, &mut t);
                Inline::Code(t)
            }
        };
        self.target().push(node);
    }

    /// The line collected so far; the open marks stay open for the next one.
    fn take_line(&mut self) -> Vec<Inline> {
        let kinds: Vec<MarkKind> = self.marks.iter().map(|m| m.kind.clone()).collect();
        while !self.marks.is_empty() {
            self.close_mark();
        }
        let mut line = std::mem::take(&mut self.cur);
        trim_line(&mut line);
        for kind in kinds {
            // A link stays on its first line, so its address is not copied per line.
            let kind = if matches!(kind, MarkKind::Link(_) | MarkKind::Inert)
                || self.reopened >= MAX_REOPEN
            {
                MarkKind::Inert
            } else {
                self.reopened += 1;
                kind
            };
            self.marks.push(Mark {
                kind,
                children: Vec::new(),
            });
        }
        line
    }

    fn emit_line(&mut self, line: Vec<Inline>) {
        match self.ctx.last_mut() {
            Some(Ctx::Quote(rows)) => rows.push(line),
            Some(Ctx::List { items, .. }) => items.push(line),
            None if self.blocks.len() < MAX_BLOCKS => self.blocks.push(Block::Line(line)),
            None => {}
        }
    }

    fn emit_block(&mut self, b: Block) {
        match self.ctx.last_mut() {
            Some(Ctx::Quote(rows)) => rows.extend(rows_of(b)),
            Some(Ctx::List { items, .. }) => items.extend(rows_of(b)),
            None if self.blocks.len() < MAX_BLOCKS => self.blocks.push(b),
            None => {}
        }
    }

    /// The end of a block-level element: a pending line is a line, an empty one is nothing.
    fn end_line(&mut self) {
        let line = self.take_line();
        if !line.is_empty() {
            self.emit_line(line);
        }
    }

    fn pop_ctx(&mut self) {
        self.end_line();
        match self.ctx.pop() {
            Some(Ctx::Quote(rows)) if !rows.is_empty() => self.emit_block(Block::Quote(rows)),
            Some(Ctx::List {
                ordered,
                start,
                items,
            }) if !items.is_empty() => match self.ctx.last_mut() {
                // A list inside a list is more items of it.
                Some(Ctx::List { items: outer, .. }) => outer.extend(items),
                _ => self.emit_block(Block::List {
                    ordered,
                    start,
                    items,
                }),
            },
            _ => {}
        }
    }

    fn close_elem(&mut self, e: Elem) {
        match e.role {
            Role::Plain => {
                if BLOCK.contains(&e.name.as_str()) || e.name == "li" {
                    self.end_line();
                }
            }
            Role::Mark => self.close_mark(),
            Role::Quote | Role::List => self.pop_ctx(),
            Role::Heading(level) => {
                let text = self.take_line();
                if !text.is_empty() {
                    self.emit_block(Block::Heading { level, text });
                }
            }
        }
    }

    fn open(&mut self, name: String, attrs: &[(String, String)]) {
        if self.skip.is_some() {
            if let Some((n, depth)) = self.skip.as_mut()
                && *n == name
                && !VOID.contains(&name.as_str())
            {
                *depth += 1;
            }
            return;
        }
        if self.pre.is_some() {
            if name == "br"
                && let Some(p) = self.pre.as_mut()
            {
                p.push('\n');
            }
            return;
        }
        if DROP.contains(&name.as_str()) {
            self.skip = Some((name, 1));
            return;
        }
        match name.as_str() {
            "br" => {
                // A line break inside a heading is a space.
                if self
                    .elems
                    .iter()
                    .any(|e| matches!(e.role, Role::Heading(_)))
                {
                    self.push_text(" ");
                } else {
                    let line = self.take_line();
                    self.emit_line(line);
                }
                return;
            }
            "hr" => {
                self.end_line();
                return;
            }
            "img" => {
                if let Some(alt) = attr(attrs, "alt") {
                    let t: String = alt.chars().take(200).collect();
                    self.push_text(&t);
                }
                return;
            }
            n if VOID.contains(&n) => return,
            _ => {}
        }
        if self.elems.len() >= MAX_ELEMS {
            self.overflow += 1;
            return;
        }
        let mark = |this: &mut Self, kind: MarkKind| {
            if this.marks.len() >= MAX_MARKS {
                return Role::Plain;
            }
            this.marks.push(Mark {
                kind,
                children: Vec::new(),
            });
            Role::Mark
        };
        let role = match name.as_str() {
            "b" | "strong" => mark(self, MarkKind::Bold),
            "i" | "em" | "cite" | "dfn" | "var" => mark(self, MarkKind::Italic),
            "u" | "ins" => mark(self, MarkKind::Underline),
            "s" | "strike" | "del" => mark(self, MarkKind::Strike),
            "code" | "tt" | "kbd" | "samp" => {
                if self.marks.iter().any(|m| matches!(m.kind, MarkKind::Code)) {
                    Role::Plain
                } else {
                    mark(self, MarkKind::Code)
                }
            }
            "a" => {
                let in_link = self
                    .marks
                    .iter()
                    .any(|m| matches!(m.kind, MarkKind::Link(_)));
                match attr(attrs, "href").map(str::trim).and_then(safe_link) {
                    Some(url) if !in_link && self.link_bytes + url.len() <= MAX_LINK_BYTES => {
                        self.link_bytes += url.len();
                        mark(self, MarkKind::Link(url))
                    }
                    _ => Role::Plain,
                }
            }
            "span" | "font" => match css_color(attrs) {
                Some(c) => mark(self, MarkKind::Color(c)),
                None => Role::Plain,
            },
            "blockquote" => {
                self.end_line();
                self.ctx.push(Ctx::Quote(Vec::new()));
                Role::Quote
            }
            "ul" | "ol" => {
                self.end_line();
                let start = attr(attrs, "start")
                    .and_then(|s| s.trim().parse::<u32>().ok())
                    .filter(|n| *n < 1_000_000_000)
                    .unwrap_or(1);
                self.ctx.push(Ctx::List {
                    ordered: name == "ol",
                    start,
                    items: Vec::new(),
                });
                Role::List
            }
            "li" => {
                self.end_line();
                Role::Plain
            }
            "pre" => {
                self.end_line();
                self.pre = Some(String::new());
                // Closed by its own end tag; no element is kept for it.
                return;
            }
            n if n.len() == 2 && n.starts_with('h') && n.as_bytes()[1].is_ascii_digit() => {
                let level = n.as_bytes()[1] - b'0';
                if (1..=6).contains(&level) {
                    self.end_line();
                    Role::Heading(level.min(3))
                } else {
                    Role::Plain
                }
            }
            n if BLOCK.contains(&n) => {
                self.end_line();
                Role::Plain
            }
            _ => Role::Plain,
        };
        self.elems.push(Elem { name, role });
    }

    fn close(&mut self, name: &str) {
        if let Some((n, depth)) = self.skip.as_mut() {
            if n == name {
                *depth -= 1;
                if *depth == 0 {
                    self.skip = None;
                }
            }
            return;
        }
        if self.pre.is_some() {
            if name == "pre"
                && let Some(mut t) = self.pre.take()
            {
                if t.ends_with('\n') {
                    t.pop();
                }
                self.emit_block(Block::Code(t));
            }
            return;
        }
        if self.overflow > 0 && !self.elems.iter().any(|e| e.name == name) {
            self.overflow -= 1;
            return;
        }
        let Some(at) = self.elems.iter().rposition(|e| e.name == name) else {
            return;
        };
        while self.elems.len() > at {
            if let Some(e) = self.elems.pop() {
                self.close_elem(e);
            }
        }
    }

    fn text(&mut self, t: &str) {
        if self.skip.is_some() {
            return;
        }
        let t = decode(t);
        if let Some(p) = self.pre.as_mut() {
            p.extend(
                t.chars()
                    .filter(|c| !c.is_control() || *c == '\n' || *c == '\t'),
            );
            return;
        }
        self.push_text(&t);
    }
}

impl Document {
    /// The document an HTML text (of a service, from outside) shows, as far as this module
    /// knows its elements. See the module text for what is kept and what is dropped.
    pub fn from_html(html: &str) -> Document {
        let mut end = html.len().min(MAX_HTML_BYTES);
        while !html.is_char_boundary(end) {
            end -= 1;
        }
        let mut b = Builder::default();
        for tok in (Tokens {
            s: &html[..end],
            i: 0,
        }) {
            match tok {
                Tok::Text(t) => b.text(t),
                Tok::Open { name, attrs } => b.open(name, &attrs),
                Tok::Close(name) => b.close(&name),
            }
        }
        if let Some(t) = b.pre.take() {
            b.emit_block(Block::Code(t));
        }
        while let Some(e) = b.elems.pop() {
            b.close_elem(e);
        }
        b.end_line();
        while !b.ctx.is_empty() {
            b.pop_ctx();
        }
        // Blank lines at the end are no content.
        while matches!(b.blocks.last(), Some(Block::Line(l)) if l.is_empty()) {
            b.blocks.pop();
        }
        Document { blocks: b.blocks }
    }
}
