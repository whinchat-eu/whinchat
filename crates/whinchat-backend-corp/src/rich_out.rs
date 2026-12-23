// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Formatting of Teams messages, both ways.
//!
//! Outgoing: [`compose_message`] writes the formatted document of an
//! `OutgoingMessage` as Teams chat HTML (`b`, `i`, `u`, `s`, `code`, `pre`, `blockquote`,
//! lists, `h1` to `h3`, links, `span style="color:#rrggbb"` with the palette's colours) and
//! passes it through the allowlist sanitizer (`html_safe`) before it is sent; the mentions
//! become Teams' own spans afterwards. A message without formatting is composed as
//! before (`teams_mentions::compose`).
//!
//! Incoming: [`display_text`] is the text of a message as the interface shows it: the
//! source syntax of the sanitized HTML when the message has formatting, else its plain
//! text unchanged.

use whinchat_protocol::OutgoingMessage;
use whinchat_protocol::richtext::{Dialect, Document};

use crate::html_safe;
use crate::teams_mentions::{
    ComposeError, Composed, MAX_HTML_BYTES, MAX_MENTIONS, compose, valid_id,
};

/// The text of a message as the interface shows it. `html` is the message's HTML (the
/// sanitized one is fine), `plain` its text. Without formatting the plain text is kept
/// exactly as it is, so what was shown before is shown still.
#[must_use]
pub fn display_text(html: &str, plain: &str) -> String {
    let plain = plain.trim();
    if html.is_empty() {
        return plain.to_string();
    }
    let doc = Document::from_html(html);
    if doc.is_blank() || doc.used().is_empty() {
        return plain.to_string();
    }
    doc.to_source()
}

