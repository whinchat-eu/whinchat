use super::*;
use crate::model::{AccountId, Mention};

fn doc(s: &str) -> Document {
    Document::parse(s, &[], false)
}

fn none() -> RichText {
    RichText::default()
}

fn html(d: &Document, dialect: Dialect) -> String {
    d.to_html(dialect, &mut |t, _, out| out.push_str(t))
}

#[test]
fn the_source_syntax_parses() {
    assert_eq!(
        doc("**b** *i* <u>u</u> ~~s~~ `c` {color:red}r{/color}").blocks,
        vec![Block::Line(vec![
            Inline::Bold(vec![Inline::Text("b".into())]),
            Inline::Text(" ".into()),
            Inline::Italic(vec![Inline::Text("i".into())]),
            Inline::Text(" ".into()),
            Inline::Underline(vec![Inline::Text("u".into())]),
            Inline::Text(" ".into()),
            Inline::Strike(vec![Inline::Text("s".into())]),
            Inline::Text(" ".into()),
            Inline::Code("c".into()),
            Inline::Text(" ".into()),
            Inline::Color {
                color: Color::Red,
                inner: vec![Inline::Text("r".into())]
            },
        ])]
    );
}

#[test]
fn blocks_parse() {
    let d = doc(
        "# Title\n## Two\n#### four\n> q1\n> q2\n- a\n- b\n1. x\n2. y\n```\ncode **x**\n```\nend",
    );
    assert_eq!(d.blocks.len(), 8);
    assert!(matches!(d.blocks[0], Block::Heading { level: 1, .. }));
    assert!(matches!(d.blocks[1], Block::Heading { level: 2, .. }));
    // Four hashes are no heading.
    assert!(matches!(&d.blocks[2], Block::Line(l) if l == &vec![Inline::Text("#### four".into())]));
    assert!(matches!(&d.blocks[3], Block::Quote(r) if r.len() == 2));
    assert!(matches!(&d.blocks[4], Block::List { ordered: false, items, .. } if items.len() == 2));
    assert!(
        matches!(&d.blocks[5], Block::List { ordered: true, start: 1, items } if items.len() == 2)
    );
    assert_eq!(d.blocks[6], Block::Code("code **x**".into()));
    assert!(matches!(&d.blocks[7], Block::Line(_)));
    // An ordered list keeps its first number.
    assert!(matches!(
        &doc("3. a\n4. b").blocks[0],
        Block::List { start: 3, .. }
    ));
}

#[test]
fn what_does_not_close_stays_text() {
    for s in [
        "**open",
        "<u>open",
        "{color:red}open",
        "{color:nosuch}x{/color}",
        "{color:red",
        "2 * 3 * 4",
        "a ` b",
        "[x](javascript:alert(1))",
        "#nospace",
        "1.nospace",
    ] {
        assert_eq!(doc(s).to_plain(), s, "{s}");
        assert!(doc(s).used().is_empty(), "{s}");
    }
}

#[test]
fn nesting_of_extensions_counts_pairs() {
    let d = doc("{color:red}a {color:blue}b{/color} c{/color}");
    let Block::Line(l) = &d.blocks[0] else {
        panic!()
    };
    let [
        Inline::Color {
            color: Color::Red,
            inner,
        },
    ] = l.as_slice()
    else {
        panic!("{l:?}")
    };
    assert!(inner.iter().any(|n| matches!(
        n,
        Inline::Color {
            color: Color::Blue,
            ..
        }
    )));
    let d = doc("<u>a <u>b</u> c</u>");
    let Block::Line(l) = &d.blocks[0] else {
        panic!()
    };
    assert_eq!(l.len(), 1);
}

