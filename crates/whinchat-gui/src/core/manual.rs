//! The user manual inside the program (Help > "Open the manual"): `docs/manual.md` in English and
//! its German and French translations (`data/manual.de.md`, `data/manual.fr.md`), built into the
//! program. Nothing is read from the disk or the network.
//!
//! The files are our own text, written in a small subset of Markdown: `#` the title, `##` a
//! section, paragraphs, `- ` list items (continued by indented lines), `|` table rows,
//! `**bold**`, `*italic*` and `` `code` ``. The output is Qt rich text with every character of
//! the text escaped; the only tags are `b`, `i`, `tt`, `table`, `tr`, `td` and the `span` of a hit.
//!
//! A search marks every hit of the query (case is ignored) in a span with the colours the caller
//! passes; each block says how many hits it holds, so the window can jump from hit to hit.

use serde::Serialize;

const EN: &str = include_str!("../../../../docs/manual.md");
const DE: &str = include_str!("../../data/manual.de.md");
const FR: &str = include_str!("../../data/manual.fr.md");

/// A longer query is cut to this many characters.
pub const MAX_QUERY_CHARS: usize = 64;
/// A query shorter than this marks nothing (one letter would mark the whole manual).
pub const MIN_QUERY_CHARS: usize = 2;

fn text_for(language: &str) -> &'static str {
    match language {
        "de" => DE,
        "fr" => FR,
        _ => EN,
    }
}

#[derive(Debug, PartialEq)]
enum Block {
    Para(String),
    Item(String),
    Table(Vec<Vec<String>>),
}

#[derive(Debug)]
struct Section {
    title: String,
    blocks: Vec<Block>,
}

/// The sections of a manual file. The text before the first `##` is the first section, named
/// by the `#` title.
fn sections(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = vec![Section {
        title: String::new(),
        blocks: Vec::new(),
    }];
    let mut para: Vec<&str> = Vec::new();
    let mut item: Option<String> = None;
    let mut table: Vec<Vec<String>> = Vec::new();
    let flush = |out: &mut Vec<Section>,
                 para: &mut Vec<&str>,
                 item: &mut Option<String>,
                 table: &mut Vec<Vec<String>>| {
        let blocks = &mut out.last_mut().expect("one section").blocks;
        if !para.is_empty() {
            blocks.push(Block::Para(para.join(" ")));
            para.clear();
        }
        if let Some(i) = item.take() {
            blocks.push(Block::Item(i));
        }
        if !table.is_empty() {
            blocks.push(Block::Table(std::mem::take(table)));
        }
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(title) = line.strip_prefix("## ") {
            flush(&mut out, &mut para, &mut item, &mut table);
            out.push(Section {
                title: title.trim().to_string(),
                blocks: Vec::new(),
            });
        } else if let Some(title) = line.strip_prefix("# ") {
            flush(&mut out, &mut para, &mut item, &mut table);
            out[0].title = title.trim().to_string();
        } else if trimmed.is_empty() {
            flush(&mut out, &mut para, &mut item, &mut table);
        } else if let Some(rest) = line.strip_prefix("- ") {
            flush(&mut out, &mut para, &mut item, &mut table);
            item = Some(rest.trim().to_string());
        } else if trimmed.starts_with('|') {
            if item.is_some() || !para.is_empty() {
                flush(&mut out, &mut para, &mut item, &mut table);
            }
            let cells: Vec<String> = trimmed
                .trim_matches('|')
                .split('|')
                .map(|c| c.trim().to_string())
                .collect();
            // The line under the head (`|---|---|`) is no row.
            if !cells
                .iter()
                .all(|c| !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':'))
            {
                table.push(cells);
            }
        } else if let Some(i) = item.as_mut().filter(|_| line.starts_with(' ')) {
            i.push(' ');
            i.push_str(trimmed);
        } else {
            if item.is_some() || !table.is_empty() {
                flush(&mut out, &mut para, &mut item, &mut table);
            }
            para.push(trimmed);
        }
    }
    flush(&mut out, &mut para, &mut item, &mut table);
    out.retain(|s| !s.title.is_empty() || !s.blocks.is_empty());
    out
}

/// The query, cut and folded; `None` when it is too short to mark.
fn fold_query(query: &str) -> Option<Vec<char>> {
    let q: String = query.trim().chars().take(MAX_QUERY_CHARS).collect();
    let folded: Vec<char> = q.chars().flat_map(char::to_lowercase).collect();
    (q.chars().count() >= MIN_QUERY_CHARS).then_some(folded)
}

fn escape_char(c: char, out: &mut String) {
    match c {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        c if c.is_control() => {}
        c => out.push(c),
    }
}

