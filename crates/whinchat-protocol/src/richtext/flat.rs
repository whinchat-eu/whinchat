//! A document as plain text plus the ranges of its formatting, for services that take
//! entities instead of markup (Telegram), and the plain text fallback of the others.

use super::{Block, Color, Document, Inline};
use crate::model::{AccountId, Mention};

/// What a [`Span`] marks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpanKind {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    CodeBlock,
    Quote,
    Link(String),
    Color(Color),
    Heading(u8),
}

/// A range of [`Flat::text`], counted in characters (Unicode scalar values). Spans come
/// outer before inner, by start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub len: usize,
    pub kind: SpanKind,
}

/// The plain text of a document with its formatting and mentions as ranges of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flat {
    pub text: String,
    pub spans: Vec<Span>,
    pub mentions: Vec<Mention>,
}

struct Writer {
    out: Flat,
    chars: usize,
    link_urls: bool,
}

impl Writer {
    fn push(&mut self, t: &str) {
        self.out.text.push_str(t);
        self.chars += t.chars().count();
    }

    /// Runs `f` and records `kind` over what it wrote.
    fn span(&mut self, kind: SpanKind, f: impl FnOnce(&mut Self)) {
        let at = self.out.spans.len();
        let start = self.chars;
        self.out.spans.push(Span {
            start,
            len: 0,
            kind,
        });
        f(self);
        let len = self.chars - start;
        if len == 0 {
            self.out.spans.remove(at);
            // Spans written inside an empty one are empty too.
        } else {
            self.out.spans[at].len = len;
        }
    }

    fn inline(&mut self, nodes: &[Inline]) {
        for n in nodes {
            match n {
                Inline::Text(t) => self.push(t),
                Inline::Mention { text, id } => {
                    let start = self.chars;
                    self.push(text);
                    self.out.mentions.push(Mention {
                        start,
                        len: self.chars - start,
                        account_or_user_id: AccountId(id.clone()),
                    });
                }
                Inline::Bold(i) => self.span(SpanKind::Bold, |w| w.inline(i)),
                Inline::Italic(i) => self.span(SpanKind::Italic, |w| w.inline(i)),
                Inline::Underline(i) => self.span(SpanKind::Underline, |w| w.inline(i)),
                Inline::Strike(i) => self.span(SpanKind::Strike, |w| w.inline(i)),
                Inline::Color { color, inner } => {
                    self.span(SpanKind::Color(*color), |w| w.inline(inner));
                }
                Inline::Code(t) => self.span(SpanKind::Code, |w| w.push(t)),
                Inline::Link { url, label } => {
                    let before = self.out.text.len();
                    self.span(SpanKind::Link(url.clone()), |w| w.inline(label));
                    if self.link_urls && self.out.text[before..] != *url {
                        self.push(" (");
                        self.push(url);
                        self.push(")");
                    }
                }
            }
        }
    }

    fn line_break(&mut self, first: &mut bool) {
        if !*first {
            self.push("\n");
        }
        *first = false;
    }
}

impl Document {
    /// The text without markup and the ranges of the formatting. Lists keep their
    /// `- ` and `1. ` prefixes, a quote and a code block are their lines; with
    /// `link_urls` a link whose text is not its address reads `text (address)`.
    pub fn flat(&self, link_urls: bool) -> Flat {
        let mut w = Writer {
            out: Flat::default(),
            chars: 0,
            link_urls,
        };
        let mut first = true;
        for b in &self.blocks {
            match b {
                Block::Line(i) => {
                    w.line_break(&mut first);
                    w.inline(i);
                }
                Block::Heading { level, text } => {
                    w.line_break(&mut first);
                    w.span(SpanKind::Heading(*level), |w| w.inline(text));
                }
                Block::Quote(rows) => {
                    w.line_break(&mut first);
                    w.span(SpanKind::Quote, |w| {
                        for (k, r) in rows.iter().enumerate() {
                            if k > 0 {
                                w.push("\n");
                            }
                            w.inline(r);
                        }
                    });
                }
                Block::Code(t) => {
                    w.line_break(&mut first);
                    w.span(SpanKind::CodeBlock, |w| w.push(t));
                }
                Block::List {
                    ordered,
                    start,
                    items,
                } => {
                    for (k, it) in items.iter().enumerate() {
                        w.line_break(&mut first);
                        if *ordered {
                            w.push(&format!("{}. ", start.saturating_add(k as u32)));
                        } else {
                            w.push("- ");
                        }
                        w.inline(it);
                    }
                }
            }
        }
        w.out
    }

    /// The text of the document without markup (what a service that shows no formatting
    /// gets), links as `text (address)`.
    pub fn to_plain(&self) -> String {
        self.flat(true).text
    }

    /// How many blocks and inline nodes the document holds (for limits on the wire).
    pub fn node_count(&self) -> usize {
        fn inl(n: &[Inline]) -> usize {
            n.iter()
                .map(|i| {
                    1 + match i {
                        Inline::Bold(c)
                        | Inline::Italic(c)
                        | Inline::Underline(c)
                        | Inline::Strike(c) => inl(c),
                        Inline::Link { label, .. } => inl(label),
                        Inline::Color { inner, .. } => inl(inner),
                        _ => 0,
                    }
                })
                .sum()
        }
        self.blocks
            .iter()
            .map(|b| {
                1 + match b {
                    Block::Line(i) => inl(i),
                    Block::Heading { text, .. } => inl(text),
                    Block::Quote(r) => r.iter().map(|l| 1 + inl(l)).sum(),
                    Block::Code(_) => 0,
                    Block::List { items, .. } => items.iter().map(|l| 1 + inl(l)).sum(),
                }
            })
            .sum()
    }

    /// Whether the document has no text at all.
    pub fn is_blank(&self) -> bool {
        self.flat(false).text.trim().is_empty()
    }
}
