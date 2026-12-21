#![no_main]
//! The rich text model of the protocol (`richtext`): the composer syntax, the HTML reader
//! of incoming messages, the degradation for a service and the writers. Any text, any
//! mention ranges and capability sets. Nothing may panic, every link of a document passes
//! the address check, a degraded document holds nothing the service cannot show, and the
//! HTML written never holds a script or a frame, and every address in it is `http`, `https`
//! or `mailto`.
use libfuzzer_sys::fuzz_target;
use whinchat_protocol::richtext::{Block, Dialect, Document, Inline, MAX_HTML_BYTES, safe_link};
use whinchat_protocol::{AccountId, Mention, RichText};

fn links_ok(list: &[Inline]) {
    for i in list {
        match i {
            Inline::Link { url, label } => {
                assert!(safe_link(url).is_some(), "{url:?}");
                links_ok(label);
            }
            Inline::Bold(x) | Inline::Italic(x) | Inline::Underline(x) | Inline::Strike(x) => {
                links_ok(x);
            }
            Inline::Color { inner, .. } => links_ok(inner),
            Inline::Text(_) | Inline::Mention { .. } | Inline::Code(_) => {}
        }
    }
}

fn doc_ok(doc: &Document) {
    for b in &doc.blocks {
        match b {
            Block::Line(i) | Block::Heading { text: i, .. } => links_ok(i),
            Block::Quote(lines) => lines.iter().for_each(|l| links_ok(l)),
            Block::List { items, .. } => items.iter().for_each(|l| links_ok(l)),
            Block::Code(_) => {}
        }
    }
}

fn html_ok(html: &str) {
    // Text is escaped, so a tag name in the output is a tag the writer made.
    let lower = html.to_ascii_lowercase();
    assert!(!lower.contains("<script") && !lower.contains("<iframe"), "{html}");
    // Every address in a tag is one of the three allowed kinds (a `<` in text is escaped, so
    // each one starts a tag).
    for tag in lower.split('<').skip(1) {
        let tag = tag.split('>').next().unwrap_or("");
        // The writer makes one `href` per tag, first in the tag.
        if let Some((_, rest)) = tag.split_once("href=\"") {
            let url = rest.rsplit_once('"').map_or(rest, |(u, _)| u);
            assert!(
                ["http://", "https://", "mailto:"]
                    .iter()
                    .any(|p| url.starts_with(p)),
                "{html}"
            );
        }
    }
}

fn caps_of(bits: u16) -> RichText {
    let b = |n: u16| bits & (1 << n) != 0;
    RichText {
        bold: b(0),
        italic: b(1),
        underline: b(2),
        strike: b(3),
        code: b(4),
        code_block: b(5),
        quote: b(6),
        lists: b(7),
        links: b(8),
        color: b(9),
        headings: b(10),
    }
}

fuzz_target!(|data: &[u8]| {
    // Six bytes: the capabilities, the flags and one mention range; the rest is the text.
    let (head, rest) = data.split_at(data.len().min(6));
    let Some(text) = whinchat_fuzz::text(rest) else {
        return;
    };
    let byte = |n: usize| head.get(n).copied().unwrap_or(0);
    let caps = caps_of(u16::from(byte(0)) | (u16::from(byte(1)) << 8));
    let mentions = [Mention {
        start: usize::from(byte(2)),
        len: usize::from(byte(3)),
        account_or_user_id: AccountId("u".into()),
    }];

    // The composer syntax.
    let doc = Document::parse(text, &mentions, byte(4) & 1 == 1);
    doc_ok(&doc);
    let _ = doc.to_plain();
    let _ = doc.is_blank();
    let (degraded, lost) = doc.degrade(&caps);
    doc_ok(&degraded);
    for l in degraded.used() {
        assert!(l.kind.supported(&caps), "{:?} survived", l.kind);
    }
    assert!(lost.iter().all(|l| l.count > 0));
    // What goes out is the same text, with the marks of the lost kinds as plain characters.
    let _ = degraded.flat(true);
    let _ = degraded.flat(false);
    for dialect in [Dialect::Matrix, Dialect::Teams] {
        html_ok(&degraded.to_html(dialect, &mut |t, _, out| out.push_str(&t.replace(['<', '>'], ""))));
    }
    // Its source form parses again.
    let again = Document::parse(&doc.to_source(), &[], false);
    doc_ok(&again);

    // The HTML reader: whatever the text is, as markup from outside.
    let read = Document::from_html(text);
    doc_ok(&read);
    let _ = read.to_plain();
    // Reading markup does not multiply it: a link or a mark over many lines is written once
    // (up to a budget), so the source stays near the size of the markup.
    let source = read.to_source();
    assert!(source.len() <= 3 * text.len().min(MAX_HTML_BYTES) + 64 * 1024, "{}", source.len());
    let _ = Document::parse(&source, &[], false);
    html_ok(&read.to_html(Dialect::Matrix, &mut |_, _, _| {}));
});
