//! What leaves the composer: the typed source text, parsed, reduced to what the
//! backend of the conversation shows, as the `OutgoingMessage` it gets, and the preview
//! and the notice the composer shows before sending.
//!
//! The syntax is documented in `docs/formatting.md`. Whatever a backend cannot show
//! is plain text with its marks visible, never dropped (`Document::degrade`).

use serde_json::json;
use whinchat_ipc::wire::MAX_NESTED_ITEMS;
use whinchat_protocol::richtext::{Document, Lost};
use whinchat_protocol::{Mention, MessageId, OutgoingMessage, RichText};

use super::markdown;

/// The message for a backend with `caps`: `text` is the plain text of what is sent (the
/// fallback of every backend), `format` the document when the backend takes formatting
/// and the text has any, and the mentions count characters of `text`. `mentions` count
/// characters of `source`.
pub fn outgoing(
    source: &str,
    mentions: &[Mention],
    reply_to: Option<MessageId>,
    caps: &RichText,
) -> (OutgoingMessage, Vec<Lost>) {
    let (doc, lost) = Document::parse(source, mentions, false).degrade(caps);
    let flat = doc.flat(true);
    // A document larger than one frame may hold (a pasted log with a mark in it) would be
    // refused: it goes as plain text with its marks visible.
    if caps.any() && doc.node_count() + flat.mentions.len() > MAX_NESTED_ITEMS {
        return outgoing(source, mentions, reply_to, &RichText::default());
    }
    // A text with nothing to format goes as the plain text it is.
    let format = (caps.any() && !doc.used().is_empty()).then_some(doc);
    (
        OutgoingMessage {
            text: flat.text,
            reply_to,
            mentions: flat.mentions,
            format,
        },
        lost,
    )
}

