// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The one sanitizer for HTML from outside the app that the UI toolkit's rich text shows
//! (security review H-04, C-03): calendar and event bodies, event
//! descriptions and email templates, a meeting's details, status notes,
//! Copilot's rewrite of a draft, and the HTML in app and connector cards.
//!
//! The UI toolkit's rich text has no script, but it loads every `<img src>`, a table's
//! `background` and a style's `background-image: url(…)` through the
//! engine's network access as soon as the text is shown, `file://` ones
//! included. So the HTML is parsed with html5ever's tokenizer (the HTML
//! standard's, so a comment inside a tag name, an entity in a scheme or an
//! unquoted attribute reads as a browser reads it) and written out again
//! from an allowlist: the tags Teams draws in these places, a few
//! attributes each checked by value, links only to web, mail and phone
//! addresses (as the app's link gate opens), pictures only as raster `data:`
//! images, styles only for colour, type, alignment, spacing and borders,
//! with no `url()`. Everything written is escaped, and tags come out
//! balanced, nested no deeper than [`MAX_DEPTH`].
//!
//! Chat messages have their own sanitizer (`api::messages::sanitize_html`),
//! which also rebuilds Teams' mentions, emoji, code blocks and pictures;
//! it writes only its own tags in the same way.

use std::cell::RefCell;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};

/// How deep tags may nest in the output; deeper ones are left out (their
/// text stays).
pub const MAX_DEPTH: usize = 64;
/// How deep tables may nest.
pub const MAX_TABLE_DEPTH: usize = 8;
/// How many grid slots the table cells of one text may take together
/// (`colspan` times `rowspan` for each cell); further cells are left out
/// (their text stays).
const MAX_TABLE_CELLS: usize = 10_000;
/// The longest `data:` picture kept (bytes of its address).
const MAX_DATA_IMAGE: usize = 8 * 1024 * 1024;

/// Which tags and attributes a field keeps.
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    tags: &'static [&'static str],
    /// Keep style, class and the other formatting attributes (else only a
    /// link's address).
    formatting: bool,
    /// Keep `data:` pictures (else a picture is its alt text).
    pictures: bool,
}

impl Policy {
    /// The tags it keeps.
    pub fn tags(&self) -> &'static [&'static str] {
        self.tags
    }
}

/// Rich bodies: event and meeting details, email templates, notes,
/// Copilot's text.
pub const RICH: Policy = Policy {
    tags: &[
        "a",
        "abbr",
        "b",
        "big",
        "blockquote",
        "br",
        "caption",
        "center",
        "cite",
        "code",
        "col",
        "colgroup",
        "dd",
        "del",
        "dfn",
        "div",
        "dl",
        "dt",
        "em",
        "font",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "hr",
        "i",
        "img",
        "ins",
        "kbd",
        "li",
        "ol",
        "p",
        "pre",
        "q",
        "s",
        "samp",
        "small",
        "span",
        "strike",
        "strong",
        "sub",
        "sup",
        "table",
        "tbody",
        "td",
        "tfoot",
        "th",
        "thead",
        "tr",
        "tt",
        "u",
        "ul",
        "var",
    ],
    formatting: true,
    pictures: true,
};

/// Card text (app link cards, connector cards): what Teams' card renderer
/// keeps of a card's HTML: paragraphs, emphasis, lists and links.
pub const CARD: Policy = Policy {
    tags: &[
        "a", "b", "br", "em", "i", "li", "ol", "p", "s", "strike", "strong", "u", "ul",
    ],
    formatting: false,
    pictures: false,
};

/// Elements dropped with everything in them.
const DROP_CONTENT: [&str; 19] = [
    "script", "style", "title", "template", "noscript", "iframe", "frame", "frameset", "object",
    "applet", "svg", "math", "textarea", "select", "noembed", "noframes", "xmp", "audio", "video",
];

/// Elements with no end tag.
const VOID: [&str; 15] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr", "keygen",
];

/// `html` sanitized for rich text (the [`RICH`] policy).
pub fn sanitize(html: &str) -> String {
    sanitize_with(html, &RICH)
}

/// `html` sanitized for a card's text (the [`CARD`] policy).
pub fn sanitize_card(html: &str) -> String {
    sanitize_with(html, &CARD)
}

