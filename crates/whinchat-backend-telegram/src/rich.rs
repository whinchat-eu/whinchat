// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Formatting of Telegram messages as TDLib's `textEntity` objects, both ways.
//!
//! Outgoing: [`entities`] writes the spans of a document as `textEntityTypeBold`,
//! `Italic`, `Underline`, `Strikethrough`, `Code`, `Pre`, `BlockQuote` and `TextUrl` (offsets in
//! UTF-16 units, as Telegram counts), with the mentions as `MentionName`. Lists, headings
//! and colours are not offered: they have been written as plain text before
//! (`Document::degrade`).
//!
//! Incoming: [`source_of`] reads the entities of a text into the document model (the
//! allowlist: only the kinds above; every other entity, such as a link the text itself
//! carries, stays plain text) and writes its source syntax, which the interface shows.
//! Both are total: a bad offset, a huge text or a hostile entity list gives plain text.

use serde_json::{Value, json};
use whinchat_protocol::richtext::{Block, Document, Inline, Span, SpanKind, safe_link};
use whinchat_protocol::{AccountId, Mention, RichText};

use crate::decode::{MAX_MENTIONS, kind};

/// What Telegram shows of the formatting.
pub const TELEGRAM_RICH_TEXT: RichText = RichText {
    bold: true,
    italic: true,
    underline: true,
    strike: true,
    code: true,
    code_block: true,
    quote: true,
    lists: false,
    links: true,
    color: false,
    headings: false,
};

/// The most entities written or read for one message.
const MAX_ENTITIES: usize = 500;
/// The longest text whose entities are read, in characters.
const MAX_READ_CHARS: usize = 16 * 1024;
/// The longest source syntax read back, in bytes. Each run writes its link again, so a
/// long URL over many runs grows far past the text; above this the text stays plain and
/// a message keeps well below the frame limit of the IPC.
const MAX_SOURCE_BYTES: usize = 16 * MAX_READ_CHARS;

fn entity(offset: usize, length: usize, ty: Value) -> Value {
    json!({"@type": "textEntity", "offset": offset, "length": length, "type": ty})
}

/// Why a message with formatting is not sent.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// A mention is not a Telegram user or lies outside the text.
    Mention,
    /// More formatting than [`MAX_ENTITIES`]: the text would go out partly unformatted, and
    /// with the cut at the end of the list a mention could be lost, so it is refused.
    TooMuchFormatting,
}

/// The `formattedText` of a message with a document: its text without markup, the
/// formatting and the mentions as entities.
pub fn formatted(doc: &Document) -> Result<Value, Refused> {
    let flat = doc.flat(false);
    // UTF-16 offset of every character boundary.
    let mut units = Vec::with_capacity(flat.text.chars().count() + 1);
    let mut at = 0usize;
    units.push(0);
    for c in flat.text.chars() {
        at += c.len_utf16();
        units.push(at);
    }
    let range = |start: usize, len: usize| {
        let (a, b) = (*units.get(start)?, *units.get(start.checked_add(len)?)?);
        (b > a).then_some((a, b - a))
    };
    let mut list = Vec::new();
    for Span { start, len, kind } in &flat.spans {
        let ty = match kind {
            SpanKind::Bold => json!({"@type": "textEntityTypeBold"}),
            SpanKind::Italic => json!({"@type": "textEntityTypeItalic"}),
            SpanKind::Underline => json!({"@type": "textEntityTypeUnderline"}),
            SpanKind::Strike => json!({"@type": "textEntityTypeStrikethrough"}),
            SpanKind::Code => json!({"@type": "textEntityTypeCode"}),
            SpanKind::CodeBlock => json!({"@type": "textEntityTypePre"}),
            SpanKind::Quote => json!({"@type": "textEntityTypeBlockQuote"}),
            SpanKind::Link(url) => json!({"@type": "textEntityTypeTextUrl", "url": url}),
            // Not offered by Telegram: nothing to say about them.
            SpanKind::Color(_) | SpanKind::Heading(_) => continue,
        };
        if let Some((off, length)) = range(*start, *len) {
            list.push(entity(off, length, ty));
        }
    }
    if list.len() > MAX_ENTITIES {
        return Err(Refused::TooMuchFormatting);
    }
    if flat.mentions.len() > MAX_MENTIONS {
        return Err(Refused::Mention);
    }
    for m in &flat.mentions {
        let user: i64 = (m.account_or_user_id.0.parse().ok())
            .filter(|u| *u > 0)
            .ok_or(Refused::Mention)?;
        let (off, length) = range(m.start, m.len).ok_or(Refused::Mention)?;
        list.push(entity(
            off,
            length,
            json!({"@type": "textEntityTypeMentionName", "user_id": user}),
        ));
    }
    Ok(json!({"@type": "formattedText", "text": flat.text, "entities": list}))
}

