// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Mentions in Teams message HTML, both ways, for the `Backend` trait.
//!
//! Outgoing: [`compose`] turns plain text and the trait's [`Mention`] ranges
//! into Teams HTML (`<span itemtype="http://schema.skype.com/Mention"
//! itemscope="" itemid="N">Name</span>`, as the chat service sends it) and the
//! `properties.mentions` JSON that goes with it. Every character of the text
//! is escaped, so nothing the person typed (or a script fed in) can become a
//! tag; the only markup in the result is the fixed set written here. Ranges
//! count Unicode scalar values and are checked: inside the text, not empty,
//! not overlapping; the ids are checked for the shape of an MRI.
//!
//! Incoming: [`marks`] reads the mentions out of a message's HTML (the chat
//! service's span, and the `<at id="N">` form of the Graph API), pairs them
//! with the ids of `properties.mentions`, and [`locate`] finds each one in
//! the message's plain text, so `Message::mentions` carries ranges that
//! match `Message::text` whatever way that text was made. Both readers are
//! total: any input gives a (maybe empty) answer, never a panic.

use whinchat_protocol::{AccountId, Mention};

/// The most mentions one message carries (Teams' own limit is lower).
pub const MAX_MENTIONS: usize = 100;
/// The longest message body written, in bytes of HTML.
pub const MAX_HTML_BYTES: usize = 28 * 1024;
/// The longest id of a mentioned person.
const MAX_ID_CHARS: usize = 128;
/// How much of a mention's content is read for its text.
const MAX_SHOWN_CHARS: usize = 256;

/// Why a message could not be composed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeError {
    /// More than [`MAX_MENTIONS`].
    TooManyMentions,
    /// A range that is empty or reaches past the text.
    RangeOutsideText,
    /// Two ranges that share a character.
    Overlap,
    /// An id that is not a person's id.
    BadId,
    /// The range holds nothing but an `@`.
    EmptyName,
    /// The HTML would be longer than [`MAX_HTML_BYTES`].
    TooLong,
}

impl ComposeError {
    /// Words for the person, without any content of the message.
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::TooManyMentions => "Too many mentions in one message",
            Self::RangeOutsideText => "A mention does not lie inside the text",
            Self::Overlap => "Two mentions overlap",
            Self::BadId => "A mention names no valid person",
            Self::EmptyName => "A mention has no name",
            Self::TooLong => "The message is too long",
        }
    }
}

/// A message body ready to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Composed {
    /// Teams HTML: one paragraph, line breaks as `<br>`.
    pub html: String,
    /// `properties.mentions`: a JSON array as text (`[]` for none).
    pub property: String,
}

/// Whether `id` can be the id of a person: the shape of an MRI
/// (`8:orgid:<guid>`, `28:<bot>`, `8:live:<name>`), letters, digits and
/// `: . _ - @` only, so it is safe in a JSON string and in a log line.
#[must_use]
pub fn valid_id(id: &str) -> bool {
    let n = id.chars().count();
    (1..=MAX_ID_CHARS).contains(&n)
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '.' | '_' | '-' | '@'))
}

/// One character of text as HTML. Control characters other than the line
/// break and the tab are dropped (they have no place in a message and some
/// readers choke on them).
fn push_escaped(out: &mut String, c: char) {
    match c {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        '\'' => out.push_str("&#39;"),
        '\n' => out.push_str("<br>"),
        '\t' => out.push(' '),
        c if c.is_control() => {}
        c => out.push(c),
    }
}

/// Plain text as the HTML of one paragraph, without mentions.
#[must_use]
pub fn plain_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 7);
    out.push_str("<p>");
    for c in text.chars() {
        push_escaped(&mut out, c);
    }
    out.push_str("</p>");
    out
}

