//! Regression tests for hostile and awkward input found in review.

use super::*;
use crate::model::{AccountId, Mention};

fn doc(s: &str) -> Document {
    Document::parse(s, &[], false)
}

fn none() -> RichText {
    RichText::default()
}

/// What a hostile HTML text may grow to: twice its size and a little room.
fn bound(input: &str) -> usize {
    2 * input.len() + 1024
}

#[test]
fn a_link_over_many_lines_is_not_repeated_per_line() {
    let url = format!("https://x.example/{}", "A".repeat(1900));
    let h = format!("<a href=\"{url}\">{}", "x<br>".repeat(12_000));
    assert!(h.len() < 64 * 1024);
    let d = Document::from_html(&h);
    let src = d.to_source();
    assert!(src.len() < bound(&h), "{} bytes", src.len());
    assert_eq!(src.matches(&url).count(), 1);
}

#[test]
fn links_in_total_have_a_byte_budget() {
    let url = format!("https://x.example/{}", "A".repeat(1900));
    let h = format!("<a href=\"{url}\">q</a><br>").repeat(120);
    let d = Document::from_html(&h);
    let src = d.to_source();
    assert!(src.matches("https://x.example/").count() < 120);
    assert!(src.len() < bound(&h), "{} bytes", src.len());
    // What lost its link stays as text.
    assert_eq!(d.to_plain().matches('q').count(), 120);
}

#[test]
fn repeated_marks_over_lines_stay_in_bounds() {
    let open = "<font color=\"#d13438\"><b><i><u><s>";
    for h in [
        format!("{open}{}", "x<br>".repeat(12_000)),
        format!("<ol start=\"999999999\">{}", "<li>x".repeat(12_000)),
        format!("<blockquote>{}", "x<br>".repeat(12_000)),
        format!("<code>{}", "x<br>".repeat(12_000)),
        format!("<h1>{}", "<li>".repeat(12_000)),
    ] {
        let d = Document::from_html(&h);
        let src = d.to_source();
        assert!(
            src.len() < bound(&h),
            "{} bytes for {} in",
            src.len(),
            h.len()
        );
    }
}

#[test]
fn a_mark_over_a_few_lines_still_formats_each() {
    let d = Document::from_html("<b>a<br>b</b>");
    assert_eq!(d.to_source(), "**a**\n**b**");
}

#[test]
fn a_backslash_before_plain_characters_stays() {
    for s in [
        r"\\server\share\file.txt",
        r"C:\Users\x",
        r"\(a\|b\) \. \$ \d \1 \- \> \# \+ a\-b",
        r"a \ b \",
    ] {
        let (d, lost) = doc(s).degrade(&none());
        assert_eq!(d.flat(true).text, s);
        assert!(lost.is_empty());
    }
}

#[test]
fn a_backslash_before_a_mark_is_an_escape() {
    assert_eq!(doc(r"\*a\*").to_plain(), "*a*");
    assert_eq!(doc(r"\\*a\\*").to_plain(), r"\a\");
    // At the start of a line, a backslash keeps a block marker from being one.
    assert_eq!(
        doc("\\#x\n\\> a\n\\- b\n\\+ c\n1\\. d").to_plain(),
        "#x\n> a\n- b\n+ c\n1. d"
    );
}

#[test]
fn text_with_backslashes_survives_the_source() {
    for t in [
        r"\\server\share",
        r"a\*b",
        r"\\*",
        r"x\",
        r"\\\*\\",
        r"\_a_ \[b](https://example.invalid)",
    ] {
        let d = Document {
            blocks: vec![Block::Line(vec![Inline::Text(t.into())])],
        };
        assert_eq!(doc(&d.to_source()).to_plain(), t, "{t}");
    }
    // A backslash at the end of a text, then a mark.
    let d = Document {
        blocks: vec![Block::Line(vec![
            Inline::Text("a\\".into()),
            Inline::Bold(vec![Inline::Text("b".into())]),
        ])],
    };
    assert_eq!(doc(&d.to_source()), d);
}

#[test]
fn a_mark_in_an_address_does_not_cut_the_link() {
    for h in [
        r#"<b><a href="https://e.example/a*b">x</a></b>"#,
        r#"<i><a href="https://e.example/a*b">x</a></i>"#,
        r#"<s><a href="https://e.example/a~~b">x</a></s>"#,
    ] {
        let d = Document::from_html(h);
        let again = doc(&d.to_source());
        let link = |d: &Document| d.to_source().contains("](https://e.example/");
        assert!(link(&again), "{h}: {}", d.to_source());
        assert!(
            again.to_plain().starts_with("x (https://e.example/a"),
            "{h}"
        );
        assert_eq!(again.to_source(), d.to_source(), "{h}");
        assert_eq!(doc(&again.to_source()), again, "{h}");
    }
}

#[test]
fn a_mention_is_a_unit_for_marks() {
    let m = |start, len| Mention {
        start,
        len,
        account_or_user_id: AccountId("u".into()),
    };
    // `@a**b` is one person; its `**` closes nothing.
    let d = Document::parse("**hi @a**b c**", &[m(5, 5)], false);
    let mut texts = Vec::new();
    fn walk(i: &[Inline], out: &mut Vec<String>) {
        for n in i {
            match n {
                Inline::Mention { text, .. } => out.push(text.clone()),
                Inline::Bold(x) | Inline::Italic(x) => walk(x, out),
                _ => {}
            }
        }
    }
    for b in &d.blocks {
        if let Block::Line(l) = b {
            walk(l, &mut texts);
        }
    }
    assert_eq!(texts, vec!["@a**b".to_string()]);
    assert_eq!(d.to_plain(), "hi @a**b c");
    // The same for a link label and for emphasis opened before it.
    let d = Document::parse("*x @a*b* y*", &[m(3, 5)], false);
    assert_eq!(d.to_plain(), "x @a*b* y");
    let d = Document::parse("[x @a]b](https://e.example/)", &[m(3, 4)], false);
    assert_eq!(d.to_plain(), "x @a]b (https://e.example/)");
}

#[test]
fn addresses_with_odd_hosts_are_no_links() {
    for bad in [
        "https://\u{430}pple.com/",
        "https://\u{ff41}pple.com/",
        "http://a.b:99999999/",
        "http://a.b:65536/",
        "http://a.b:x/",
        "http://a..b/",
        "http://-.-/",
        "http://.a/",
        "https://a.b-/",
        "mailto:a@b.example?bcc=x@y.example",
        "mailto:?bcc=x@y.example&body=z",
    ] {
        assert!(safe_link(bad).is_none(), "{bad}");
    }
    for good in [
        "https://example.com",
        "https://example.com./a",
        "http://a-b.example:8080/x?y=z#w",
        "http://localhost:1/",
        "http://127.0.0.1:65535/",
        "http://[::1]:8080/a",
        "http://[2001:db8::1]/",
        "https://example.com/stra\u{df}e",
        "mailto:a@b.example",
    ] {
        assert!(safe_link(good).is_some(), "{good}");
    }
}