#[derive(Clone, Copy, Default)]
struct Marks {
    bits: u8,
    link: u16,
    pre: bool,
    quote: bool,
}

const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const UNDERLINE: u8 = 4;
const STRIKE: u8 = 8;
const CODE: u8 = 16;

/// The source syntax of a `formattedText`'s text when its entities carry formatting;
/// `None` when they carry none (then the text is shown as it is).
pub fn source_of(text: &str, entities: &[Value]) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() || chars.len() > MAX_READ_CHARS || entities.is_empty() {
        return None;
    }
    // Character index of every UTF-16 offset (`usize::MAX` inside a surrogate pair).
    let mut at_unit: Vec<usize> = Vec::with_capacity(chars.len() * 2 + 1);
    for (i, c) in chars.iter().enumerate() {
        at_unit.push(i);
        if c.len_utf16() == 2 {
            at_unit.push(usize::MAX);
        }
    }
    at_unit.push(chars.len());
    let mut marks = vec![Marks::default(); chars.len()];
    let mut urls: Vec<String> = Vec::new();
    let mut any = false;
    for e in entities.iter().take(MAX_ENTITIES) {
        let (Some(off), Some(len)) = (e["offset"].as_u64(), e["length"].as_u64()) else {
            continue;
        };
        let (Ok(off), Ok(len)) = (usize::try_from(off), usize::try_from(len)) else {
            continue;
        };
        let (Some(&a), Some(&b)) = (at_unit.get(off), at_unit.get(off.saturating_add(len))) else {
            continue;
        };
        if a == usize::MAX || b == usize::MAX || b <= a {
            continue;
        }
        let t = &e["type"];
        let slots = &mut marks[a..b];
        match kind(t) {
            "textEntityTypeBold" => slots.iter_mut().for_each(|m| m.bits |= BOLD),
            "textEntityTypeItalic" => slots.iter_mut().for_each(|m| m.bits |= ITALIC),
            "textEntityTypeUnderline" => slots.iter_mut().for_each(|m| m.bits |= UNDERLINE),
            "textEntityTypeStrikethrough" => slots.iter_mut().for_each(|m| m.bits |= STRIKE),
            "textEntityTypeCode" => slots.iter_mut().for_each(|m| m.bits |= CODE),
            "textEntityTypePre" | "textEntityTypePreCode" => {
                for m in slots.iter_mut() {
                    m.pre = true;
                }
            }
            "textEntityTypeBlockQuote" | "textEntityTypeExpandableBlockQuote" => {
                for m in slots.iter_mut() {
                    m.quote = true;
                }
            }
            "textEntityTypeTextUrl" => {
                let Some(url) = t["url"].as_str().and_then(safe_link) else {
                    continue;
                };
                if urls.len() >= usize::from(u16::MAX) - 1 {
                    continue;
                }
                urls.push(url);
                let id = urls.len() as u16;
                for m in slots.iter_mut() {
                    m.link = id;
                }
            }
            _ => continue,
        }
        any = true;
    }
    if !any {
        return None;
    }
    let mut blocks: Vec<Block> = Vec::new();
    let mut start = 0usize;
    while start <= chars.len() {
        let end = chars[start..]
            .iter()
            .position(|c| *c == '\n')
            .map_or(chars.len(), |k| start + k);
        let first = marks.get(start).copied().unwrap_or_default();
        let line: String = chars[start..end].iter().collect();
        if first.pre && start < end {
            match blocks.last_mut() {
                Some(Block::Code(body)) => {
                    body.push('\n');
                    body.push_str(&line);
                }
                _ => blocks.push(Block::Code(line)),
            }
        } else if first.quote && start < end {
            let row = runs(&chars[start..end], &marks[start..end], &urls);
            match blocks.last_mut() {
                Some(Block::Quote(rows)) => rows.push(row),
                _ => blocks.push(Block::Quote(vec![row])),
            }
        } else {
            blocks.push(Block::Line(runs(
                &chars[start..end],
                &marks[start..end.min(marks.len())],
                &urls,
            )));
        }
        start = end + 1;
    }
    let source = Document { blocks }.to_source();
    (source.len() <= MAX_SOURCE_BYTES).then_some(source)
}

