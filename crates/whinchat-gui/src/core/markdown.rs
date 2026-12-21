//! The Markdown reader for message texts, and the safe rich text it writes.
//!
//! Foreign text is data. This module never passes a byte of it through as
//! markup: the text is parsed into a document (`whinchat_protocol::richtext`, the same
//! parser the composer uses to send), and the output is written from the document with
//! every character of the text escaped. The only tags in the output are `b`, `i`, `u`,
//! `s`, `tt`, `pre`, `blockquote`, `br`, `a href` and `span` with a colour of the fixed
//! palette or a font size of the headings, and `href` is an `http`, `https` or `mailto`
//! address that passed [`safe_link`]. That is the whole contract;
//! `tests::the_output_has_only_the_allowed_tags` and the fuzz target `markdown_render`
//! check it.
//!
//! Supported: `**bold**`, `*italic*`, `_italic_`, `<u>underline</u>`, `~~strike~~`,
//! `` `code` ``, fenced code blocks, `> quote` lines, `- ` and `1. ` list lines, `#` to
//! `###` headings, `{color:name}…{/color}` (palette names only), `[text](https://address)`
//! and bare `http(s)://` addresses, `\` before a punctuation mark, and mentions (ranges of
//! the text that are shown in bold). Everything else is plain text.
//!
//! Bounds: only the first [`MAX_PARSE_CHARS`](whinchat_protocol::richtext::MAX_PARSE_CHARS) characters are parsed (the rest
//! is shown as plain text), nesting stops at [`MAX_DEPTH`], an address is cut at
//! [`MAX_URL_CHARS`]. Parsing is total: no input panics.

use whinchat_protocol::Mention;
use whinchat_protocol::richtext::{Block, Document, Inline};
pub use whinchat_protocol::richtext::{safe_link, safe_url};

/// What a text looks like once rendered.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rendered {
    /// Qt rich text built from the allowed tags only.
    pub html: String,
    /// The text without markup, for screen readers, notifications and copying.
    pub plain: String,
}

/// Characters that reorder text or hide it.
fn is_bidi(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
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

fn write_nodes(nodes: &[Inline], html: &mut String, plain: &mut String) {
    for node in nodes {
        match node {
            Inline::Text(t) => {
                escape(t, html);
                plain_of(t, plain);
            }
            Inline::Mention { text, .. } => {
                html.push_str("<b>");
                escape(text, html);
                html.push_str("</b>");
                plain_of(text, plain);
            }
            Inline::Bold(inner) => wrap("b", inner, html, plain),
            Inline::Italic(inner) => wrap("i", inner, html, plain),
            Inline::Underline(inner) => wrap("u", inner, html, plain),
            Inline::Strike(inner) => wrap("s", inner, html, plain),
            Inline::Color { color, inner } => {
                html.push_str("<span style=\"color:");
                html.push_str(&color.hex());
                html.push_str("\">");
                write_nodes(inner, html, plain);
                html.push_str("</span>");
            }
            Inline::Code(t) => {
                html.push_str("<tt>");
                escape(t, html);
                html.push_str("</tt>");
                plain_of(t, plain);
            }
            Inline::Link { url, label } => {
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

fn wrap(tag: &str, inner: &[Inline], html: &mut String, plain: &mut String) {
    html.push('<');
    html.push_str(tag);
    html.push('>');
    write_nodes(inner, html, plain);
    html.push_str("</");
    html.push_str(tag);
    html.push('>');
}

/// The rich text of a document (what a message shows).
pub fn render_document(doc: &Document) -> Rendered {
    let mut html = String::new();
    let mut plain = String::new();
    let mut first = true;
    // A line: after another block the rich text starts a new line.
    let line = |html: &mut String, plain: &mut String, first: &mut bool| {
        if !*first {
            html.push_str("<br>");
            plain.push('\n');
        }
        *first = false;
    };
    for block in &doc.blocks {
        match block {
            Block::Line(nodes) => {
                line(&mut html, &mut plain, &mut first);
                write_nodes(nodes, &mut html, &mut plain);
            }
            Block::Heading { level, text } => {
                line(&mut html, &mut plain, &mut first);
                let size = match level {
                    1 => "xx-large",
                    2 => "x-large",
                    _ => "large",
                };
                html.push_str("<span style=\"font-size:");
                html.push_str(size);
                html.push_str("\"><b>");
                write_nodes(text, &mut html, &mut plain);
                html.push_str("</b></span>");
            }
            Block::List {
                ordered,
                start,
                items,
            } => {
                for (k, nodes) in items.iter().enumerate() {
                    line(&mut html, &mut plain, &mut first);
                    let marker = if *ordered {
                        format!("{}. ", start.saturating_add(k as u32))
                    } else {
                        "\u{2022} ".to_string()
                    };
                    html.push_str(&marker);
                    plain.push_str(&marker);
                    write_nodes(nodes, &mut html, &mut plain);
                }
            }
            Block::Quote(lines) => {
                if !first {
                    plain.push('\n');
                }
                first = false;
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
            Block::Code(body) => {
                if !first {
                    plain.push('\n');
                }
                first = false;
                html.push_str("<pre>");
                // The line breaks stay; each line is escaped as any text.
                for (k, line) in body.split('\n').enumerate() {
                    if k > 0 {
                        html.push('\n');
                        plain.push('\n');
                    }
                    escape(line, &mut html);
                    plain_of(line, &mut plain);
                }
                html.push_str("</pre>");
            }
        }
    }
    Rendered { html, plain }
}

/// Renders `text`. `mentions` count characters (Unicode scalar values) of
/// `text`; a range outside the text is ignored.
pub fn render(text: &str, mentions: &[Mention]) -> Rendered {
    render_document(&Document::parse(text, mentions, true))
}

/// The text with its markup taken away; the same as `render(..).plain`.
pub fn strip(text: &str) -> String {
    render(text, &[]).plain
}

/// `Err` names the first thing in `html` that the contract does not allow.
#[allow(dead_code)] // used by the tests and the fuzz target
pub fn check_tags(html: &str) -> Result<(), String> {
    const ALLOWED: [&str; 10] = [
        "b",
        "i",
        "u",
        "s",
        "tt",
        "pre",
        "blockquote",
        "br",
        "a",
        "span",
    ];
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
            if safe_link(&unescaped).is_none() {
                return Err(format!("href {href}"));
            }
        } else if name == "span" && !tag.starts_with('/') {
            // A palette colour or a heading size, nothing else.
            let ok = attrs
                .strip_prefix("style=\"color:#")
                .and_then(|c| c.strip_suffix('"'))
                .is_some_and(|c| {
                    whinchat_protocol::richtext::Color::ALL
                        .iter()
                        .any(|p| p.hex()[1..] == *c)
                })
                || matches!(
                    attrs,
                    "style=\"font-size:large\""
                        | "style=\"font-size:x-large\""
                        | "style=\"font-size:xx-large\""
                );
            if !ok {
                return Err(format!("span {attrs}"));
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
    fn a_code_block_keeps_its_lines() {
        let r = render("```\na <b>\n\n  b\n```", &[]);
        assert_eq!(r.html, "<pre>a &lt;b&gt;\n\n  b</pre>");
        assert_eq!(r.plain, "a <b>\n\n  b");
        assert!(check_tags(&r.html).is_ok());
        // Other control characters still go.
        assert_eq!(html("```\na\u{1b}\r\nb\n```"), "<pre>a\nb</pre>");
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
        let long = "x".repeat(whinchat_protocol::richtext::MAX_PARSE_CHARS + 500) + "\n**late**";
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