/// The Teams HTML and `properties.mentions` for `text` with `mentions`.
pub fn compose(text: &str, mentions: &[Mention]) -> Result<Composed, ComposeError> {
    if mentions.len() > MAX_MENTIONS {
        return Err(ComposeError::TooManyMentions);
    }
    let chars: Vec<char> = text.chars().collect();
    let mut order: Vec<&Mention> = mentions.iter().collect();
    order.sort_by_key(|m| m.start);
    let mut end_of_last = 0usize;
    for m in &order {
        let end = m
            .start
            .checked_add(m.len)
            .ok_or(ComposeError::RangeOutsideText)?;
        if m.len == 0 || end > chars.len() {
            return Err(ComposeError::RangeOutsideText);
        }
        if m.start < end_of_last {
            return Err(ComposeError::Overlap);
        }
        if !valid_id(&m.account_or_user_id.0) {
            return Err(ComposeError::BadId);
        }
        end_of_last = end;
    }

    let mut html = String::with_capacity(text.len() + 32 * order.len() + 7);
    let mut listed: Vec<serde_json::Value> = Vec::with_capacity(order.len());
    html.push_str("<p>");
    let mut at = 0usize;
    for (n, m) in order.iter().enumerate() {
        for &c in &chars[at..m.start] {
            push_escaped(&mut html, c);
        }
        let shown = &chars[m.start..m.start + m.len];
        // The `@` the person typed stays outside: Teams' span holds the name.
        let name_chars = match shown.first() {
            Some('@') => &shown[1..],
            _ => shown,
        };
        if shown.len() != name_chars.len() {
            html.push('@');
        }
        let name: String = name_chars.iter().filter(|c| !c.is_control()).collect();
        if name.trim().is_empty() {
            return Err(ComposeError::EmptyName);
        }
        html.push_str(
            "<span itemtype=\"http://schema.skype.com/Mention\" itemscope=\"\" itemid=\"",
        );
        html.push_str(&n.to_string());
        html.push_str("\">");
        for c in name.chars() {
            push_escaped(&mut html, c);
        }
        html.push_str("</span>");
        listed.push(serde_json::json!({
            "@type": "http://schema.skype.com/Mention",
            "itemid": n.to_string(),
            "mri": m.account_or_user_id.0,
            "mentionType": "person",
            "displayName": name,
        }));
        at = m.start + m.len;
    }
    for &c in &chars[at..] {
        push_escaped(&mut html, c);
    }
    html.push_str("</p>");
    if html.len() > MAX_HTML_BYTES {
        return Err(ComposeError::TooLong);
    }
    let property = serde_json::Value::Array(listed).to_string();
    Ok(Composed { html, property })
}

/// A mention found in a received message: whom, and the text that shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub id: String,
    pub shown: String,
}

/// The value of `name` in the tag text `tag` (the part between `<` and
/// `>`), without case; quotes of both kinds, or none.
fn attribute(tag: &str, name: &str) -> Option<String> {
    crate::api::tag_attr(&format!("<{tag}>"), name).map(str::to_string)
}

/// The text of HTML as plain text, cut to a sane length.
fn shown_text(html: &str) -> String {
    let text = crate::html_safe::text(html);
    text.trim().chars().take(MAX_SHOWN_CHARS).collect()
}

/// The mentions in a message's HTML `content`, in order, with the id each
/// one has in `property` (the message's `properties.mentions`: a JSON array,
/// or a string holding one). A span without an id in the property, or an
/// id that is not valid, is not a mention here.
#[must_use]
pub fn marks(content: &str, property: &serde_json::Value) -> Vec<Mark> {
    let ids = ids_of(property);
    let mut out = Vec::new();
    let mut rest = content;
    while let Some(lt) = rest.find('<') {
        if out.len() >= MAX_MENTIONS {
            break;
        }
        rest = &rest[lt + 1..];
        let Some(gt) = rest.find('>') else { break };
        let tag = &rest[..gt];
        let name: String = tag
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        let (close, itemid) = match name.as_str() {
            "span"
                if attribute(tag, "itemtype")
                    .is_some_and(|t| t.ends_with("schema.skype.com/Mention")) =>
            {
                ("span", attribute(tag, "itemid"))
            }
            "at" => ("at", attribute(tag, "id")),
            _ => continue,
        };
        let body = &rest[gt + 1..];
        let Some(inner) = element_end(body, close) else {
            continue;
        };
        let (Some(itemid), shown) = (itemid, shown_text(&body[..inner])) else {
            continue;
        };
        if shown.is_empty() {
            continue;
        }
        if let Some((_, id)) = ids.iter().find(|(i, _)| *i == itemid.trim()) {
            out.push(Mark {
                id: id.clone(),
                shown,
            });
        }
        // (A mention's own content holds no mention; carry on after it.)
        rest = &body[inner..];
    }
    out
}