/// A line as inline nodes: neighbouring characters with the same marks are one run.
fn runs(chars: &[char], marks: &[Marks], urls: &[String]) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let m = marks[i];
        let mut j = i + 1;
        while j < chars.len() && marks[j].bits == m.bits && marks[j].link == m.link {
            j += 1;
        }
        let text: String = chars[i..j].iter().collect();
        let mut node = if m.bits & CODE != 0 {
            Inline::Code(text)
        } else {
            Inline::Text(text)
        };
        for (bit, wrap) in [
            (STRIKE, Inline::Strike as fn(Vec<Inline>) -> Inline),
            (UNDERLINE, Inline::Underline),
            (ITALIC, Inline::Italic),
            (BOLD, Inline::Bold),
        ] {
            if m.bits & bit != 0 {
                node = wrap(vec![node]);
            }
        }
        if m.link != 0
            && let Some(url) = urls.get(usize::from(m.link) - 1)
        {
            node = Inline::Link {
                url: url.clone(),
                label: vec![node],
            };
        }
        out.push(node);
        i = j;
    }
    out
}

/// The mentions of `old` (ranges of the plain text) found again in `source`, in order, by
/// the text they show; one that cannot be found is dropped.
pub fn relocate(source: &str, text: &str, old: &[Mention]) -> Vec<Mention> {
    let plain: Vec<char> = text.chars().collect();
    let hay: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let mut from = 0usize;
    for m in old {
        let Some(label) = plain.get(m.start..m.start.saturating_add(m.len)) else {
            continue;
        };
        if label.is_empty() {
            continue;
        }
        let found = (from..hay.len().saturating_sub(label.len() - 1))
            .find(|k| hay[*k..].starts_with(label));
        if let Some(k) = found {
            out.push(Mention {
                start: k,
                len: label.len(),
                account_or_user_id: AccountId(m.account_or_user_id.0.clone()),
            });
            from = k + label.len();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::richtext::Document;

    fn doc(s: &str) -> Document {
        Document::parse(s, &[], false)
            .degrade(&TELEGRAM_RICH_TEXT)
            .0
    }

    fn types(v: &Value) -> Vec<(String, u64, u64)> {
        v["entities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    kind(&e["type"])
                        .trim_start_matches("textEntityType")
                        .to_string(),
                    e["offset"].as_u64().unwrap(),
                    e["length"].as_u64().unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn spans_become_entities_with_utf16_offsets() {
        // "😀" is two UTF-16 units.
        let v = formatted(&doc(
            "😀 **b** <u>u</u> ~~s~~ `c`\n> q\n```\nx\n```\n[t](https://example.invalid/)",
        ))
        .unwrap();
        assert_eq!(v["text"], "😀 b u s c\nq\nx\nt");
        assert_eq!(
            types(&v),
            vec![
                ("Bold".to_string(), 3, 1),
                ("Underline".into(), 5, 1),
                ("Strikethrough".into(), 7, 1),
                ("Code".into(), 9, 1),
                ("BlockQuote".into(), 11, 1),
                ("Pre".into(), 13, 1),
                ("TextUrl".into(), 15, 1),
            ]
        );
        assert_eq!(v["entities"][6]["type"]["url"], "https://example.invalid/");
    }

    #[test]
    fn what_telegram_does_not_show_is_text() {
        let v = formatted(&doc("# h\n- a\n{color:red}c{/color}")).unwrap();
        assert_eq!(v["text"], "h\n- a\nc");
        // The heading is a bold line; lists and colour are text.
        assert_eq!(types(&v), [("Bold".to_string(), 0, 1)]);
    }

    #[test]
    fn mentions_are_entities_inside_the_formatting() {
        let people = [Mention {
            start: 0,
            len: 4,
            account_or_user_id: AccountId("42".into()),
        }];
        let (d, _) = Document::parse("@Bob **hi**", &people, false).degrade(&TELEGRAM_RICH_TEXT);
        let v = formatted(&d).unwrap();
        assert_eq!(v["text"], "@Bob hi");
        assert_eq!(
            types(&v),
            vec![("Bold".to_string(), 5, 2), ("MentionName".into(), 0, 4)]
        );
        assert_eq!(v["entities"][1]["type"]["user_id"], 42);
        let bad = [Mention {
            account_or_user_id: AccountId("x".into()),
            ..people[0].clone()
        }];
        let (d, _) = Document::parse("@Bob **hi**", &bad, false).degrade(&TELEGRAM_RICH_TEXT);
        assert_eq!(formatted(&d), Err(Refused::Mention));
    }

    #[test]
    fn too_much_formatting_is_refused_and_no_mention_is_cut() {
        let people = [Mention {
            start: 0,
            len: 4,
            account_or_user_id: AccountId("42".into()),
        }];
        let many = |n: usize| {
            let src = format!("@Bob {}", "**a** ".repeat(n));
            Document::parse(&src, &people, false)
                .degrade(&TELEGRAM_RICH_TEXT)
                .0
        };
        assert_eq!(
            formatted(&many(MAX_ENTITIES + 100)),
            Err(Refused::TooMuchFormatting)
        );
        // At the limit it goes out whole, the mention with it.
        let v = formatted(&many(MAX_ENTITIES)).unwrap();
        let list = v["entities"].as_array().unwrap();
        assert_eq!(list.len(), MAX_ENTITIES + 1);
        assert!(
            list.iter()
                .any(|e| kind(&e["type"]) == "textEntityTypeMentionName")
        );
    }

    #[test]
    fn entities_read_back_as_source() {
        let e = |ty: Value, o: u64, l: u64| entity(o as usize, l as usize, ty);
        let ents = vec![
            e(json!({"@type": "textEntityTypeBold"}), 0, 4),
            e(json!({"@type": "textEntityTypeItalic"}), 2, 4),
            e(json!({"@type": "textEntityTypeCode"}), 7, 1),
            e(
                json!({"@type": "textEntityTypeTextUrl", "url": "https://example.invalid/"}),
                9,
                4,
            ),
            e(
                json!({"@type": "textEntityTypeTextUrl", "url": "javascript:alert(1)"}),
                14,
                3,
            ),
            e(json!({"@type": "textEntityTypeUrl"}), 18, 3),
            e(json!({"@type": "textEntityTypeBlockQuote"}), 22, 5),
            e(json!({"@type": "textEntityTypePre"}), 28, 4),
        ];
        let text = "abcdef c link bad url\nquote\nco\nde";
        let src = source_of(text, &ents).unwrap();
        assert!(src.contains("**ab**"), "{src}");
        assert!(src.contains("`c`"), "{src}");
        assert!(src.contains("[link](https://example.invalid/)"), "{src}");
        assert!(!src.contains("javascript"), "{src}");
        assert!(src.contains("> quote"), "{src}");
        assert!(src.contains("```\nco\nde\n```"), "{src}");
        // No formatting entity: shown as it is.
        assert_eq!(
            source_of("a *b*", &[e(json!({"@type": "textEntityTypeUrl"}), 0, 1)]),
            None
        );
        assert_eq!(source_of("", &ents), None);
    }

    #[test]
    fn hostile_entities_never_panic() {
        let text: String = "😀a\n".repeat(50);
        let mut ents = Vec::new();
        for o in [0u64, 1, 2, 3, 99, u64::MAX, 1 << 40] {
            for l in [0u64, 1, 2, 3, 99, u64::MAX, 1 << 40] {
                for ty in ["Bold", "Pre", "BlockQuote", "TextUrl", "Code", "Nope"] {
                    ents.push(json!({"@type": "textEntity", "offset": o, "length": l,
                        "type": {"@type": format!("textEntityType{ty}"), "url": "https://example.invalid/"}}));
                }
            }
        }
        let _ = source_of(&text, &ents);
        let _ = source_of(&text, &[json!(1), json!(null), json!({"offset": -1})]);
        let _ = source_of(&"x".repeat(MAX_READ_CHARS + 1), &ents);
    }

    #[test]
    fn a_link_over_many_runs_stays_plain_text() {
        let text = "a\n".repeat(2048);
        let url = format!("https://a.example/{}", "(".repeat(700));
        assert!(safe_link(&url).is_some());
        let len = u64::try_from(text.encode_utf16().count()).unwrap();
        let ents = [json!({"@type": "textEntity", "offset": 0, "length": len,
            "type": {"@type": "textEntityTypeTextUrl", "url": url}})];
        assert_eq!(source_of(&text, &ents), None);
        // A short link over the same lines is still read back.
        let ents = [json!({"@type": "textEntity", "offset": 0, "length": len,
            "type": {"@type": "textEntityTypeTextUrl", "url": "https://a.example/"}})];
        assert!(source_of(&text, &ents).unwrap().len() <= MAX_SOURCE_BYTES);
    }

    #[test]
    fn mentions_are_found_again_in_the_source() {
        let old = [Mention {
            start: 2,
            len: 4,
            account_or_user_id: AccountId("7".into()),
        }];
        let m = relocate("**b** @Bob!", "b @Bob!", &old);
        assert_eq!((m[0].start, m[0].len), (6, 4));
        assert!(relocate("none", "b @Bob!", &old).is_empty());
    }
}
