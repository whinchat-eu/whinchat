// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Formatting of Matrix messages: the `org.matrix.custom.html` body of an outgoing
//! message (with the plain text in `body` as the specification asks), and the text of an
//! incoming one.
//!
//! Incoming HTML goes through the allowlist reader of `whinchat_protocol::richtext`
//! (`Document::from_html`): a tag or attribute it does not know is dropped, links keep
//! only `http`, `https` and `mailto` addresses, colours become the nearest of the fixed
//! palette. The message text of the interface is the source syntax of the result.

use serde_json::{Value, json};
use whinchat_protocol::richtext::{Dialect, Document, MAX_HTML_BYTES};
use whinchat_protocol::{Error, ErrorKind, OutgoingMessage, Result};

/// The format name of Matrix's HTML subset.
pub const HTML_FORMAT: &str = "org.matrix.custom.html";
/// The most bytes of `formatted_body` sent; a message with more is refused.
const MAX_FORMATTED_BYTES: usize = 24 * 1024;
/// The prefix of the address a person's "pill" links to.
const PILL: &str = "https://matrix.to/#/";

fn escape_attr(t: &str) -> String {
    t.chars()
        .filter(|c| !c.is_control())
        .flat_map(|c| match c {
            '&' => "&amp;".chars().collect::<Vec<_>>(),
            '<' => "&lt;".chars().collect(),
            '>' => "&gt;".chars().collect(),
            '"' => "&quot;".chars().collect(),
            c => vec![c],
        })
        .collect()
}

/// The `formatted_body` of a message: `None` without formatting. Formatting that does not fit
/// is an error and not a message that goes out without it (`~~no~~ yes` would read "no yes").
pub fn formatted_body(msg: &OutgoingMessage) -> Result<Option<String>> {
    let Some(doc) = msg.format.as_ref() else {
        return Ok(None);
    };
    let html = doc.to_html(Dialect::Matrix, &mut |text, id, out| {
        // A mention is a link to the person, as the clients write it.
        out.push_str("<a href=\"");
        out.push_str(PILL);
        out.push_str(&escape_attr(id));
        out.push_str("\">");
        out.push_str(&escape_attr(text));
        out.push_str("</a>");
    });
    if html.len() > MAX_FORMATTED_BYTES {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "The message has too much formatting",
        ));
    }
    Ok((!html.is_empty()).then_some(html))
}

/// Adds `format` and `formatted_body` to `content` when `msg` has formatting.
pub fn apply(content: &mut Value, msg: &OutgoingMessage) -> Result<()> {
    if let Some(html) = formatted_body(msg)? {
        content["format"] = json!(HTML_FORMAT);
        content["formatted_body"] = json!(html);
    }
    Ok(())
}

/// The text of an event's `content` as the interface shows it: the source syntax of the
/// HTML body when it has one that reads to something and uses formatting, else the plain
/// `body`.
#[must_use]
pub fn text_of(content: &Value) -> Option<String> {
    let plain = content.get("body").and_then(Value::as_str);
    let html = (content.get("format").and_then(Value::as_str) == Some(HTML_FORMAT))
        .then(|| content.get("formatted_body").and_then(Value::as_str))
        .flatten()
        .filter(|h| h.len() <= MAX_HTML_BYTES);
    if let Some(html) = html {
        // The pill of a mention is its text, not a link to a person's page.
        let doc = Document::from_html(html).unlink(&|u| u.starts_with(PILL));
        // A body without any formatting is shown as the sender wrote it.
        if !doc.is_blank() && (plain.is_none() || !doc.used().is_empty()) {
            return Some(doc.to_source());
        }
    }
    plain.map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::richtext::Document;

    fn rich(source: &str) -> OutgoingMessage {
        let doc = Document::parse(source, &[], false);
        OutgoingMessage {
            text: doc.to_plain(),
            format: Some(doc),
            ..OutgoingMessage::default()
        }
    }

    #[test]
    fn formatting_goes_out_as_custom_html_with_a_plain_body() {
        let msg = rich("**b** ~~s~~ {color:red}c{/color}\n- a");
        let mut c = json!({ "msgtype": "m.text", "body": msg.text });
        apply(&mut c, &msg).unwrap();
        assert_eq!(c["format"], HTML_FORMAT);
        assert_eq!(
            c["formatted_body"],
            "<strong>b</strong> <del>s</del> <span data-mx-color=\"#d13438\">c</span><ul><li>a</li></ul>"
        );
        assert_eq!(c["body"], "b s c\n- a");
    }

    #[test]
    fn plain_text_has_no_html_part() {
        let msg = OutgoingMessage {
            text: "hi".into(),
            ..OutgoingMessage::default()
        };
        let mut c = json!({ "body": "hi" });
        apply(&mut c, &msg).unwrap();
        assert!(c.get("formatted_body").is_none() && c.get("format").is_none());
    }

    #[test]
    fn an_oversized_html_part_is_refused_and_not_sent_without_formatting() {
        let msg = rich(&format!("**{}**", "x".repeat(MAX_FORMATTED_BYTES)));
        assert!(formatted_body(&msg).is_err());
        // Dense formatting needs few characters: the text is far below the limit.
        let msg = rich(&"**a** ".repeat(1400));
        assert!(msg.text.len() < MAX_FORMATTED_BYTES);
        assert!(formatted_body(&msg).is_err());
        assert!(crate::ops::message_content(&msg, false).is_err());
    }

    #[test]
    fn a_mention_is_a_pill() {
        use whinchat_protocol::{AccountId, Mention};
        let m = [Mention {
            start: 0,
            len: 4,
            account_or_user_id: AccountId("@bo\"b:example.invalid".into()),
        }];
        let doc = Document::parse("@Bob **hi**", &m, false);
        let msg = OutgoingMessage {
            format: Some(doc),
            ..OutgoingMessage::default()
        };
        let html = formatted_body(&msg).unwrap().unwrap();
        assert!(
            html.starts_with(
                "<a href=\"https://matrix.to/#/@bo&quot;b:example.invalid\">@Bob</a> "
            ),
            "{html}"
        );
    }

    #[test]
    fn incoming_html_becomes_source_and_hostile_parts_are_dropped() {
        let c = json!({
            "body": "plain fallback",
            "format": HTML_FORMAT,
            "formatted_body": "<mx-reply><blockquote>old</blockquote></mx-reply><b>bold</b> <a href=\"https://matrix.to/#/@a:example.invalid\">@A</a> <a href=\"javascript:alert(1)\">x</a><script>alert(1)</script><font data-mx-color=\"#00ff00\">g</font><img src=\"mxc://x/y\">",
        });
        assert_eq!(text_of(&c).unwrap(), "**bold** @A x{color:green}g{/color}");
        // Another format, or nothing readable in the HTML: the plain body.
        let c = json!({ "body": "b", "format": "other", "formatted_body": "<b>x</b>" });
        assert_eq!(text_of(&c).unwrap(), "b");
        let c =
            json!({ "body": "b", "format": HTML_FORMAT, "formatted_body": "<script>x</script>" });
        assert_eq!(text_of(&c).unwrap(), "b");
        assert_eq!(text_of(&json!({})), None);
    }
}