/// `text` escaped, with each hit of `query` in a span of `mark`. Returns the number of hits.
fn write_marked(text: &str, query: Option<&[char]>, mark: &str, out: &mut String) -> usize {
    let chars: Vec<char> = text.chars().collect();
    // The folded text and, per folded character, the character of `text` it came from.
    let mut folded = Vec::with_capacity(chars.len());
    let mut origin = Vec::with_capacity(chars.len());
    for (i, c) in chars.iter().enumerate() {
        for f in c.to_lowercase() {
            folded.push(f);
            origin.push(i);
        }
    }
    // The ranges of `chars` that are hits, without overlaps.
    let mut hits: Vec<(usize, usize)> = Vec::new();
    if let Some(q) = query.filter(|q| !q.is_empty() && q.len() <= folded.len()) {
        let mut i = 0;
        while i + q.len() <= folded.len() {
            if folded[i..i + q.len()] == *q {
                let (start, end) = (origin[i], origin[i + q.len() - 1] + 1);
                if hits.last().is_none_or(|&(_, e)| start >= e) {
                    hits.push((start, end));
                }
                i += q.len();
            } else {
                i += 1;
            }
        }
    }
    let mut next = hits.iter().peekable();
    let mut i = 0;
    while i < chars.len() {
        if let Some(&&(start, end)) = next.peek().filter(|h| h.0 == i) {
            out.push_str(mark);
            chars[start..end].iter().for_each(|&c| escape_char(c, out));
            out.push_str("</span>");
            next.next();
            i = end;
        } else {
            escape_char(chars[i], out);
            i += 1;
        }
    }
    hits.len()
}

/// The inline markup of a line (`**bold**`, `*italic*`, `` `code` ``) as rich text, hits marked.
fn inline(text: &str, query: Option<&[char]>, mark: &str, out: &mut String) -> usize {
    let mut hits = 0;
    let mut rest = text;
    while !rest.is_empty() {
        // The first marker wins; `**` before `*`.
        let Some(at) = rest.find(['*', '`']) else {
            break;
        };
        let (open, tag) = if rest[at..].starts_with("**") {
            ("**", "b")
        } else if rest[at..].starts_with('*') {
            ("*", "i")
        } else {
            ("`", "tt")
        };
        let close = open;
        let after = &rest[at + open.len()..];
        let Some(end) = after.find(close) else { break };
        hits += write_marked(&rest[..at], query, mark, out);
        out.push_str(&format!("<{tag}>"));
        hits += write_marked(&after[..end], query, mark, out);
        out.push_str(&format!("</{tag}>"));
        rest = &after[end + close.len()..];
    }
    hits + write_marked(rest, query, mark, out)
}

#[derive(Serialize)]
struct BlockOut {
    html: String,
    /// The text without markup, for screen readers.
    plain: String,
    hits: usize,
}

/// The text of a block without markup.
fn plain(b: &Block) -> String {
    // The rich text of the line without its tags and escapes (a lone `*` stays).
    let strip = |t: &str| {
        let mut html = String::new();
        inline(t, None, "", &mut html);
        let mut out = String::new();
        let mut in_tag = false;
        for c in html.chars() {
            match c {
                '<' => in_tag = true,
                '>' => in_tag = false,
                c if !in_tag => out.push(c),
                _ => {}
            }
        }
        out.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&amp;", "&")
    };
    match b {
        Block::Para(t) | Block::Item(t) => strip(t),
        Block::Table(rows) => rows
            .iter()
            .map(|r| r.iter().map(|c| strip(c)).collect::<Vec<_>>().join(", "))
            .collect::<Vec<_>>()
            .join(". "),
    }
}

#[derive(Serialize)]
struct SectionOut {
    title: String,
    /// The title as rich text, hits marked.
    head: String,
    hits: usize,
    blocks: Vec<BlockOut>,
}

/// A colour as the caller passed it, if it is `#rrggbb`; else `fallback`.
fn colour<'a>(c: &'a str, fallback: &'a str) -> &'a str {
    let ok = c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|h| h.is_ascii_hexdigit());
    if ok { c } else { fallback }
}

fn render(text: &str, query: &str, mark_bg: &str, mark_fg: &str) -> Vec<SectionOut> {
    let q = fold_query(query);
    let q = q.as_deref();
    let mark = format!(
        "<span style=\"background-color:{};color:{}\">",
        colour(mark_bg, "#ffd54f"),
        colour(mark_fg, "#000000")
    );
    sections(text)
        .into_iter()
        .map(|s| {
            let mut head = String::new();
            let mut hits = write_marked(&s.title, q, &mark, &mut head);
            let blocks: Vec<BlockOut> = s
                .blocks
                .iter()
                .map(|b| {
                    let mut html = String::new();
                    let n = match b {
                        Block::Para(t) => inline(t, q, &mark, &mut html),
                        Block::Item(t) => {
                            html.push_str("• ");
                            inline(t, q, &mark, &mut html)
                        }
                        Block::Table(rows) => {
                            html.push_str("<table cellspacing=\"0\" cellpadding=\"4\">");
                            let mut n = 0;
                            for (r, row) in rows.iter().enumerate() {
                                html.push_str("<tr>");
                                for cell in row {
                                    html.push_str("<td>");
                                    if r == 0 {
                                        html.push_str("<b>");
                                    }
                                    n += inline(cell, q, &mark, &mut html);
                                    if r == 0 {
                                        html.push_str("</b>");
                                    }
                                    html.push_str("</td>");
                                }
                                html.push_str("</tr>");
                            }
                            html.push_str("</table>");
                            n
                        }
                    };
                    hits += n;
                    BlockOut {
                        html,
                        plain: plain(b),
                        hits: n,
                    }
                })
                .collect();
            SectionOut {
                title: s.title,
                head,
                hits,
                blocks,
            }
        })
        .collect()
}