/// `html` sanitized by `policy`.
pub fn sanitize_with(html: &str, policy: &Policy) -> String {
    let sink = Sanitizer {
        policy: *policy,
        st: RefCell::new(State {
            out: String::with_capacity(html.len()),
            ..Default::default()
        }),
    };
    let sink = tokenize(sink, html);
    let mut st = sink.st.into_inner();
    while let Some(open) = st.open.pop() {
        close_tag(&mut st.out, open);
    }
    st.out
}

/// The text of `html` (the DOM's textContent, without script and style):
/// tags dropped, entities read, a no-break space as a space. Plain text:
/// what was typed as `&lt;b&gt;` comes back as `<b>`, so show it only as
/// plain text or escape it.
pub fn text(html: &str) -> String {
    text_content(html).replace('\u{a0}', " ")
}

/// As [`text`], keeping no-break spaces.
pub fn text_content(html: &str) -> String {
    let sink = TextSink(RefCell::new(TextState::default()));
    tokenize(sink, html).0.into_inner().out
}

/// Whether the app would open `href` from content (web, mail and phone links,
/// as the desktop's link gate allows).
pub fn link_ok(href: &str) -> bool {
    let u = href.trim();
    if u.is_empty() || u.chars().any(char::is_control) {
        return false;
    }
    let Some((scheme, rest)) = u.split_once(':') else {
        return false;
    };
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => rest.strip_prefix("//").is_some_and(|r| {
            let host = r.split(['/', '?', '#']).next().unwrap_or("");
            let host = host.rsplit('@').next().unwrap_or("");
            !host.is_empty() && !host.chars().any(char::is_whitespace)
        }),
        "mailto" | "tel" => !rest.trim().is_empty(),
        _ => false,
    }
}

fn tokenize<S: TokenSink<Handle = ()>>(sink: S, html: &str) -> S {
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(html));
    let tok = Tokenizer::new(sink, TokenizerOpts::default());
    let _ = tok.feed(&input);
    tok.end();
    tok.sink
}

/// The tokenizer state an element's content is read in (as a browser's
/// tree builder sets it), so `<style>…</style>` is one run of text.
fn raw_kind(name: &str) -> Option<RawKind> {
    match name {
        "script" => Some(RawKind::ScriptData),
        "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript" => Some(RawKind::Rawtext),
        "title" | "textarea" => Some(RawKind::Rcdata),
        _ => None,
    }
}

/// An element being skipped with its content, and how many of its name are
/// open inside it.
#[derive(Default)]
struct Skip {
    name: String,
    depth: usize,
}

impl Skip {
    /// Whether `tag` ends the skipped element (else it is inside it).
    fn step(&mut self, tag: &Tag) -> bool {
        if *tag.name != *self.name {
            return false;
        }
        match tag.kind {
            TagKind::StartTag if !tag.self_closing => self.depth += 1,
            TagKind::StartTag => {}
            TagKind::EndTag => self.depth -= 1,
        }
        self.depth == 0
    }
}

/// Start skipping when `tag` opens an element dropped with its content.
fn skip_for(tag: &Tag) -> Option<Skip> {
    (tag.kind == TagKind::StartTag && !tag.self_closing && DROP_CONTENT.contains(&&*tag.name)).then(
        || Skip {
            name: tag.name.to_string(),
            depth: 1,
        },
    )
}

fn sink_result(skip: &Option<Skip>, tag: &Tag) -> TokenSinkResult<()> {
    match (skip, tag.kind) {
        (Some(s), TagKind::StartTag) if s.depth == 1 && *s.name == *tag.name => {
            raw_kind(&tag.name).map_or(TokenSinkResult::Continue, TokenSinkResult::RawData)
        }
        _ => TokenSinkResult::Continue,
    }
}

#[derive(Default)]
struct TextState {
    out: String,
    skip: Option<Skip>,
}

struct TextSink(RefCell<TextState>);