/// `{"html","plain","lost":[{"kind","count"}]}` for the composer's preview: the message as the
/// backend will get it (rendered from the reduced document, so a lost mark shows as the
/// text it becomes) and what that costs. `lost` is empty when nothing changes.
pub fn preview_json(source: &str, caps: &RichText) -> String {
    let (doc, lost) = Document::parse(source, &[], false).degrade(caps);
    let shown = markdown::render_document(&doc);
    json!({
        "html": shown.html,
        "plain": shown.plain,
        "lost": lost.iter().map(|l| json!({"kind": l.kind.name(), "count": l.count})).collect::<Vec<_>>(),
        "formatted": !doc.used().is_empty(),
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::AccountId;

    fn all() -> RichText {
        RichText::all()
    }

    #[test]
    fn plain_text_stays_plain_for_every_backend() {
        for caps in [RichText::default(), all()] {
            let (m, lost) = outgoing("hello there", &[], None, &caps);
            assert_eq!(m.text, "hello there");
            assert_eq!(m.format, None);
            assert!(lost.is_empty());
        }
    }

    #[test]
    fn a_backslash_before_plain_text_goes_out_unchanged() {
        for caps in [RichText::default(), all()] {
            let (m, lost) = outgoing(r"\\server\share \(a\|b\) C:\x", &[], None, &caps);
            assert_eq!(m.text, r"\\server\share \(a\|b\) C:\x");
            assert!(lost.is_empty());
        }
    }

    #[test]
    fn a_backend_with_formatting_gets_the_document_and_the_plain_fallback() {
        let (m, lost) = outgoing("**bold** and <u>u</u>", &[], None, &all());
        assert_eq!(m.text, "bold and u");
        assert!(m.format.is_some());
        assert!(lost.is_empty());
    }

    #[test]
    fn what_a_backend_cannot_show_becomes_text_and_is_reported() {
        let caps = RichText {
            bold: true,
            ..RichText::default()
        };
        let (m, lost) = outgoing("**b** ~~s~~ {color:red}c{/color}", &[], None, &caps);
        assert_eq!(m.text, "b ~~s~~ c");
        let names: Vec<_> = lost.iter().map(|l| l.kind.name()).collect();
        assert_eq!(names, ["strike", "color"]);
        // A backend with no formatting at all gets the marks as text and no document.
        let (m, lost) = outgoing("**b** ~~s~~", &[], None, &RichText::default());
        assert_eq!(
            (m.text.as_str(), m.format.is_some()),
            ("**b** ~~s~~", false)
        );
        assert_eq!(lost.len(), 2);
    }

    #[test]
    fn a_document_larger_than_one_frame_goes_as_plain_text() {
        let source = format!("**log**\n{}", "1\n".repeat(MAX_NESTED_ITEMS));
        assert!(Document::parse(&source, &[], false).node_count() > MAX_NESTED_ITEMS);
        let (m, _) = outgoing(&source, &[], None, &all());
        assert_eq!(m.format, None);
        assert!(m.text.starts_with("**log**\n1\n"));
    }

    #[test]
    fn mentions_follow_their_text() {
        // "Hi **@Zoe**, ok": the mention is inside the bold span; its range moves with the marks.
        let m = [Mention {
            start: 5,
            len: 4,
            account_or_user_id: AccountId("u".into()),
        }];
        let (out, _) = outgoing("Hi **@Zoe**, ok", &m, None, &all());
        assert_eq!(out.text, "Hi @Zoe, ok");
        assert_eq!(out.mentions.len(), 1);
        assert_eq!((out.mentions[0].start, out.mentions[0].len), (3, 4));
        let (out, _) = outgoing("Hi **@Zoe**, ok", &m, None, &RichText::default());
        assert_eq!(out.text, "Hi **@Zoe**, ok");
        assert_eq!((out.mentions[0].start, out.mentions[0].len), (5, 4));
    }

    #[test]
    fn the_preview_shows_the_reduced_text_and_the_loss() {
        let caps = RichText {
            bold: true,
            ..RichText::default()
        };
        let v: serde_json::Value =
            serde_json::from_str(&preview_json("**b** ~~s~~", &caps)).unwrap();
        assert_eq!(v["html"], "<b>b</b> ~~s~~");
        assert_eq!(v["lost"][0]["kind"], "strike");
        assert_eq!(v["formatted"], true);
        let v: serde_json::Value = serde_json::from_str(&preview_json("plain", &caps)).unwrap();
        assert_eq!(v["lost"].as_array().map(Vec::len), Some(0));
        assert_eq!(v["formatted"], false);
    }

    /// `FormatBar.qml` repeats the palette for its swatches; it must be the protocol's.
    #[test]
    fn the_swatches_of_the_bar_are_the_palette() {
        let qml = include_str!("../../qml/FormatBar.qml");
        for c in whinchat_protocol::richtext::Color::ALL {
            let entry = format!("{{ name: \"{}\", hex: \"{}\" }}", c.name(), c.hex());
            assert!(qml.contains(&entry), "{entry} is missing in FormatBar.qml");
        }
        assert_eq!(qml.matches("hex: \"#").count(), 8);
    }

    #[test]
    fn hostile_text_gives_a_message_with_safe_links_only() {
        let hostile = [
            "[x](javascript:alert(1)) [y](data:text/html;base64,AAAA) <script>x</script>",
            "{color:url(javascript:1)}x{/color} {color:#ff0000}y{/color}",
            "[a](http://u:p@example.invalid/) [b](https://example.invalid/\u{202e}x)",
            &"**".repeat(5000),
            &"[".repeat(5000),
            &format!("{}x{}", "<u>".repeat(3000), "</u>".repeat(3000)),
        ];
        for text in hostile {
            let (m, _) = outgoing(text, &[], None, &all());
            if let Some(doc) = &m.format {
                let source = doc.to_source();
                assert!(!source.contains("javascript:"), "{source}");
                assert!(!source.contains("data:text"), "{source}");
            }
            let v = preview_json(text, &all());
            assert!(!v.to_ascii_lowercase().contains("href=\"javascript"), "{v}");
        }
    }
}