/// The manual in `language` (English for any other) as a JSON array of sections, each with its
/// title, its blocks as rich text and the number of hits of `query` (marked in `mark_bg` on
/// `mark_fg`, both `#rrggbb`).
pub fn json(language: &str, query: &str, mark_bg: &str, mark_fg: &str) -> String {
    serde_json::to_string(&render(text_for(language), query, mark_bg, mark_fg))
        .unwrap_or_else(|_| "[]".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(text: &str, query: &str) -> (String, usize) {
        let mut out = String::new();
        let q = fold_query(query);
        let n = inline(text, q.as_deref(), "<span>", &mut out);
        (out, n)
    }

    #[test]
    fn every_language_has_the_same_sections_and_no_empty_one() {
        let en = sections(EN);
        assert!(en.len() >= 8, "{}", en.len());
        for language in ["de", "fr"] {
            let other = sections(text_for(language));
            assert_eq!(
                other.len(),
                en.len(),
                "{language}: the same number of sections"
            );
            for (a, b) in en.iter().zip(&other) {
                assert!(
                    !b.title.is_empty() && !b.blocks.is_empty(),
                    "{language}: {}",
                    b.title
                );
                // "Organisations" is the same word in French.
                if a.title != "Organisations" {
                    assert_ne!(a.title, b.title, "{language}: the section is translated");
                }
            }
        }
        assert_eq!(text_for("sv"), EN);
    }

    #[test]
    fn the_parts_of_the_file_are_read() {
        let text = "# Title\n\nIntro line one\nline two.\n\n## First\n\n- an item\n  that goes on\n- second\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\nAfter.\n";
        let s = sections(text);
        assert_eq!(s[0].title, "Title");
        assert_eq!(
            s[0].blocks,
            vec![Block::Para("Intro line one line two.".into())]
        );
        assert_eq!(s[1].title, "First");
        assert_eq!(
            s[1].blocks,
            vec![
                Block::Item("an item that goes on".into()),
                Block::Item("second".into()),
                Block::Table(vec![
                    vec!["A".into(), "B".into()],
                    vec!["1".into(), "2".into()]
                ]),
                Block::Para("After.".into()),
            ]
        );
    }

    #[test]
    fn hits_are_marked_without_case_and_counted() {
        let (html, n) = hits("Press **F1** for the Help; help is *offline*.", "help");
        assert_eq!(n, 2);
        assert_eq!(
            html,
            "Press <b>F1</b> for the <span>Help</span>; <span>help</span> is <i>offline</i>."
        );
        assert_eq!(hits("`a*b` and *c*", "zz").0, "<tt>a*b</tt> and <i>c</i>");
        assert_eq!(
            plain(&Block::Item("**A** `x/*.toml` <b> & *i*".into())),
            "A x/*.toml <b> & i"
        );
        // Umlauts and a letter that grows when folded keep their places.
        let (html, n) = hits("İx Über über", "über");
        assert_eq!(n, 2);
        assert_eq!(html, "İx <span>Über</span> <span>über</span>");
        // Too short: nothing is marked.
        assert_eq!(hits("a b a", "a").1, 0);
        // Overlapping hits count once.
        assert_eq!(hits("aaaa", "aa").1, 2);
    }

    #[test]
    fn hostile_text_and_queries_stay_text() {
        let (html, n) = hits("<b>x</b> & \"y\" `<i>` **<script>**\u{7}", "<b");
        assert_eq!(n, 1);
        assert!(!html.contains("<b>x") && !html.contains("<i>") && !html.contains("<script>"));
        assert!(!html.contains('\u{7}'));
        // An open marker without its end stays text.
        assert_eq!(hits("**open `half", "zz").0, "**open `half");
        // A long query is cut, a colour that is no colour is replaced.
        let long = "x".repeat(10_000);
        assert_eq!(fold_query(&long).unwrap().len(), MAX_QUERY_CHARS);
        let v: serde_json::Value =
            serde_json::from_str(&json("en", "help", "red;x:<", "#00000\"")).unwrap();
        let all = v.to_string();
        assert!(all.contains("#ffd54f") && !all.contains("red;x"));
    }

    #[test]
    fn a_search_finds_the_panic_lock_in_every_language() {
        for (language, word) in [("en", "panic"), ("de", "panik"), ("fr", "panique")] {
            let out = render(text_for(language), word, "#ffff00", "#000000");
            let total: usize = out.iter().map(|s| s.hits).sum();
            assert!(total >= 1, "{language}");
            for s in &out {
                assert!(s.hits >= s.blocks.iter().map(|b| b.hits).sum::<usize>());
            }
        }
        let none = render(EN, "", "#ffff00", "#000000");
        assert!(none.iter().all(|s| s.hits == 0));
    }
}
