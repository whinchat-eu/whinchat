// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Formatting of Mattermost messages. Mattermost writes its messages in Markdown, so a
//! formatted message goes out as the Markdown of its document (what the service does not show
//! has been reduced to plain text before, `Document::degrade`), and a mention is `@username`.

use std::collections::HashMap;

use whinchat_protocol::{Error, ErrorKind, Mention, OutgoingMessage, Result, RichText};

/// What Mattermost shows of the formatting.
pub const RICH_TEXT: RichText = RichText {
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
    headings: true,
};

const MAX_MENTIONS: usize = 100;
/// The longest post the server takes (characters; its own limit is 16 383).
pub const MAX_POST_CHARS: usize = 16_000;

fn invalid(t: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, t.to_string())
}

/// The ids of the people a message mentions (to look their user names up before writing).
pub fn mentioned(msg: &OutgoingMessage) -> Vec<String> {
    let mut ids: Vec<String> = msg
        .mentions
        .iter()
        .map(|m| m.account_or_user_id.0.clone())
        .collect();
    if let Some(doc) = &msg.format {
        doc.to_source_with(&mut |_, id| {
            ids.push(id.to_string());
            String::new()
        });
    }
    ids.sort();
    ids.dedup();
    ids.truncate(MAX_MENTIONS + 1);
    ids
}

/// The text with each mention's range replaced by `@username`. Ranges count scalar values;
/// they must lie in the text and not overlap.
fn wire_text(
    text: &str,
    mentions: &[Mention],
    name_of: &HashMap<String, String>,
) -> Result<String> {
    if mentions.len() > MAX_MENTIONS {
        return Err(invalid("Too many mentions in one message"));
    }
    let chars: Vec<char> = text.chars().collect();
    let mut order: Vec<&Mention> = mentions.iter().collect();
    order.sort_by_key(|m| m.start);
    let mut out = String::with_capacity(text.len() + 16 * order.len());
    let mut at = 0usize;
    for m in order {
        let end = m
            .start
            .checked_add(m.len)
            .filter(|e| m.len > 0 && *e <= chars.len())
            .ok_or_else(|| invalid("A mention does not lie inside the text"))?;
        if m.start < at {
            return Err(invalid("Two mentions overlap"));
        }
        let user = name_of
            .get(&m.account_or_user_id.0)
            .ok_or_else(|| invalid("A mention names no valid person"))?;
        out.extend(&chars[at..m.start]);
        out.push('@');
        out.push_str(user);
        at = end;
    }
    out.extend(&chars[at..]);
    Ok(out)
}

/// The text to send for `msg`. `name_of` maps the user ids of its mentions to user names.
pub fn wire_message(msg: &OutgoingMessage, name_of: &HashMap<String, String>) -> Result<String> {
    let text = match &msg.format {
        None => wire_text(&msg.text, &msg.mentions, name_of)?,
        Some(doc) => {
            let mut people = 0usize;
            let mut bad = None;
            let out = doc.to_source_with(&mut |_, id| {
                people += 1;
                match name_of.get(id) {
                    Some(u) if people <= MAX_MENTIONS => format!("@{u}"),
                    Some(_) => {
                        bad = Some("Too many mentions in one message");
                        String::new()
                    }
                    None => {
                        bad = Some("A mention names no valid person");
                        String::new()
                    }
                }
            });
            if let Some(why) = bad {
                return Err(invalid(why));
            }
            out
        }
    };
    if text.chars().count() > MAX_POST_CHARS {
        return Err(invalid("The message is too long for the server"));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::AccountId;
    use whinchat_protocol::richtext::Document;

    fn msg(source: &str, mentions: &[Mention]) -> OutgoingMessage {
        let (doc, _) = Document::parse(source, mentions, false).degrade(&RICH_TEXT);
        let flat = doc.flat(true);
        OutgoingMessage {
            text: flat.text,
            mentions: flat.mentions,
            format: Some(doc),
            ..OutgoingMessage::default()
        }
    }

    fn people() -> (Vec<Mention>, HashMap<String, String>) {
        (
            vec![Mention {
                start: 0,
                len: 4,
                account_or_user_id: AccountId("u2".into()),
            }],
            HashMap::from([("u2".to_string(), "bob".to_string())]),
        )
    }

    #[test]
    fn formatting_goes_out_as_markdown() {
        let m = msg(
            "**b** *i* ~~s~~ `c` [l](https://example.invalid/a)\n- a\n1. x\n> q\n```\ncode\n```\n# h",
            &[],
        );
        assert_eq!(
            wire_message(&m, &HashMap::new()).unwrap(),
            "**b** *i* ~~s~~ `c` [l](https://example.invalid/a)\n- a\n1. x\n> q\n```\ncode\n```\n# h"
        );
    }

    #[test]
    fn what_the_server_does_not_show_is_plain_text_before_it_gets_here() {
        let m = msg("<u>u</u> {color:red}c{/color}", &[]);
        assert_eq!(wire_message(&m, &HashMap::new()).unwrap(), "u c");
    }

    #[test]
    fn a_mention_is_at_username_with_and_without_formatting() {
        let (mentions, names) = people();
        let formatted = msg("@Bob **hi**", &mentions);
        assert_eq!(mentioned(&formatted), ["u2"]);
        assert_eq!(wire_message(&formatted, &names).unwrap(), "@bob **hi**");
        let plain = OutgoingMessage {
            text: "@Bob hi".into(),
            mentions,
            ..OutgoingMessage::default()
        };
        assert_eq!(wire_message(&plain, &names).unwrap(), "@bob hi");
        assert!(wire_message(&plain, &HashMap::new()).is_err());
    }

    #[test]
    fn bad_ranges_and_long_messages_are_refused() {
        let names = people().1;
        let mut m = OutgoingMessage {
            text: "@Bob hi".into(),
            ..OutgoingMessage::default()
        };
        m.mentions = vec![Mention {
            start: 5,
            len: 9,
            account_or_user_id: AccountId("u2".into()),
        }];
        assert!(wire_message(&m, &names).is_err());
        let a = Mention {
            start: 0,
            len: 3,
            account_or_user_id: AccountId("u2".into()),
        };
        let b = Mention {
            start: 2,
            len: 2,
            ..a.clone()
        };
        m.mentions = vec![a, b];
        assert!(wire_message(&m, &names).is_err());
        let long = OutgoingMessage {
            text: "x".repeat(MAX_POST_CHARS + 1),
            ..OutgoingMessage::default()
        };
        assert!(wire_message(&long, &HashMap::new()).is_err());
    }
}