impl TokenSink for TextSink {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut st = self.0.borrow_mut();
        match token {
            Token::TagToken(tag) => {
                if let Some(s) = st.skip.as_mut() {
                    if s.step(&tag) {
                        st.skip = None;
                    }
                    return TokenSinkResult::Continue;
                }
                st.skip = skip_for(&tag);
                return sink_result(&st.skip, &tag);
            }
            Token::CharacterTokens(t) if st.skip.is_none() => st.out.push_str(&t),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

#[derive(Default)]
struct State {
    out: String,
    /// The tags written and not yet closed.
    open: Vec<&'static str>,
    /// The grid slots the cells written so far take.
    cells: usize,
    skip: Option<Skip>,
}

struct Sanitizer {
    policy: Policy,
    st: RefCell<State>,
}

impl TokenSink for Sanitizer {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut st = self.st.borrow_mut();
        let st = &mut *st;
        match token {
            Token::TagToken(tag) => {
                if let Some(s) = st.skip.as_mut() {
                    if s.step(&tag) {
                        st.skip = None;
                    }
                    return TokenSinkResult::Continue;
                }
                st.skip = skip_for(&tag);
                if st.skip.is_some() {
                    return sink_result(&st.skip, &tag);
                }
                match tag.kind {
                    TagKind::StartTag => self.start(st, &tag),
                    TagKind::EndTag => end(st, &tag.name),
                }
            }
            Token::CharacterTokens(t) if st.skip.is_none() => escape_text(&mut st.out, &t),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

impl Sanitizer {
    fn start(&self, st: &mut State, tag: &Tag) {
        let attr = |n: &str| {
            tag.attrs
                .iter()
                .find(|a| *a.name.local == *n)
                .map(|a| a.value.to_string())
        };
        if &*tag.name == "img"
            && !(self.policy.pictures && attr("src").and_then(|s| data_image(&s)).is_some())
        {
            // A picture that would load from elsewhere: its alt text.
            if let Some(alt) = attr("alt") {
                escape_text(&mut st.out, &alt);
            }
            return;
        }
        let Some(name) = self.policy.tags.iter().copied().find(|t| *t == &*tag.name) else {
            return;
        };
        if st.open.len() >= MAX_DEPTH
            || (name == "table"
                && st.open.iter().filter(|t| **t == "table").count() >= MAX_TABLE_DEPTH)
        {
            return;
        }
        if matches!(name, "td" | "th") {
            let span = |n: &str| {
                attr(n)
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .filter(|n| (1..=1000).contains(n))
                    .unwrap_or(1)
            };
            let slots = span("colspan") * span("rowspan");
            if st.cells + slots > MAX_TABLE_CELLS {
                return;
            }
            st.cells += slots;
        }
        let mut attrs = String::new();
        if name == "a" {
            // A link only to where the app would open it; else its text.
            match attr("href").filter(|h| link_ok(h)) {
                Some(h) => push_attr(&mut attrs, "href", h.trim()),
                None => return,
            }
        }
        if name == "img"
            && let Some(src) = attr("src").and_then(|s| data_image(&s))
        {
            push_attr(&mut attrs, "src", &src);
        }
        if self.policy.formatting {
            for a in &tag.attrs {
                let n = &*a.name.local;
                if n == "href" || n == "src" || a.name.prefix.is_some() {
                    continue;
                }
                if let Some(v) = attr_value(n, &a.value) {
                    push_attr(&mut attrs, n, &v);
                }
            }
        }
        st.out.push('<');
        st.out.push_str(name);
        st.out.push_str(&attrs);
        st.out.push('>');
        if !VOID.contains(&name) {
            st.open.push(name);
        }
    }
}

/// An end tag closes its element (and what is open inside it); one with
/// nothing to close is dropped.
fn end(st: &mut State, name: &str) {
    if let Some(at) = st.open.iter().rposition(|t| *t == name) {
        while st.open.len() > at {
            if let Some(t) = st.open.pop() {
                close_tag(&mut st.out, t);
            }
        }
    }
}

fn close_tag(out: &mut String, name: &str) {
    out.push_str("</");
    out.push_str(name);
    out.push('>');
}

fn escape_text(out: &mut String, t: &str) {
    for c in t.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            // (Text can't end an attribute value even if something edits
            // this output as a string: TASK-0582.)
            '"' => out.push_str("&quot;"),
            '\0' => {}
            c => out.push(c),
        }
    }
}

fn push_attr(out: &mut String, name: &str, value: &str) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\0' => {}
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A raster `data:` picture's address, tidied; None for anything else
/// (remote, `file:`, SVG, script), judged by its declared type and by its
/// bytes, which the UI toolkit's image reader goes by (an SVG declared as PNG is
/// refused).
fn data_image(src: &str) -> Option<String> {
    let s = src.trim();
    if s.len() > MAX_DATA_IMAGE {
        return None;
    }
    let (head, body) = s.split_once(',')?;
    let head = head.to_ascii_lowercase();
    let kind = head.strip_prefix("data:image/")?.strip_suffix(";base64")?;
    if !matches!(kind, "png" | "jpeg" | "jpg" | "gif" | "webp" | "bmp") {
        return None;
    }
    let body: String = body.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    (!body.is_empty()
        && body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        && crate::api::emoticons::base64_raster(&body))
    .then(|| format!("data:image/{kind};base64,{body}"))
}

fn chars_ok(v: &str, max: usize, ok: impl Fn(char) -> bool) -> bool {
    !v.is_empty() && v.len() <= max && v.chars().all(ok)
}

fn number_ok(v: &str, max: f64) -> bool {
    let n = v.trim().trim_end_matches('%').trim_end_matches("px").trim();
    chars_ok(n, 8, |c| c.is_ascii_digit() || c == '.') && n.parse::<f64>().is_ok_and(|x| x <= max)
}

fn color_ok(v: &str) -> bool {
    let v = v.trim();
    (v.starts_with('#') && chars_ok(&v[1..], 8, |c| c.is_ascii_hexdigit()))
        || chars_ok(v, 30, |c| c.is_ascii_alphabetic())
        || (v.to_ascii_lowercase().starts_with("rgb")
            && chars_ok(v, 40, |c| {
                c.is_ascii_alphanumeric() || matches!(c, '(' | ')' | ',' | ' ' | '.' | '%')
            }))
}

/// A formatting attribute's value as it may stay, or None to drop it
/// (event handlers, `background`, `srcset` and every other attribute not
/// named here are dropped).
fn attr_value(name: &str, v: &str) -> Option<String> {
    let lower = v.trim().to_ascii_lowercase();
    let keep = match name {
        "style" => return style(v),
        "class" => chars_ok(v, 400, |c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ')
        }),
        "id" | "name" => chars_ok(v, 200, |c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')
        }),
        "title" | "alt" => v.len() <= 2000,
        "dir" => matches!(lower.as_str(), "ltr" | "rtl" | "auto"),
        "lang" => chars_ok(v, 35, |c| c.is_ascii_alphanumeric() || c == '-'),
        "align" => matches!(
            lower.as_str(),
            "left" | "right" | "center" | "justify" | "middle" | "top" | "bottom"
        ),
        "valign" => matches!(lower.as_str(), "top" | "middle" | "bottom" | "baseline"),
        "width" | "height" => number_ok(v, 4000.0),
        "border" | "cellpadding" | "cellspacing" => number_ok(v, 100.0),
        "colspan" | "rowspan" | "span" => number_ok(v, 1000.0) && !v.contains(['.', '%']),
        "start" | "value" => chars_ok(v, 9, |c| c.is_ascii_digit()),
        "type" => matches!(
            lower.as_str(),
            "1" | "a" | "i" | "disc" | "circle" | "square"
        ),
        "color" | "bgcolor" => color_ok(v),
        "face" => chars_ok(v, 200, |c| {
            c.is_alphanumeric() || matches!(c, ' ' | ',' | '-' | '_' | '\'' | '"')
        }),
        "size" => chars_ok(v, 2, |c| c.is_ascii_digit() || c == '+' || c == '-'),
        "nowrap" => true,
        // Teams' own markers (a code block's editor paragraph).
        "itemtype" => {
            v.starts_with("http://schema.skype.com/")
                && chars_ok(v, 100, |c| {
                    c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.')
                })
        }
        "itemid" => chars_ok(v, 200, |c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')
        }),
        "target" => chars_ok(v, 40, |c| c.is_ascii_alphanumeric() || c == '_'),
        "rel" => chars_ok(v, 100, |c| c.is_ascii_alphabetic() || c == ' '),
        // Outlook's and Teams' own markers (Loop links, file chips): the UI toolkit
        // ignores them; the meeting form keeps them for saving.
        n if n.starts_with("data-") => {
            n.len() <= 60
                && n[5..]
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                && v.len() <= 2000
        }
        _ => false,
    };
    keep.then(|| v.to_string())
}