/// Where the element named `close` that was just opened ends in `body`: the
/// byte offset of its closing tag, nested elements of the same name counted;
/// `None` when it is never closed.
fn element_end(body: &str, close: &str) -> Option<usize> {
    let open = format!("<{close}");
    let shut = format!("</{close}");
    let lower = body.to_ascii_lowercase();
    let mut depth = 1usize;
    let mut at = 0usize;
    while at < lower.len() {
        let next_open = lower[at..].find(&open).map(|i| at + i);
        let next_shut = lower[at..].find(&shut).map(|i| at + i);
        match (next_open, next_shut) {
            (_, None) => return None,
            (Some(o), Some(s)) if o < s => {
                // `<span` and not `<spanner`: the name ends at a delimiter.
                let after = lower.as_bytes().get(o + open.len()).copied();
                if matches!(after, Some(b' ' | b'>' | b'/' | b'\t' | b'\n')) {
                    depth += 1;
                }
                at = o + open.len();
            }
            (_, Some(s)) => {
                let after = lower.as_bytes().get(s + shut.len()).copied();
                if matches!(after, Some(b'>' | b' ' | b'\t' | b'\n')) {
                    depth -= 1;
                    if depth == 0 {
                        return Some(s);
                    }
                }
                at = s + shut.len();
            }
        }
    }
    None
}

/// The `(itemid, id)` pairs of a `properties.mentions` value.
fn ids_of(property: &serde_json::Value) -> Vec<(String, String)> {
    let parsed;
    let list = match property {
        serde_json::Value::String(s) => {
            parsed = serde_json::from_str::<serde_json::Value>(s).unwrap_or_default();
            &parsed
        }
        other => other,
    };
    list.as_array()
        .into_iter()
        .flatten()
        .filter(|m| m.get("mentionType").and_then(|t| t.as_str()) != Some("share-contact"))
        .filter_map(|m| {
            let itemid = match m.get("itemid")? {
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::String(s) => s.trim().to_string(),
                _ => return None,
            };
            let id = m.get("mri")?.as_str()?;
            valid_id(id).then(|| (itemid, id.to_string()))
        })
        .take(MAX_MENTIONS)
        .collect()
}

/// The ranges of `marks` in `text`: each one searched from where the last
/// ended, an `@` just before it included. A mention the text does not show
/// (the text was shortened, or shows another name) is left out; the ranges
/// that come back lie inside `text`, in order, without overlap.
#[must_use]
pub fn locate(text: &str, marks: &[Mark]) -> Vec<Mention> {
    let mut out = Vec::new();
    let mut byte = 0usize;
    // (The char index of `byte`, kept up to date so no scan starts over.)
    let mut chars_before = 0usize;
    for mark in marks {
        let Some(found) = text[byte..].find(&mark.shown) else {
            continue;
        };
        let at = byte + found;
        let start_chars = chars_before + text[byte..at].chars().count();
        let mut len = mark.shown.chars().count();
        let mut start = start_chars;
        if text[..at].ends_with('@') && start > chars_before {
            start -= 1;
            len += 1;
        }
        out.push(Mention {
            start,
            len,
            account_or_user_id: AccountId(mark.id.clone()),
        });
        let end = at + mark.shown.len();
        chars_before = start_chars + mark.shown.chars().count();
        byte = end;
    }
    out
}

#[cfg(fuzzing)]
#[doc(hidden)]
pub mod fuzzing {
    use super::*;

