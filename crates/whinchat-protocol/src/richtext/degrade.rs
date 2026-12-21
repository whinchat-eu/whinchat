//! What a service cannot show becomes plain text, and the person is told.

use std::collections::BTreeMap;

use super::{Block, Document, Inline, Kind};
use crate::model::RichText;

/// A kind of formatting that went out as plain text, and how often.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lost {
    pub kind: Kind,
    pub count: u32,
}

#[derive(Default)]
struct Counts(BTreeMap<Kind, u32>);

impl Counts {
    fn add(&mut self, k: Kind) {
        let c = self.0.entry(k).or_insert(0);
        *c = c.saturating_add(1);
    }
}

fn push_text(out: &mut Vec<Inline>, t: &str) {
    if t.is_empty() {
        return;
    }
    if let Some(Inline::Text(last)) = out.last_mut() {
        last.push_str(t);
    } else {
        out.push(Inline::Text(t.to_string()));
    }
}

fn append(out: &mut Vec<Inline>, nodes: Vec<Inline>) {
    for n in nodes {
        match n {
            Inline::Text(t) => push_text(out, &t),
            other => out.push(other),
        }
    }
}

fn plain_of(nodes: &[Inline]) -> String {
    Document {
        blocks: vec![Block::Line(nodes.to_vec())],
    }
    .flat(false)
    .text
}

fn inline(nodes: &[Inline], caps: &RichText, lost: &mut Counts) -> Vec<Inline> {
    let mut out = Vec::with_capacity(nodes.len());
    for n in nodes {
        match n {
            Inline::Text(t) => push_text(&mut out, t),
            Inline::Mention { .. } => out.push(n.clone()),
            Inline::Bold(i) => marked(
                &mut out,
                i,
                caps,
                lost,
                caps.bold,
                Kind::Bold,
                "**",
                Inline::Bold,
            ),
            Inline::Italic(i) => marked(
                &mut out,
                i,
                caps,
                lost,
                caps.italic,
                Kind::Italic,
                "*",
                Inline::Italic,
            ),
            Inline::Strike(i) => marked(
                &mut out,
                i,
                caps,
                lost,
                caps.strike,
                Kind::Strike,
                "~~",
                Inline::Strike,
            ),
            Inline::Underline(i) => marked(
                &mut out,
                i,
                caps,
                lost,
                caps.underline,
                Kind::Underline,
                "",
                Inline::Underline,
            ),
            Inline::Color { color, inner } => {
                let color = *color;
                marked(
                    &mut out,
                    inner,
                    caps,
                    lost,
                    caps.color,
                    Kind::Color,
                    "",
                    |i| Inline::Color { color, inner: i },
                );
            }
            Inline::Code(t) => {
                if caps.code {
                    out.push(n.clone());
                } else {
                    lost.add(Kind::Code);
                    let fence = if t.contains('`') { "``" } else { "`" };
                    push_text(&mut out, &format!("{fence}{t}{fence}"));
                }
            }
            Inline::Link { url, label } => {
                let label_d = inline(label, caps, lost);
                if caps.links {
                    out.push(Inline::Link {
                        url: url.clone(),
                        label: label_d,
                    });
                } else {
                    lost.add(Kind::Links);
                    let same = plain_of(&label_d) == *url;
                    append(&mut out, label_d);
                    if !same {
                        push_text(&mut out, &format!(" ({url})"));
                    }
                }
            }
        }
    }
    out
}

/// A mark kind: kept as itself when the service shows it, else its marks (`mark`, empty
/// for none) around the inner text.
#[allow(clippy::too_many_arguments)]
fn marked(
    out: &mut Vec<Inline>,
    inner: &[Inline],
    caps: &RichText,
    lost: &mut Counts,
    supported: bool,
    kind: Kind,
    mark: &str,
    wrap: impl FnOnce(Vec<Inline>) -> Inline,
) {
    let inner = inline(inner, caps, lost);
    if supported {
        out.push(wrap(inner));
    } else {
        lost.add(kind);
        push_text(out, mark);
        append(out, inner);
        push_text(out, mark);
    }
}

fn prefixed(prefix: String, nodes: Vec<Inline>) -> Block {
    let mut line = Vec::with_capacity(nodes.len() + 1);
    push_text(&mut line, &prefix);
    append(&mut line, nodes);
    Block::Line(line)
}