/// The CSS properties a style keeps: colour, type, alignment, spacing,
/// borders and sizes; nothing that positions, hides or loads.
const STYLE_PROPS: [&str; 64] = [
    "background",
    "background-color",
    "border",
    "border-bottom",
    "border-bottom-color",
    "border-bottom-style",
    "border-bottom-width",
    "border-collapse",
    "border-color",
    "border-left",
    "border-left-color",
    "border-left-style",
    "border-left-width",
    "border-radius",
    "border-right",
    "border-right-color",
    "border-right-style",
    "border-right-width",
    "border-spacing",
    "border-style",
    "border-top",
    "border-top-color",
    "border-top-style",
    "border-top-width",
    "border-width",
    "caption-side",
    "color",
    "direction",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-variant",
    "font-weight",
    "height",
    "letter-spacing",
    "line-height",
    "list-style-type",
    "margin",
    "margin-bottom",
    "margin-left",
    "margin-right",
    "margin-top",
    "max-height",
    "max-width",
    "min-height",
    "min-width",
    "overflow-wrap",
    "padding",
    "padding-bottom",
    "padding-left",
    "padding-right",
    "padding-top",
    "table-layout",
    "text-align",
    "text-decoration",
    "text-decoration-color",
    "text-decoration-line",
    "text-indent",
    "text-transform",
    "vertical-align",
    "white-space",
    "width",
    "word-wrap",
];