#[test]
fn mentions_are_units() {
    let m = [Mention {
        start: 0,
        len: 5,
        account_or_user_id: AccountId("u1".into()),
    }];
    let d = Document::parse("@a*b* c*", &m, false);
    let flat = d.flat(false);
    assert_eq!(flat.text, "@a*b* c*");
    assert_eq!(flat.mentions.len(), 1);
    assert_eq!(flat.mentions[0].len, 5);
    assert_eq!(flat.mentions[0].account_or_user_id.0, "u1");
    // Out of range or huge ranges are ignored, never a panic.
    let bad = [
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
    let _ = Document::parse("abc", &bad, true);
}

#[test]
fn degrading_for_a_plain_service_keeps_every_word() {
    let d = doc("**b** *i* <u>u</u> ~~s~~ `c` {color:red}r{/color} [t](https://example.invalid/x)");
    let (plain, lost) = d.degrade(&none());
    assert_eq!(
        plain.to_plain(),
        "**b** *i* u ~~s~~ `c` r t (https://example.invalid/x)"
    );
    let kinds: Vec<Kind> = lost.iter().map(|l| l.kind).collect();
    assert_eq!(
        kinds,
        vec![
            Kind::Bold,
            Kind::Italic,
            Kind::Underline,
            Kind::Strike,
            Kind::Code,
            Kind::Links,
            Kind::Color
        ]
    );
    // Degrading again changes nothing and loses nothing.
    let (again, lost2) = plain.degrade(&none());
    assert_eq!(again, plain);
    assert!(lost2.is_empty());
}

#[test]
fn degrading_blocks() {
    let d = doc("# H\n> q\n- a\n2. b\n```\nx\n```");
    let (p, lost) = d.degrade(&none());
    assert_eq!(p.to_plain(), "H\n> q\n- a\n2. b\n```\nx\n```");
    assert_eq!(lost.len(), 4);
    assert_eq!(
        lost.iter().find(|l| l.kind == Kind::Lists).map(|l| l.count),
        Some(2)
    );
    // With bold a heading becomes a bold line.
    let caps = RichText {
        bold: true,
        ..none()
    };
    let (p, _) = doc("# H").degrade(&caps);
    assert_eq!(
        p.blocks,
        vec![Block::Line(vec![Inline::Bold(vec![Inline::Text(
            "H".into()
        )])])]
    );
    // Everything on: nothing changes.
    let (same, lost) = d.degrade(&RichText::all());
    assert_eq!(same, d);
    assert!(lost.is_empty());
}

#[test]
fn degrading_per_capability_set() {
    let src = "**b** ~~s~~ <u>u</u> {color:blue}c{/color}";
    for (caps, expect) in [
        (
            RichText {
                bold: true,
                ..none()
            },
            vec![Kind::Underline, Kind::Strike, Kind::Color],
        ),
        (
            RichText {
                bold: true,
                strike: true,
                ..none()
            },
            vec![Kind::Underline, Kind::Color],
        ),
        (
            RichText {
                bold: true,
                strike: true,
                underline: true,
                color: true,
                ..none()
            },
            vec![],
        ),
    ] {
        let kinds: Vec<Kind> = doc(src).degrade(&caps).1.iter().map(|l| l.kind).collect();
        assert_eq!(kinds, expect);
    }
}

#[test]
fn flat_gives_ranges_in_characters() {
    let d = doc("é**b**\n> q");
    let f = d.flat(false);
    assert_eq!(f.text, "éb\nq");
    assert_eq!(
        f.spans[0],
        Span {
            start: 1,
            len: 1,
            kind: SpanKind::Bold
        }
    );
    assert_eq!(
        f.spans[1],
        Span {
            start: 3,
            len: 1,
            kind: SpanKind::Quote
        }
    );
    let link = doc("[t](https://example.invalid/)");
    assert_eq!(link.flat(true).text, "t (https://example.invalid/)");
    assert_eq!(link.flat(false).text, "t");
}

#[test]
fn source_round_trips() {
    for s in [
        "plain",
        "**b** and *i* and ~~s~~ and <u>u</u>",
        "{color:green}g **b**{/color}",
        "# Head\n- a\n- b\n1. one\n2. two\n> quote\n```\ncode\n```",
        "`a``b` ``x`y``",
        "snake_case_name and 2 * 3",
        "\\*not bold\\* \\# no \\- no",
    ] {
        let d = doc(s);
        let src = d.to_source();
        let again = doc(&src);
        assert_eq!(again.to_source(), src, "{s} -> {src}");
        assert_eq!(again.to_plain(), d.to_plain(), "{s} -> {src}");
    }
}

#[test]
fn text_that_looks_like_marks_is_escaped() {
    let d = Document {
        blocks: vec![
            Block::Line(vec![Inline::Text(
                "a *b* _c_ ~~d~~ `e` [f](g) <u>h</u> {color:red}".into(),
            )]),
            Block::Line(vec![Inline::Text("- not a list".into())]),
            Block::Line(vec![Inline::Text("1. nor this".into())]),
            Block::Line(vec![Inline::Text("# nor this".into())]),
            Block::Line(vec![Inline::Text("> nor this".into())]),
            Block::Line(vec![Inline::Text("```".into())]),
        ],
    };
    let again = doc(&d.to_source());
    assert_eq!(again.to_plain(), d.to_plain());
    assert!(again.used().is_empty());
    assert!(again.blocks.iter().all(|b| matches!(b, Block::Line(_))));
}

#[test]
fn html_for_matrix_and_teams() {
    let d = doc("**b** *i* <u>u</u> ~~s~~ `c` {color:red}r{/color}\n- a\n- b\n> q\n# h");
    assert_eq!(
        html(&d, Dialect::Matrix),
        "<strong>b</strong> <em>i</em> <u>u</u> <del>s</del> <code>c</code> <span data-mx-color=\"#d13438\">r</span><ul><li>a</li><li>b</li></ul><blockquote>q</blockquote><h1>h</h1>"
    );
    assert_eq!(
        html(&d, Dialect::Teams),
        "<p><b>b</b> <i>i</i> <u>u</u> <s>s</s> <code>c</code> <span style=\"color:#d13438\">r</span></p><ul><li>a</li><li>b</li></ul><blockquote>q</blockquote><h1>h</h1>"
    );
    let two = doc("a\nb\n\nc");
    assert_eq!(html(&two, Dialect::Matrix), "a<br>b<br><br>c");
    assert_eq!(html(&two, Dialect::Teams), "<p>a<br>b<br><br>c</p>");
    assert_eq!(
        html(&doc("a < b & \"c\""), Dialect::Matrix),
        "a &lt; b &amp; &quot;c&quot;"
    );
    assert_eq!(
        html(&doc("3. a"), Dialect::Matrix),
        "<ol start=\"3\"><li>a</li></ol>"
    );
    assert_eq!(
        html(&doc("```\n<b>\n```"), Dialect::Matrix),
        "<pre><code>&lt;b&gt;</code></pre>"
    );
}

#[test]
fn html_reads_into_the_model() {
    let h = "<p>Hi <b>there</b> <i>you</i> <u>u</u> <del>s</del> <code>c</code></p><p><a href=\"https://example.invalid/x\">link</a> <font data-mx-color=\"#ff0000\">red</font></p>";
    let d = Document::from_html(h);
    assert_eq!(
        d.to_source(),
        "Hi **there** *you* <u>u</u> ~~s~~ `c`\n[link](https://example.invalid/x) {color:red}red{/color}"
    );
    let list = Document::from_html(
        "<ul><li>a</li><li>b<ul><li>c</li></ul></li></ul><ol start=\"4\"><li>x</li></ol>",
    );
    assert_eq!(list.to_source(), "- a\n- b\n- c\n4. x");
    let q = Document::from_html("<blockquote>one<br>two</blockquote>after");
    assert_eq!(q.to_source(), "> one\n> two\nafter");
    let pre = Document::from_html("<pre><code>a\n  <b>b</b>\n</code></pre>");
    assert_eq!(pre.blocks, vec![Block::Code("a\n  b".into())]);
    let head = Document::from_html("<h1>A</h1><h4>B</h4>");
    assert_eq!(head.to_source(), "# A\n### B");
}

#[test]
fn html_text_is_escaped_in_the_source() {
    let d = Document::from_html("a *b* &lt;u&gt;c&lt;/u&gt; &amp; &#x41;&#66;&bogus; _d_");
    assert_eq!(d.to_plain(), "a *b* <u>c</u> & AB&bogus; _d_");
    // Read back from source it is still plain text.
    let again = doc(&d.to_source());
    assert_eq!(again.to_plain(), d.to_plain());
    assert!(again.used().is_empty());
}

#[test]
fn hostile_html_is_flattened() {
    let h = "<script>alert(1)</script><style>p{x:url(//e)}</style><img src=\"https://e.invalid/p.png\" onerror=\"x\">\
<a href=\"javascript:alert(1)\">js</a><a href=\" data:text/html,x \">data</a><a href=\"//e.invalid\">rel</a>\
<a href=\"mailto:a@example.invalid\">mail</a><a href=\"https://user@example.invalid/\">cred</a>\
<iframe src=x>inner</iframe><mx-reply><blockquote>obsolete</blockquote></mx-reply><p onclick=\"x\" style=\"position:fixed\">text</p>\
<span style=\"color:red;background:url(x)\">c</span><span style=\"background-color:red\">n</span>\
<font color=\"javascript:x\">f</font><span data-mx-color=\"#000000\">black</span><!-- <b>comment</b> --><?php x ?>\
<b onmouseover=x>bold</b><custom-tag>kept</custom-tag><svg><text>no</text></svg>";
    let d = Document::from_html(h);
    let s = d.to_source();
    assert!(
        !s.contains("alert")
            && !s.contains("url(")
            && !s.contains("inner")
            && !s.contains("obsolete"),
        "{s}"
    );
    assert!(s.contains("[mail](mailto:a@example.invalid)"), "{s}");
    assert!(s.contains("{color:red}c{/color}"), "{s}");
    assert!(
        !s.contains("javascript") && !s.contains("data:") && !s.contains("user@"),
        "{s}"
    );
    assert!(
        s.contains("kept") && s.contains("**bold**") && s.contains("black"),
        "{s}"
    );
    for dialect in [Dialect::Matrix, Dialect::Teams] {
        let out = html(&d, dialect);
        // Only tags the writer knows; no attribute but href and the colour.
        let mut rest = out.as_str();
        while let Some(i) = rest.find('<') {
            let tag = &rest[i + 1..rest[i..].find('>').map_or(rest.len(), |k| i + k)];
            let name = tag
                .trim_start_matches('/')
                .split([' ', '>'])
                .next()
                .unwrap();
            assert!(
                [
                    "strong",
                    "b",
                    "em",
                    "i",
                    "u",
                    "del",
                    "s",
                    "code",
                    "a",
                    "span",
                    "br",
                    "p",
                    "ul",
                    "ol",
                    "li",
                    "blockquote",
                    "pre",
                    "h1",
                    "h2",
                    "h3"
                ]
                .contains(&name),
                "{name} in {out}"
            );
            rest = &rest[i + 1..];
        }
        assert!(!out.contains("onclick") && !out.contains("javascript"));
    }
}

#[test]
fn deep_and_huge_html_stays_bounded() {
    let deep = "<b>".repeat(30_000) + "x" + &"</b>".repeat(30_000);
    let d = Document::from_html(&deep);
    assert_eq!(d.to_plain(), "x");
    let nest = "<blockquote>".repeat(50_000) + "x";
    let _ = Document::from_html(&nest);
    let lists = "<ul><li>".repeat(50_000) + "x";
    let _ = Document::from_html(&lists);
    let brs = "<br>".repeat(300_000);
    let _ = Document::from_html(&brs);
    let attrs = format!("<a {}>x</a>", "a=b ".repeat(50_000));
    let _ = Document::from_html(&attrs);
    let open = "<a href=\"".repeat(10_000);
    let _ = Document::from_html(&open);
    let unclosed = "<".repeat(100_000);
    assert_eq!(Document::from_html(&unclosed).to_plain().len(), 100_000);
    let big = "x".repeat(MAX_HTML_BYTES * 2);
    assert!(Document::from_html(&big).to_plain().len() <= MAX_HTML_BYTES);
}

#[test]
fn parse_is_bounded_for_hostile_text() {
    let started = std::time::Instant::now();
    for s in [
        "*".repeat(20_000),
        "**a *b ".repeat(5_000),
        "[a](".repeat(5_000),
        "`a".repeat(8_000),
        "~~a ".repeat(5_000),
        "<u>".repeat(8_000),
        "{color:red}".repeat(4_000),
        "{color:red}<u>**".repeat(2_000),
        "\n".repeat(20_000),
        "- ".repeat(10_000),
        ">".repeat(10_000),
    ] {
        let d = Document::parse(&s, &[], true);
        let _ = (
            d.to_source(),
            d.degrade(&none()).0.to_plain(),
            html(&d, Dialect::Matrix),
        );
    }
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn text_beyond_the_limit_is_plain_lines() {
    let long = "x".repeat(MAX_PARSE_CHARS + 10) + "\n**late**";
    let d = Document::parse(&long, &[], false);
    assert_eq!(d.blocks.len(), 2);
    assert_eq!(d.to_plain().lines().last(), Some("**late**"));
    assert!(d.used().is_empty());
}

#[test]
fn colours_come_from_the_palette_only() {
    assert_eq!(Color::from_name("RED"), Some(Color::Red));
    assert_eq!(Color::from_name("grey"), Some(Color::Gray));
    assert_eq!(Color::from_name("chartreuse"), None);
    for c in Color::ALL {
        assert_eq!(Color::from_css(&c.hex()), Some(c));
        assert_eq!(Color::from_name(c.name()), Some(c));
    }
    assert_eq!(Color::from_css("#f00"), Some(Color::Red));
    assert_eq!(Color::from_css("rgb(255, 0, 0)"), Some(Color::Red));
    assert_eq!(Color::from_css("#0000ff"), Some(Color::Blue));
    for none in [
        "#000", "#ffffff", "#000000", "black", "white", "inherit", "url(x)", "#12", "rgb(1,2)", "",
    ] {
        assert_eq!(Color::from_css(none), None, "{none}");
    }
}

#[test]
fn links_allow_web_and_mail_only() {
    assert!(safe_link("https://example.invalid/a").is_some());
    assert!(safe_link("MAILTO:a@example.invalid").is_some());
    for bad in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "data:text/html,x",
        "tel:123",
        "mailto:",
        "mailto:no-at",
        "mailto:a@b c",
        "ftp://example.invalid",
        "//example.invalid",
    ] {
        assert!(safe_link(bad).is_none(), "{bad}");
    }
}

#[test]
fn the_wire_form_round_trips() {
    let d = doc("**b** [t](https://example.invalid/) {color:teal}x{/color}\n- a");
    let j = serde_json::to_string(&d).unwrap();
    assert_eq!(serde_json::from_str::<Document>(&j).unwrap(), d);
    assert!(j.contains("\"teal\""));
    // An unknown colour name does not read.
    assert!(serde_json::from_str::<Color>("\"magenta\"").is_err());
}

#[test]
fn a_small_deterministic_fuzz_never_panics() {
    let alphabet: Vec<char> = "ab *_~`[]()<>\"'&\\\n>-#1.u{}:/colred+httpsx:@é\u{202E}"
        .chars()
        .collect();
    let mut seed = 11u64;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(seed >> 33).unwrap_or(0)
    };
    for _ in 0..3000 {
        let len = next() % 70;
        let s: String = (0..len)
            .map(|_| alphabet[next() % alphabet.len()])
            .collect();
        let d = Document::parse(&s, &[], true);
        let src = d.to_source();
        let again = doc(&src);
        // The plain text survives writing and reading the source.
        assert_eq!(
            Document::parse(&again.to_source(), &[], true).to_source(),
            again.to_source(),
            "{s:?}"
        );
        let (p, _) = d.degrade(&none());
        assert!(p.used().is_empty(), "{s:?}");
        let h = html(&d, Dialect::Matrix);
        let back = Document::from_html(&h);
        assert_eq!(
            back.to_plain().replace(['\n', ' '], ""),
            d.to_plain()
                .replace(['\n', ' '], "")
                .replace('\u{202e}', ""),
            "{s:?} via {h:?}"
        );
        let _ = Document::from_html(&s);
    }
}

#[test]
fn parentheses_in_an_address_are_encoded() {
    let d = doc("[t](https://example.invalid/a_(b))");
    let src = d.to_source();
    assert_eq!(src, "[t](https://example.invalid/a_%28b%29)");
    assert_eq!(doc(&src).to_source(), src);
}