/// The body of `msg` for the chat service: its formatting when it has any, else its text
/// and mentions as `compose` does.
pub fn compose_message(msg: &OutgoingMessage) -> Result<Composed, ComposeError> {
    let Some(doc) = &msg.format else {
        return compose(&msg.text, &msg.mentions);
    };
    let mut people: Vec<(String, String)> = Vec::new();
    // A mention is a private-use placeholder while the HTML is sanitized.
    let html = doc.to_html(Dialect::Teams, &mut |text, id, out| {
        out.push('\u{e000}');
        out.push_str(&people.len().to_string());
        out.push('\u{e001}');
        people.push((text.to_string(), id.to_string()));
    });
    if people.len() > MAX_MENTIONS {
        return Err(ComposeError::TooManyMentions);
    }
    let html = html_safe::sanitize(&html);
    let mut out = String::with_capacity(html.len() + 64 * people.len());
    let mut listed = Vec::with_capacity(people.len());
    let mut rest = html.as_str();
    while let Some(open) = rest.find('\u{e000}') {
        out.push_str(&rest[..open]);
        let after = &rest[open + '\u{e000}'.len_utf8()..];
        let close = after.find('\u{e001}').ok_or(ComposeError::BadId)?;
        let n: usize = after[..close].parse().map_err(|_| ComposeError::BadId)?;
        let (text, id) = people.get(n).ok_or(ComposeError::BadId)?;
        if !valid_id(id) {
            return Err(ComposeError::BadId);
        }
        // The `@` the person typed stays outside: Teams' span holds the name.
        let name = text.strip_prefix('@').unwrap_or(text);
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        if name.trim().is_empty() {
            return Err(ComposeError::EmptyName);
        }
        if name.len() != text.len() {
            out.push('@');
        }
        out.push_str("<span itemtype=\"http://schema.skype.com/Mention\" itemscope=\"\" itemid=\"");
        out.push_str(&n.to_string());
        out.push_str("\">");
        out.push_str(&crate::api::chat::html_escape(&name));
        out.push_str("</span>");
        listed.push(serde_json::json!({
            "@type": "http://schema.skype.com/Mention",
            "itemid": n.to_string(),
            "mri": id,
            "mentionType": "person",
            "displayName": name,
        }));
        rest = &after[close + '\u{e001}'.len_utf8()..];
    }
    out.push_str(rest);
    if out.len() > MAX_HTML_BYTES {
        return Err(ComposeError::TooLong);
    }
    Ok(Composed {
        html: out,
        property: serde_json::Value::Array(listed).to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::richtext::Document;
    use whinchat_protocol::{AccountId, Mention};

    fn msg(source: &str, mentions: &[Mention]) -> OutgoingMessage {
        let doc = Document::parse(source, mentions, false);
        let flat = doc.flat(true);
        OutgoingMessage {
            text: flat.text,
            mentions: flat.mentions,
            format: Some(doc),
            ..OutgoingMessage::default()
        }
    }

    #[test]
    fn formatting_is_written_as_teams_html_through_the_sanitizer() {
        let c = compose_message(&msg(
            "**b** *i* <u>u</u> ~~s~~ `c` {color:blue}x{/color} [l](https://example.invalid/a)\n- a\n- b\n> q\n# h",
            &[],
        ))
        .unwrap();
        assert_eq!(
            c.html,
            "<p><b>b</b> <i>i</i> <u>u</u> <s>s</s> <code>c</code> <span style=\"color:#0063b1\">x</span> <a href=\"https://example.invalid/a\">l</a></p><ul><li>a</li><li>b</li></ul><blockquote>q</blockquote><h1>h</h1>"
        );
        assert_eq!(c.property, "[]");
        // What the sanitizer keeps is what was written.
        assert_eq!(html_safe::sanitize(&c.html), c.html);
    }

    #[test]
    fn a_message_without_formatting_is_composed_as_before() {
        let plain = OutgoingMessage {
            text: "a < b\nc".into(),
            ..OutgoingMessage::default()
        };
        assert_eq!(compose_message(&plain), compose("a < b\nc", &[]));
    }

    #[test]
    fn mentions_become_teams_spans_inside_the_formatting() {
        let m = [Mention {
            start: 0,
            len: 4,
            account_or_user_id: AccountId("8:orgid:abc".into()),
        }];
        let c = compose_message(&msg("@Bob **hi** <b>", &m)).unwrap();
        assert_eq!(
            c.html,
            "<p>@<span itemtype=\"http://schema.skype.com/Mention\" itemscope=\"\" itemid=\"0\">Bob</span> <b>hi</b> &lt;b&gt;</p>"
        );
        let prop: serde_json::Value = serde_json::from_str(&c.property).unwrap();
        assert_eq!(prop[0]["mri"], "8:orgid:abc");
        assert_eq!(prop[0]["displayName"], "Bob");
        let bad = [Mention {
            account_or_user_id: AccountId("x\"y".into()),
            ..m[0].clone()
        }];
        assert_eq!(
            compose_message(&msg("@Bob **hi**", &bad)),
            Err(ComposeError::BadId)
        );
    }

    #[test]
    fn text_cannot_become_markup_or_a_placeholder() {
        let hostile = "**<script>alert(1)</script>** \u{e000}0\u{e001} <img src=x onerror=y>";
        let c = compose_message(&msg(hostile, &[])).unwrap();
        assert!(
            !c.html.contains("<script") && !c.html.contains("<img"),
            "{}",
            c.html
        );
        assert!(!c.html.contains('\u{e000}') && !c.html.contains('\u{e001}'));
    }

    #[test]
    fn incoming_formatting_is_source_and_plain_messages_are_unchanged() {
        assert_eq!(
            display_text("<p>hi <b>there</b></p>", "hi there"),
            "hi **there**"
        );
        // No formatting: the text exactly as before, whatever characters it has.
        assert_eq!(
            display_text("<p>2 * 3 _x_ snake_case</p>", "2 * 3 _x_ snake_case"),
            "2 * 3 _x_ snake_case"
        );
        assert_eq!(display_text("", " text "), "text");
        assert_eq!(display_text("<script>x</script>", "t"), "t");
    }

    /// A received table never reaches Qt as a table: the message becomes source text, so a
    /// grid of 5001 x 5000 slots that fits the cell budget of `html_safe` (one row of five
    /// `colspan=1000` cells and 5000 rows of one cell) is no layout work (P3 audit no. 17).
    #[test]
    fn a_received_table_with_a_huge_grid_becomes_text() {
        let html = format!(
            "<table><tr>{}</tr>{}</table>",
            "<td colspan=\"1000\"><b>w</b></td>".repeat(5),
            "<tr><td>x</td></tr>".repeat(5000)
        );
        let shown = display_text(&html, "plain");
        assert!(
            !shown.contains('<'),
            "no markup: {}",
            &shown[..80.min(shown.len())]
        );
        assert!(shown.contains("**w**") && shown.matches('x').count() == 5000);
        assert!(shown.len() < html.len() / 2, "{}", shown.len());
    }
}