/// A style attribute with only the declarations it may keep: an allowed
/// property, a value of plain words, numbers, colours and quoted font
/// names (no `url()`, `image-set()`, `var()`, escapes, comments or
/// negative lengths), and sizes in reason. None when nothing is left.
fn style(v: &str) -> Option<String> {
    let mut out: Vec<String> = Vec::new();
    for decl in v.split(';') {
        let Some((k, val)) = decl.split_once(':') else {
            continue;
        };
        let (k, val) = (k.trim().to_ascii_lowercase(), val.trim());
        if !STYLE_PROPS.contains(&k.as_str()) || val.is_empty() || val.len() > 300 {
            continue;
        }
        let lower = val.to_ascii_lowercase();
        let chars = val.chars().all(|c| {
            c.is_alphanumeric()
                || matches!(
                    c,
                    ' ' | '#' | '%' | '.' | ',' | '(' | ')' | '-' | '+' | '\'' | '"' | '!' | '_'
                )
        });
        let banned = [
            "url",
            "image",
            "expression",
            "var(",
            "attr(",
            "env(",
            "calc(",
        ]
        .iter()
        .any(|b| lower.contains(b));
        // A negative length (content moved over other content).
        let negative = lower
            .as_bytes()
            .windows(2)
            .any(|w| w[0] == b'-' && (w[1].is_ascii_digit() || w[1] == b'.'));
        if !chars || banned || negative || !sizes_ok(&k, &lower) {
            continue;
        }
        out.push(format!("{k}:{val}"));
    }
    (!out.is_empty()).then(|| out.join(";"))
}