    /// Fuzzing entry: both readers and the writer on arbitrary bytes. Checks what
    /// they promise: ranges inside the text, in order, not overlapping; and that
    /// what [`compose`] writes holds no markup but its own.
    pub fn entry(data: &[u8]) {
        let Ok(text) = std::str::from_utf8(data) else {
            return;
        };
        // The input is split in three: a message, its properties, a name.
        let mut parts = text.splitn(3, '\u{1}');
        let content = parts.next().unwrap_or_default();
        let property = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        let value = serde_json::from_str(property)
            .unwrap_or_else(|_| serde_json::Value::String(property.to_string()));

        let found = marks(content, &value);
        let plain = crate::html_safe::text(content);
        let ranges = locate(&plain, &found);
        let count = plain.chars().count();
        let mut last_end = 0usize;
        for m in &ranges {
            assert!(m.len > 0 && m.start >= last_end && m.start + m.len <= count);
            last_end = m.start + m.len;
        }

        // Write: one mention over the whole text, then over a slice of it.
        let n = name.chars().count();
        for (start, len) in [(0, n), (n / 2, n - n / 2), (n, 0)] {
            let mention = Mention {
                start,
                len,
                account_or_user_id: AccountId(
                    "8:orgid:00000000-0000-0000-0000-000000000000".into(),
                ),
            };
            if let Ok(done) = compose(name, std::slice::from_ref(&mention)) {
                assert_only_own_markup(&done.html);
                let back: serde_json::Value = serde_json::from_str(&done.property).unwrap();
                assert_eq!(back.as_array().map(Vec::len), Some(1));
            }
        }
        if let Ok(done) = compose(name, &[]) {
            assert_only_own_markup(&done.html);
            assert_eq!(done.property, "[]");
        }
        assert_only_own_markup(&plain_html(content));
    }