impl Document {
    /// The document as a service with `caps` shows it, and what had to be written as
    /// plain text. A kind the service does not show keeps its marks as text (`**x**`,
    /// `~~x~~`, backticks, `> `, `- `, `text (address)`); underline and colour just
    /// lose their effect. Nothing is dropped. Applying it again changes nothing.
    pub fn degrade(&self, caps: &RichText) -> (Document, Vec<super::Lost>) {
        let mut lost = Counts::default();
        let mut blocks = Vec::with_capacity(self.blocks.len());
        for b in &self.blocks {
            match b {
                Block::Line(i) => blocks.push(Block::Line(inline(i, caps, &mut lost))),
                Block::Heading { level, text } => {
                    let text = inline(text, caps, &mut lost);
                    if caps.headings {
                        blocks.push(Block::Heading {
                            level: *level,
                            text,
                        });
                    } else {
                        lost.add(Kind::Headings);
                        blocks.push(Block::Line(if caps.bold {
                            vec![Inline::Bold(text)]
                        } else {
                            text
                        }));
                    }
                }
                Block::Quote(rows) => {
                    let rows: Vec<_> = rows.iter().map(|r| inline(r, caps, &mut lost)).collect();
                    if caps.quote {
                        blocks.push(Block::Quote(rows));
                    } else {
                        lost.add(Kind::Quote);
                        blocks.extend(rows.into_iter().map(|r| prefixed("> ".into(), r)));
                    }
                }
                Block::Code(t) => {
                    if caps.code_block {
                        blocks.push(b.clone());
                    } else {
                        lost.add(Kind::CodeBlock);
                        let line = |s: &str| Block::Line(vec![Inline::Text(s.to_string())]);
                        blocks.push(line("```"));
                        blocks.extend(t.split('\n').map(line));
                        blocks.push(line("```"));
                    }
                }
                Block::List {
                    ordered,
                    start,
                    items,
                } => {
                    let items: Vec<_> = items.iter().map(|r| inline(r, caps, &mut lost)).collect();
                    if caps.lists {
                        blocks.push(Block::List {
                            ordered: *ordered,
                            start: *start,
                            items,
                        });
                    } else {
                        lost.add(Kind::Lists);
                        blocks.extend(items.into_iter().enumerate().map(|(k, r)| {
                            let p = if *ordered {
                                format!("{}. ", start.saturating_add(k as u32))
                            } else {
                                "- ".to_string()
                            };
                            prefixed(p, r)
                        }));
                    }
                }
            }
        }
        let lost = lost
            .0
            .into_iter()
            .map(|(kind, count)| super::Lost { kind, count })
            .collect();
        (Document { blocks }, lost)
    }

    /// The kinds of formatting the document uses, with counts: what [`degrade`](Self::degrade)
    /// reports for a service that shows nothing.
    pub fn used(&self) -> Vec<super::Lost> {
        self.degrade(&RichText::default()).1
    }
}

/// Rewrites inline nodes: `f` answers `Some(nodes)` to replace a node (its children are
/// not visited) and `None` to keep it and look inside.
fn map_inline(nodes: &[Inline], f: &mut dyn FnMut(&Inline) -> Option<Vec<Inline>>) -> Vec<Inline> {
    let mut out = Vec::with_capacity(nodes.len());
    for n in nodes {
        if let Some(r) = f(n) {
            append(&mut out, r);
            continue;
        }
        match n {
            Inline::Link { url, label } => out.push(Inline::Link {
                url: url.clone(),
                label: map_inline(label, f),
            }),
            Inline::Bold(i) => out.push(Inline::Bold(map_inline(i, f))),
            Inline::Italic(i) => out.push(Inline::Italic(map_inline(i, f))),
            Inline::Underline(i) => out.push(Inline::Underline(map_inline(i, f))),
            Inline::Strike(i) => out.push(Inline::Strike(map_inline(i, f))),
            Inline::Color { color, inner } => out.push(Inline::Color {
                color: *color,
                inner: map_inline(inner, f),
            }),
            Inline::Text(t) => push_text(&mut out, t),
            other => out.push(other.clone()),
        }
    }
    out
}

impl Document {
    /// A copy with every inline node rewritten by `f` (see `map_inline`: `Some(nodes)`
    /// replaces a node, `None` keeps it).
    pub fn map_inlines(&self, f: &mut dyn FnMut(&Inline) -> Option<Vec<Inline>>) -> Document {
        let rows = |r: &[Vec<Inline>], f: &mut dyn FnMut(&Inline) -> Option<Vec<Inline>>| {
            r.iter().map(|l| map_inline(l, f)).collect()
        };
        Document {
            blocks: self
                .blocks
                .iter()
                .map(|b| match b {
                    Block::Line(i) => Block::Line(map_inline(i, f)),
                    Block::Heading { level, text } => Block::Heading {
                        level: *level,
                        text: map_inline(text, f),
                    },
                    Block::Quote(r) => Block::Quote(rows(r, f)),
                    Block::List {
                        ordered,
                        start,
                        items,
                    } => Block::List {
                        ordered: *ordered,
                        start: *start,
                        items: rows(items, f),
                    },
                    Block::Code(t) => Block::Code(t.clone()),
                })
                .collect(),
        }
    }

    /// A copy in which every link whose address `drop` accepts is only its text (a service's
    /// own links, such as the "pill" of a mention, are not links for the reader).
    pub fn unlink(&self, drop: &dyn Fn(&str) -> bool) -> Document {
        self.map_inlines(&mut |n| match n {
            Inline::Link { url, label } if drop(url) => Some(map_inline(label, &mut |_| None)),
            _ => None,
        })
    }
}