/// Sizes no bigger than a page: a font from 1 to 96 (px or pt), line
/// heights to 200, other lengths to 4000.
fn sizes_ok(prop: &str, v: &str) -> bool {
    let max = match prop {
        "font-size" | "font" => 96.0,
        "line-height" => 200.0,
        _ => 4000.0,
    };
    let mut num = String::new();
    let mut nums = Vec::new();
    // (A hex colour's digits are no size.)
    let mut hex = false;
    for c in v.chars().chain(std::iter::once(' ')) {
        if c == '#' {
            hex = true;
        } else if hex && c.is_ascii_alphanumeric() {
            continue;
        } else {
            hex = false;
        }
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
        } else if !num.is_empty() {
            nums.push(std::mem::take(&mut num));
        }
    }
    nums.iter().all(|n| {
        n.parse::<f64>()
            .is_ok_and(|x| x <= max && (prop != "font-size" || x >= 1.0))
    })
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    fn clean(h: &str) -> String {
        sanitize(h)
    }

    /// Text can't close an attribute, however a later step edits the
    /// output as a string: its quotes are entities (TASK-0582).
    #[test]
    fn text_quotes_are_entities() {
        assert_eq!(
            clean(r#"<p>a " style="x" b</p>"#),
            "<p>a &quot; style=&quot;x&quot; b</p>"
        );
    }

    /// No style keeps an address to load, however it is written: any
    /// casing, a CSS escape, a comment inside, an HTML entity, in any
    /// property (TASK-0582).
    #[test]
    fn no_style_keeps_a_url() {
        for decl in [
            "background-image:url(https://e.example/a)",
            "background:URL(https://e.example/a)",
            "background:Url('https://e.example/a')",
            r"background:\75 rl(https://e.example/a)",
            r"background:\000075rl(https://e.example/a)",
            "background:u/**/rl(https://e.example/a)",
            "background:url /**/(https://e.example/a)",
            "background:ur&#108;(https://e.example/a)",
            "background:&#117;rl(e.example/a)",
            "font-family:url(e.example/a)",
            "list-style-type:url(e.example/a)",
            "border:1px solid red;background:image-set(e.example/a 1x)",
            "color:red;background:url(e.example/a)",
            "width:10px;background:url(e.example/a);color:red",
        ] {
            let html = format!(r#"<p style="{decl}">x</p><span style="{decl}">y</span>"#);
            let out = clean(&html);
            let lower = out.to_ascii_lowercase();
            for bad in ["url", "e.example", "image-set", "\\"] {
                assert!(!lower.contains(bad), "{bad} kept from {decl}: {out}");
            }
        }
    }

    /// Nothing in the output's tags loads anything or runs anything (text
    /// is escaped, so every `<` in the output starts a tag).
    fn assert_inert(out: &str) {
        let l: String = out
            .to_ascii_lowercase()
            .split('<')
            .skip(1)
            .map(|t| format!("<{}>", t.split('>').next().unwrap_or("")))
            .collect();
        for bad in [
            "<script",
            "<style",
            "<svg",
            "<iframe",
            "<object",
            "<link",
            "<meta",
            "javascript:",
            "vbscript:",
            "file:",
            "url(",
            "src=\"http",
            "src=\"//",
            " on",
            "background=",
            "srcset",
            "<!--",
        ] {
            assert!(!l.contains(bad), "{bad:?} in {out:?}");
        }
    }

    #[test]
    fn keeps_teams_formatting() {
        let h = "<p>Hi <b>all</b>, <i>see</i> <u>this</u>:</p><ul><li>one</li><li>two</li></ul>\
                 <table><tr><td colspan=\"2\" style=\"padding:4px;border:1px solid #D1D1D1\">x</td></tr></table>\
                 <span style=\"color:#C4314B;font-size:14pt;font-family:'Segoe UI'\">red</span>";
        assert_eq!(clean(h), h);
    }

    #[test]
    fn comment_split_tag_does_not_make_a_style() {
        // body_for_display removed <style> before comments, so this became
        // a live <style> block (H-04).
        for h in [
            "<st<!--x-->yle>a{background:url(https://e.example/p)}</style>",
            "<sty<!-- -->le>@import 'https://e.example/s.css';</sty<!-- -->le>",
            "<!--<img src=\"https://e.example/p\">-->",
            "<<!-- -->img src=\"https://e.example/p\">",
        ] {
            let out = clean(h);
            assert_inert(&out);
            assert!(!out.contains("<img"), "{out}");
        }
    }

    #[test]
    fn event_handlers_and_unknown_attributes_go() {
        let out = clean(
            "<p onclick=\"x()\" onmouseover=x() style=\"color:red\">a</p>\
             <td background=\"https://e.example/bg.png\" bgcolor=\"#fff\">b</td>\
             <table background=\"file:///etc/passwd\"></table>\
             <a href=\"https://ok.example/\" onfocus=\"x\" ping=\"https://e.example\">c</a>",
        );
        assert_inert(&out);
        assert!(out.contains("<p style=\"color:red\">a</p>"), "{out}");
        assert!(out.contains("<td bgcolor=\"#fff\">b</td>"), "{out}");
        assert!(
            out.contains("<a href=\"https://ok.example/\">c</a>"),
            "{out}"
        );
    }

    #[test]
    fn script_and_other_schemes_are_not_links() {
        for href in [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "java\tscript:alert(1)",
            "javascript&#58;alert(1)",
            "&#106;avascript:alert(1)",
            " javascript:alert(1)",
            "vbscript:x",
            "data:text/html,<script>x</script>",
            "file:///etc/passwd",
            "file://server/share",
            "smb://server/share",
            "ms-settings:",
            "//e.example/p",
            "#top",
        ] {
            let out = clean(&format!("<a href=\"{href}\">t</a>"));
            assert_eq!(out, "t", "{href}");
        }
        for href in [
            "https://teams.microsoft.com/l/meetup-join/19%3a",
            "http://example.com",
            "mailto:a@example.com",
            "tel:+15551234",
        ] {
            assert_eq!(
                clean(&format!("<a href=\"{href}\">t</a>")),
                format!("<a href=\"{href}\">t</a>")
            );
        }
    }

    #[test]
    fn no_picture_loads_from_elsewhere() {
        for src in [
            "https://e.example/p.png",
            "http://e.example/p.png",
            "//e.example/p.png",
            "file:///home/u/.ssh/id_rsa",
            "cid:image001.png@01D",
            "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
            "data:text/html;base64,PHNjcmlwdD4=",
            "image://fluent/x",
            "qrc:/x.png",
        ] {
            let out = clean(&format!("<img src=\"{src}\" alt=\"logo\">"));
            assert_eq!(out, "logo", "{src}");
        }
        assert_eq!(
            clean(
                "<img src=\"data:image/png;base64,iVBO Rw0KGgo=\" alt=\"a\" width=\"20\" onerror=\"x\">"
            ),
            "<img src=\"data:image/png;base64,iVBORw0KGgo=\" alt=\"a\" width=\"20\">"
        );
        // Card text keeps no pictures at all.
        assert_eq!(
            sanitize_card("<img src=\"data:image/png;base64,iVBORw0K\" alt=\"a\">"),
            "a"
        );
    }

    #[test]
    fn svg_math_and_embeds_go_with_their_content() {
        let out = clean(
            "a<svg><image href=\"https://e.example/p\"/><style>x</style><text>hid</text></svg>b\
             <math><mi>m</mi></math><object data=\"https://e.example/o\">o</object>\
             <iframe src=\"https://e.example/f\">f</iframe><embed src=\"https://e.example/e\">\
             <video poster=\"https://e.example/v\">v</video><link rel=stylesheet href=\"https://e.example/s\">c",
        );
        assert_eq!(out, "abc");
    }

    #[test]
    fn styles_keep_formatting_only() {
        let s = |v: &str| clean(&format!("<span style=\"{v}\">x</span>"));
        assert_eq!(
            s("background-image:url(https://e.example/p)"),
            "<span>x</span>"
        );
        assert_eq!(s("background:url('file:///p')"), "<span>x</span>");
        assert_eq!(
            s("background:#fff url(https://e.example/p)"),
            "<span>x</span>"
        );
        assert_eq!(
            s("color:red;background:u\\72l(https://e.example/p)"),
            "<span style=\"color:red\">x</span>"
        );
        assert_eq!(
            s("background:image-set('https://e.example/p' 1x)"),
            "<span>x</span>"
        );
        assert_eq!(
            s("list-style-image:url(https://e.example/p)"),
            "<span>x</span>"
        );
        assert_eq!(s("color:expression(alert(1))"), "<span>x</span>");
        assert_eq!(
            s("position:absolute;top:0;display:none;visibility:hidden"),
            "<span>x</span>"
        );
        assert_eq!(s("margin-top:-500px"), "<span>x</span>");
        assert_eq!(s("font-size:9000px"), "<span>x</span>");
        assert_eq!(s("font-size:0"), "<span>x</span>");
        assert_eq!(s("width:999999px"), "<span>x</span>");
        assert_eq!(s("color:red/**/;"), "<span>x</span>");
        assert_eq!(
            s("font-size:11pt;font-family:Aptos, sans-serif;white-space:nowrap"),
            "<span style=\"font-size:11pt;font-family:Aptos, sans-serif;white-space:nowrap\">x</span>"
        );
    }

    #[test]
    fn script_and_style_text_is_not_kept() {
        assert_eq!(
            clean("a<script>x<b>y</b></script>b<style>p{}</style>c"),
            "abc"
        );
        assert_eq!(clean("<title>t</title><textarea><b>x</b></textarea>d"), "d");
        assert_eq!(
            text("a<style>&lt;img src=x&gt;</style>b<script>c</script>d"),
            "abd"
        );
    }

    #[test]
    fn text_is_escaped_and_tags_balanced() {
        assert_eq!(
            clean("&lt;img src=x&gt; 1 < 2 & 3"),
            "&lt;img src=x&gt; 1 &lt; 2 &amp; 3"
        );
        assert_eq!(clean("<b><i>x</b>y</i>"), "<b><i>x</i></b>y");
        assert_eq!(clean("</td></table><p>x"), "<p>x</p>");
        assert_eq!(
            clean("<a href=\"https://a.example/?q=1&amp;r=\">x"),
            "<a href=\"https://a.example/?q=1&amp;r=\">x</a>"
        );
        let deep = "<div>".repeat(1000) + "x";
        let out = clean(&deep);
        assert_eq!(out.matches("<div>").count(), MAX_DEPTH);
        let tables = "<table><tr><td>".repeat(50);
        assert_eq!(clean(&tables).matches("<table>").count(), MAX_TABLE_DEPTH);
    }

    /// Table cells share a cap on their grid slots, so crafted spans
    /// can't make a layout allocate a huge grid.
    #[test]
    fn table_grid_is_capped() {
        let big = "<table><tr><td colspan=1000 rowspan=1000>x</td></tr></table>";
        assert_eq!(clean(big), "<table><tr>x</tr></table>");
        let many = "<table><tr>".to_string() + &"<td>x</td>".repeat(MAX_TABLE_CELLS + 5);
        assert_eq!(clean(&many).matches("<td>").count(), MAX_TABLE_CELLS);
        let spans = "<td colspan=100 rowspan=100>x</td>".repeat(3);
        assert_eq!(clean(&spans).matches("<td ").count(), 1);
    }

    #[test]
    fn documents_lose_their_head() {
        let h = "<html><head><meta http-equiv=refresh content=\"0;url=https://e.example\">\
                 <title>T</title><style>p{color:red}</style><link rel=icon href=https://e.example/i>\
                 </head><body lang=EN-US><div class=WordSection1><p class=MsoNormal>Hi<o:p></o:p></p></div></body></html>";
        assert_eq!(
            clean(h),
            "<div class=\"WordSection1\"><p class=\"MsoNormal\">Hi</p></div>"
        );
    }

    #[test]
    fn card_policy_is_text_formatting_only() {
        assert_eq!(
            sanitize_card(
                "<p style=\"color:red\" class=c><strong>a</strong> <a href=\"https://x.example\" style=\"x\">l</a><span>s</span><table><tr><td>t</td></tr></table></p>"
            ),
            "<p><strong>a</strong> <a href=\"https://x.example\">l</a>st</p>"
        );
        // ConnectorCard's the front end cleaner let this through as a live <img>.
        assert_eq!(
            sanitize_card("<p><<x>img src=\"https://e.example/p\"></p>"),
            "<p>&lt;img src=&quot;https://e.example/p&quot;&gt;</p>"
        );
    }

    #[test]
    fn idempotent() {
        for h in [
            "<p>a &amp; b</p><img src=\"data:image/gif;base64,R0lGODlh\" alt=\"x\">",
            "<b><i>x</b>y</i><a href=\"mailto:a@b\">m</a>",
            "<span style=\"color:#fff;font-size:10px\">s</span>",
        ] {
            let once = clean(h);
            assert_eq!(clean(&once), once);
        }
    }

    #[test]
    fn text_reads_entities() {
        assert_eq!(
            text("a&nbsp;b &lt;c&gt; &amp;lt; &#8217;"),
            "a b <c> &lt; \u{2019}"
        );
        assert_eq!(text_content("a&nbsp;b"), "a\u{a0}b");
        assert_eq!(text("<p>x</p><p>y"), "xy");
    }
}

#[cfg(test)]
#[path = "html_safe_attr_tests.rs"]
mod attr_tests;
