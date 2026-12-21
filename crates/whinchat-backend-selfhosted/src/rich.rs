// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Formatting of Talk messages. Talk reads Markdown in the text of a message (bold,
//! italic, strike-through, code and code blocks, quotes, lists, links), so a formatted
//! message goes out as the Markdown of its document: what Talk does not show (underline,
//! colour, headings) has been reduced to plain text before (`Document::degrade`), and a
//! mention is Talk's `@"<user id>"`.

use whinchat_protocol::{Error, ErrorKind, OutgoingMessage, Result, RichText};

use crate::actions::{valid_user_id, wire_text};

/// What Talk shows of the formatting.
pub const TALK_RICH_TEXT: RichText = RichText {
    bold: true,
    italic: true,
    underline: false,
    strike: true,
    code: true,
    code_block: true,
    quote: true,
    lists: true,
    links: true,
    color: false,
    headings: false,
};

const MAX_MENTIONS: usize = 100;

/// The text to send for `msg`: its Markdown when it has formatting, else the text with its
/// mentions as `wire_text` writes them.
pub fn wire_message(msg: &OutgoingMessage) -> Result<String> {
    let Some(doc) = &msg.format else {
        return wire_text(&msg.text, &msg.mentions);
    };
    let mut people = 0usize;
    let mut bad: Option<&'static str> = None;
    let out = doc.to_source_with(&mut |_, id| {
        people += 1;
        if people > MAX_MENTIONS {
            bad = Some("Too many mentions in one message");
        } else if !valid_user_id(id) {
            bad = Some("A mention names no valid person");
        }
        format!("@\"{id}\"")
    });
    match bad {
        Some(why) => Err(Error::new(ErrorKind::InvalidInput, why.to_string())),
        None => Ok(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::richtext::Document;
    use whinchat_protocol::{AccountId, Mention};

    fn msg(source: &str, mentions: &[Mention]) -> OutgoingMessage {
        let (doc, _) = Document::parse(source, mentions, false).degrade(&TALK_RICH_TEXT);
        let flat = doc.flat(true);
        OutgoingMessage {
            text: flat.text,
            mentions: flat.mentions,
            format: Some(doc),
            ..OutgoingMessage::default()
        }
    }

    #[test]
    fn formatting_goes_out_as_markdown() {
        let m = msg(
            "**b** *i* ~~s~~ `c` [l](https://example.invalid/a)\n- a\n1. x\n> q\n```\ncode\n```",
            &[],
        );
        assert_eq!(
            wire_message(&m).unwrap(),
            "**b** *i* ~~s~~ `c` [l](https://example.invalid/a)\n- a\n1. x\n> q\n```\ncode\n```"
        );
    }

    #[test]
    fn what_talk_does_not_show_is_plain_text_before_it_gets_here() {
        let m = msg("<u>u</u> {color:red}c{/color}\n# h", &[]);
        assert_eq!(wire_message(&m).unwrap(), "u c\n**h**");
    }

    #[test]
    fn mentions_are_talks_at_ids_inside_the_formatting() {
        let people = [Mention {
            start: 0,
            len: 4,
            account_or_user_id: AccountId("bob_1".into()),
        }];
        let m = msg("@Bob **hi**", &people);
        assert_eq!(wire_message(&m).unwrap(), "@\"bob_1\" **hi**");
        let bad = [Mention {
            account_or_user_id: AccountId("b\"ob".into()),
            ..people[0].clone()
        }];
        assert!(wire_message(&msg("@Bob **hi**", &bad)).is_err());
    }

    #[test]
    fn a_message_without_formatting_is_unchanged() {
        let m = OutgoingMessage {
            text: "a * b".into(),
            ..OutgoingMessage::default()
        };
        assert_eq!(wire_message(&m).unwrap(), "a * b");
    }
}