    /// Fuzz helper: takes out the tags `compose` writes; nothing may be left
    /// that could start or end a tag.
    fn assert_only_own_markup(html: &str) {
        let mut rest = html.to_string();
        for own in ["<p>", "</p>", "<br>", "</span>"] {
            rest = rest.replace(own, "");
        }
        while let Some(i) = rest.find("<span itemtype=\"http://schema.skype.com/Mention\"") {
            let end = rest[i..].find('>').expect("an own span tag ends");
            rest.replace_range(i..=i + end, "");
        }
        assert!(!rest.contains('<') && !rest.contains('>'), "markup: {html}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANN: &str = "8:orgid:11111111-1111-1111-1111-111111111111";
    const BOB: &str = "8:orgid:22222222-2222-2222-2222-222222222222";

    fn mention(start: usize, len: usize, id: &str) -> Mention {
        Mention {
            start,
            len,
            account_or_user_id: AccountId(id.into()),
        }
    }

    #[test]
    fn text_without_mentions_is_one_escaped_paragraph() {
        let c = compose("a < b & \"c\" 'd'\nnext", &[]).unwrap();
        assert_eq!(
            c.html,
            "<p>a &lt; b &amp; &quot;c&quot; &#39;d&#39;<br>next</p>"
        );
        assert_eq!(c.property, "[]");
        // Markup typed by the person stays text.
        let c = compose("<script>x</script><img src=x onerror=y>", &[]).unwrap();
        assert!(!c.html.replace("<p>", "").replace("</p>", "").contains('<'));
        // Control characters go, the tab becomes a space.
        assert_eq!(plain_html("a\u{0}b\u{7}c\td\r\ne"), "<p>abc d<br>e</p>");
    }

    #[test]
    fn a_mention_becomes_a_span_and_an_entry_of_the_property() {
        // "hi @Ann, and Bob!": chars 3..7 and 13..16
        let text = "hi @Ann, and Bob!";
        let c = compose(
            text,
            &[mention(13, 3, BOB), mention(3, 4, ANN)], // out of order on purpose
        )
        .unwrap();
        assert_eq!(
            c.html,
            "<p>hi @<span itemtype=\"http://schema.skype.com/Mention\" itemscope=\"\" itemid=\"0\">Ann</span>, and \
             <span itemtype=\"http://schema.skype.com/Mention\" itemscope=\"\" itemid=\"1\">Bob</span>!</p>"
        );
        let list: serde_json::Value = serde_json::from_str(&c.property).unwrap();
        assert_eq!(list[0]["mri"], ANN);
        assert_eq!(list[0]["itemid"], "0");
        assert_eq!(list[0]["displayName"], "Ann");
        assert_eq!(list[1]["mri"], BOB);
        assert_eq!(list[1]["mentionType"], "person");
    }

    #[test]
    fn a_name_cannot_break_out_of_its_span() {
        let text = "x </span><b>y</b>";
        let c = compose(text, &[mention(2, 15, ANN)]).unwrap();
        assert!(c.html.contains("&lt;/span&gt;&lt;b&gt;y&lt;/b&gt;</span>"));
        assert_eq!(c.html.matches("<span").count(), 1);
        assert_eq!(c.html.matches("</span>").count(), 1);
        let list: serde_json::Value = serde_json::from_str(&c.property).unwrap();
        assert_eq!(list[0]["displayName"], "</span><b>y</b>");
    }

    #[test]
    fn ranges_count_scalar_values_not_bytes() {
        // "é" is two bytes, the family emoji several scalars; start 2 is the "B".
        let text = "é\u{1F600}Bob";
        let c = compose(text, &[mention(2, 3, BOB)]).unwrap();
        assert!(c.html.starts_with("<p>é\u{1F600}<span"));
        assert!(c.html.contains(">Bob</span></p>"));
    }

    #[test]
    fn bad_ranges_and_ids_are_refused() {
        let text = "hello Ann";
        let err = |m: &[Mention]| compose(text, m).unwrap_err();
        assert_eq!(err(&[mention(6, 10, ANN)]), ComposeError::RangeOutsideText);
        assert_eq!(err(&[mention(0, 0, ANN)]), ComposeError::RangeOutsideText);
        assert_eq!(
            err(&[mention(usize::MAX, 2, ANN)]),
            ComposeError::RangeOutsideText
        );
        assert_eq!(
            err(&[mention(0, 5, ANN), mention(4, 3, BOB)]),
            ComposeError::Overlap
        );
        assert_eq!(err(&[mention(6, 3, "")]), ComposeError::BadId);
        assert_eq!(err(&[mention(6, 3, "8:x\",\"y")]), ComposeError::BadId);
        assert_eq!(err(&[mention(6, 3, "a b")]), ComposeError::BadId);
        assert_eq!(
            compose("@", &[mention(0, 1, ANN)]).unwrap_err(),
            ComposeError::EmptyName
        );
        let many: Vec<Mention> = (0..=MAX_MENTIONS).map(|i| mention(i, 1, ANN)).collect();
        let long = "x".repeat(MAX_MENTIONS + 1);
        assert_eq!(
            compose(&long, &many).unwrap_err(),
            ComposeError::TooManyMentions
        );
        assert_eq!(
            compose(&"y".repeat(MAX_HTML_BYTES), &[]).unwrap_err(),
            ComposeError::TooLong
        );
    }

    fn received() -> (String, serde_json::Value) {
        let content = "<p>Hi <span itemtype=\"http://schema.skype.com/Mention\" itemscope=\"\" itemid=\"0\">Ann Demo</span>, \
                       ask <at id=\"1\">Bob</at> &amp; <span itemtype=\"http://schema.skype.com/Mention\" itemid=\"9\">Nobody</span></p>";
        let property = serde_json::json!([
            {"itemid": "0", "mri": ANN, "mentionType": "person", "displayName": "Ann Demo"},
            {"itemid": 1, "mri": BOB, "mentionType": "person", "displayName": "Bob"},
        ]);
        (content.to_string(), property)
    }

    #[test]
    fn mentions_are_read_from_spans_and_at_tags() {
        let (content, property) = received();
        let found = marks(&content, &property);
        assert_eq!(
            found,
            [
                Mark {
                    id: ANN.into(),
                    shown: "Ann Demo".into()
                },
                Mark {
                    id: BOB.into(),
                    shown: "Bob".into()
                },
            ],
            "the span without an id in the property is no mention"
        );
        // The property may also come as the string the service sends.
        let as_text = serde_json::Value::String(property.to_string());
        assert_eq!(marks(&content, &as_text), found);
        assert!(marks(&content, &serde_json::Value::Null).is_empty());
    }

    #[test]
    fn mentions_are_located_in_the_plain_text() {
        let (content, property) = received();
        let found = marks(&content, &property);
        let text = "Hi @Ann Demo, ask Bob & Nobody";
        let located = locate(text, &found);
        assert_eq!(located.len(), 2);
        // The `@` is part of the first one.
        assert_eq!((located[0].start, located[0].len), (3, 9));
        assert_eq!((located[1].start, located[1].len), (18, 3));
        assert_eq!(located[0].account_or_user_id.0, ANN);
        // A text that does not show the name leaves the mention out.
        assert!(locate("nothing here", &found).is_empty());
        // Non-ASCII text: counted in scalar values.
        let text = "\u{1F600}\u{1F600} Ann Demo";
        let one = locate(text, &found[..1]);
        assert_eq!((one[0].start, one[0].len), (3, 8));
    }

    #[test]
    fn nested_and_broken_markup_is_harmless() {
        let property = serde_json::json!([{"itemid": "0", "mri": ANN}]);
        let tag = "<span itemtype=\"http://schema.skype.com/Mention\" itemid=\"0\">";
        for html in [
            String::new(),
            "<".into(),
            "<span".into(),
            format!("{tag}never closed"),
            format!("{tag}<span>a</span>b</span>c"),
            format!("{tag}{tag}x</span></span>"),
            "<at id=\"0\"></at>".into(),
            "<at id=0>Ann".into(),
            format!("{}{tag}Ann</span>", "<".repeat(1000)),
            "<spanner itemtype=\"schema.skype.com/Mention\" itemid=\"0\">x</spanner>".into(),
        ] {
            let found = marks(&html, &property);
            let plain = crate::html_safe::text(&html);
            let located = locate(&plain, &found);
            let count = plain.chars().count();
            let mut last = 0;
            for m in located {
                assert!(m.start >= last && m.start + m.len <= count && m.len > 0);
                last = m.start + m.len;
            }
        }
        let found = marks(&format!("{tag}<span>a</span>b</span>c"), &property);
        assert_eq!(found[0].shown, "ab");
    }

    #[test]
    fn the_ids_must_look_like_ids() {
        for ok in [
            ANN,
            "28:00000000-0000-0000-0000-000000000000",
            "8:live:demo.user",
        ] {
            assert!(valid_id(ok), "{ok}");
        }
        for bad in ["", "a b", "x\"", "x<y", "8:é", &"x".repeat(129)] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    /// A deterministic spread of inputs, so the readers and the writer run
    /// over odd strings in every test run (the fuzz target does the real
    /// search).
    #[test]
    fn odd_inputs_keep_the_promises() {
        let pieces = [
            "<",
            ">",
            "&",
            "\"",
            "'",
            "<span itemtype=\"schema.skype.com/Mention\" itemid=\"0\">",
            "</span>",
            "<at id=\"0\">",
            "</at>",
            "@",
            "\u{1F600}",
            "\n",
            "\u{0}",
            "Ann",
            " ",
        ];
        let property = serde_json::json!([{"itemid": "0", "mri": ANN}]);
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for _ in 0..500 {
            let mut text = String::new();
            for _ in 0..12 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                text.push_str(pieces[(seed % pieces.len() as u64) as usize]);
            }
            let found = marks(&text, &property);
            let plain = crate::html_safe::text(&text);
            for m in locate(&plain, &found) {
                assert!(m.start + m.len <= plain.chars().count());
            }
            let n = text.chars().count();
            if let Ok(c) = compose(&text, &[mention(n / 3, n / 3, ANN)]) {
                let mut rest = c.html.clone();
                for own in ["<p>", "</p>", "<br>", "</span>"] {
                    rest = rest.replace(own, "");
                }
                let rest = rest.replace(
                    "<span itemtype=\"http://schema.skype.com/Mention\" itemscope=\"\" itemid=\"0\">",
                    "",
                );
                assert!(!rest.contains('<') && !rest.contains('>'), "{text:?}");
            }
        }
    }
}
