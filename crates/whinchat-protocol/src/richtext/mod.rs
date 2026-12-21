//! Formatted text for messages: one small document model, the syntax the composer
//! reads, and the conversions to what each service understands.
//!
//! The pieces:
//!
//! * [`Document`]: blocks (lines, headings 1-3, quotes, code blocks, lists) of inline
//!   spans (bold, italic, underline, strike, code, links with text, colour from the
//!   fixed [`Color`] palette, mentions).
//! * [`parse`](Document::parse): the composer's source syntax (a Markdown subset with
//!   `<u>` and `{color:name}`; see `docs/formatting.md`) to a document. Total: no input
//!   panics, nesting and size are bounded.
//! * [`degrade`](Document::degrade): rewrites what a service cannot show into plain
//!   text (visible marks, `- ` lines, `text (url)`) and says what that was.
//! * [`flat`](Document::flat): plain text with the ranges of the formatting, for services
//!   that take entities (Telegram).
//! * [`to_html`](Document::to_html) and [`from_html`](Document::from_html): the
//!   HTML dialects of Matrix and Teams. `from_html` is the one allowlist sanitizer for
//!   incoming rich text: it builds a document from what it understands and drops the
//!   rest, and everything written again is escaped.
//! * [`to_source`](Document::to_source): a document as source syntax, which is how a
//!   received message reaches the interface (`Message::text` is always source syntax).

mod degrade;
mod flat;
mod html;
mod parse;
mod source;

pub use degrade::Lost;
pub use flat::{Flat, Span, SpanKind};
pub use html::{Dialect, MAX_HTML_BYTES};
pub use parse::{MAX_DEPTH, MAX_PARSE_CHARS, MAX_URL_CHARS, safe_link, safe_url};

use crate::model::RichText;

/// The text colours a message may carry: a fixed palette, so a colour never
/// hides text on a dark or light background and nothing but these names crosses
/// the wire.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Color {
    Red,
    Orange,
    Green,
    Teal,
    Blue,
    Purple,
    Pink,
    Gray,
}

impl Color {
    /// The palette in a fixed order.
    pub const ALL: [Color; 8] = [
        Color::Red,
        Color::Orange,
        Color::Green,
        Color::Teal,
        Color::Blue,
        Color::Purple,
        Color::Pink,
        Color::Gray,
    ];

    /// The name used in the source syntax and on the wire.
    pub const fn name(self) -> &'static str {
        match self {
            Color::Red => "red",
            Color::Orange => "orange",
            Color::Green => "green",
            Color::Teal => "teal",
            Color::Blue => "blue",
            Color::Purple => "purple",
            Color::Pink => "pink",
            Color::Gray => "gray",
        }
    }

    /// The colour with this name (ASCII case ignored); `grey` is `gray`.
    pub fn from_name(name: &str) -> Option<Color> {
        let n = name.trim().to_ascii_lowercase();
        if n == "grey" {
            return Some(Color::Gray);
        }
        Color::ALL.into_iter().find(|c| c.name() == n)
    }

    /// The RGB value, readable on a light and on a dark background.
    pub const fn rgb(self) -> [u8; 3] {
        match self {
            Color::Red => [0xd1, 0x34, 0x38],
            Color::Orange => [0xca, 0x50, 0x10],
            Color::Green => [0x10, 0x7c, 0x10],
            Color::Teal => [0x03, 0x83, 0x87],
            Color::Blue => [0x00, 0x63, 0xb1],
            Color::Purple => [0x87, 0x64, 0xb8],
            Color::Pink => [0xc2, 0x39, 0xb3],
            Color::Gray => [0x69, 0x79, 0x7e],
        }
    }

    /// `#rrggbb`.
    pub fn hex(self) -> String {
        let [r, g, b] = self.rgb();
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    /// The palette colour nearest to `rgb`, or `None` when none is near (black, white,
    /// pale tints): then the text stays in the default colour.
    pub fn nearest(rgb: [u8; 3]) -> Option<Color> {
        let spread =
            rgb.iter().max().copied().unwrap_or(0) - rgb.iter().min().copied().unwrap_or(0);
        let mean = rgb.iter().map(|c| u32::from(*c)).sum::<u32>() / 3;
        // Black, white and the greys of ordinary text are "no colour", not "gray".
        if spread < 24 && !(90..=190).contains(&mean) {
            return None;
        }
        let dist = |c: Color| -> u32 {
            let p = c.rgb();
            (0..3)
                .map(|i| u32::from(p[i].abs_diff(rgb[i])).pow(2))
                .sum()
        };
        let best = Color::ALL.into_iter().min_by_key(|c| dist(*c))?;
        (dist(best) <= 3 * 90 * 90).then_some(best)
    }

    /// A CSS colour (`#rgb`, `#rrggbb`, `rgb(r, g, b)` or a colour name) as the palette
    /// colour nearest to it, or `None`.
    pub fn from_css(value: &str) -> Option<Color> {
        let v = value.trim().to_ascii_lowercase();
        if v.len() > 40 {
            return None;
        }
        if let Some(hex) = v.strip_prefix('#') {
            let digit = |i: usize| u8::from_str_radix(hex.get(i..=i)?, 16).ok();
            let pair = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
            let rgb = match hex.len() {
                3 => [digit(0)? * 17, digit(1)? * 17, digit(2)? * 17],
                6 | 8 => [pair(0)?, pair(2)?, pair(4)?],
                _ => return None,
            };
            return Color::nearest(rgb);
        }
        if let Some(args) = v.strip_prefix("rgb").and_then(|r| {
            let r = r.strip_prefix('a').unwrap_or(r);
            r.strip_prefix('(')?.strip_suffix(')')
        }) {
            let mut it = args.split([',', ' ', '/']).filter(|s| !s.is_empty());
            let mut next = || it.next()?.trim_end_matches('%').parse::<f32>().ok();
            let rgb = [next()?, next()?, next()?].map(|x| x.clamp(0.0, 255.0) as u8);
            return Color::nearest(rgb);
        }
        match v.as_str() {
            "crimson" | "firebrick" => Some(Color::Red),
            "darkorange" => Some(Color::Orange),
            "lime" | "darkgreen" | "forestgreen" => Some(Color::Green),
            "cyan" | "aqua" | "darkcyan" => Some(Color::Teal),
            "navy" | "royalblue" | "darkblue" => Some(Color::Blue),
            "violet" | "indigo" => Some(Color::Purple),
            "magenta" | "fuchsia" | "hotpink" => Some(Color::Pink),
            "silver" | "dimgray" | "dimgrey" => Some(Color::Gray),
            _ => Color::from_name(&v),
        }
    }
}

/// The deepest nesting of spans that is read from the wire (and from a file). The parser stops
/// at [`MAX_DEPTH`]; this is the bound for what somebody else encoded, so that a hostile input
/// of a few hundred kilobytes cannot make the decoder recurse until the stack is gone.
pub const MAX_NESTING: usize = 32;

/// A span inside a line.
#[derive(serde::Serialize, Clone, Debug, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    /// A mentioned person: the text that shows it and the backend's id.
    Mention {
        text: String,
        id: String,
    },
    Bold(Vec<Inline>),
    Italic(Vec<Inline>),
    Underline(Vec<Inline>),
    Strike(Vec<Inline>),
    Code(String),
    Link {
        /// An `http`, `https` or `mailto` address ([`safe_link`]).
        url: String,
        label: Vec<Inline>,
    },
    Color {
        color: Color,
        inner: Vec<Inline>,
    },
}

/// The same shape as [`Inline`] (same variants in the same order, so the same bytes); reading
/// goes through it, with a count of how deep the reading is.
#[derive(serde::Deserialize)]
#[serde(rename = "Inline")]
enum InlineShape {
    Text(String),
    Mention { text: String, id: String },
    Bold(Vec<Inline>),
    Italic(Vec<Inline>),
    Underline(Vec<Inline>),
    Strike(Vec<Inline>),
    Code(String),
    Link { url: String, label: Vec<Inline> },
    Color { color: Color, inner: Vec<Inline> },
}

impl From<InlineShape> for Inline {
    fn from(s: InlineShape) -> Self {
        match s {
            InlineShape::Text(t) => Inline::Text(t),
            InlineShape::Mention { text, id } => Inline::Mention { text, id },
            InlineShape::Bold(c) => Inline::Bold(c),
            InlineShape::Italic(c) => Inline::Italic(c),
            InlineShape::Underline(c) => Inline::Underline(c),
            InlineShape::Strike(c) => Inline::Strike(c),
            InlineShape::Code(t) => Inline::Code(t),
            InlineShape::Link { url, label } => Inline::Link { url, label },
            InlineShape::Color { color, inner } => Inline::Color { color, inner },
        }
    }
}

thread_local! {
    /// How many `Inline` values the reading on this thread is inside of.
    static READING_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts one level of reading; the count goes down again when it is dropped (also on errors).
struct Depth;

impl Depth {
    fn enter() -> Option<Self> {
        READING_DEPTH.with(|d| {
            (d.get() < MAX_NESTING).then(|| {
                d.set(d.get() + 1);
                Depth
            })
        })
    }
}

impl Drop for Depth {
    fn drop(&mut self) {
        READING_DEPTH.with(|d| d.set(d.get() - 1));
    }
}

impl<'de> serde::Deserialize<'de> for Inline {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let _level = Depth::enter()
            .ok_or_else(|| serde::de::Error::custom("spans are nested too deeply"))?;
        <InlineShape as serde::Deserialize>::deserialize(deserializer).map(Inline::from)
    }
}

/// A block of a document.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// One line of the source; an empty one is a blank line.
    Line(Vec<Inline>),
    /// Level 1 to 3.
    Heading { level: u8, text: Vec<Inline> },
    /// Quoted lines.
    Quote(Vec<Vec<Inline>>),
    /// Lines of code, shown as they are.
    Code(String),
    List {
        ordered: bool,
        /// The number of the first item of an ordered list.
        start: u32,
        items: Vec<Vec<Inline>>,
    },
}

/// A formatted message text.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    pub blocks: Vec<Block>,
}

/// The kinds of formatting, one per switch of [`RichText`] (both list kinds are `Lists`).
#[derive(
    serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    CodeBlock,
    Quote,
    Lists,
    Links,
    Color,
    Headings,
}

impl Kind {
    pub const ALL: [Kind; 11] = [
        Kind::Bold,
        Kind::Italic,
        Kind::Underline,
        Kind::Strike,
        Kind::Code,
        Kind::CodeBlock,
        Kind::Quote,
        Kind::Lists,
        Kind::Links,
        Kind::Color,
        Kind::Headings,
    ];

    /// A stable name: the key part of the interface texts and the wire name.
    pub const fn name(self) -> &'static str {
        match self {
            Kind::Bold => "bold",
            Kind::Italic => "italic",
            Kind::Underline => "underline",
            Kind::Strike => "strike",
            Kind::Code => "code",
            Kind::CodeBlock => "code_block",
            Kind::Quote => "quote",
            Kind::Lists => "lists",
            Kind::Links => "links",
            Kind::Color => "color",
            Kind::Headings => "headings",
        }
    }

    /// Whether a service with these capabilities shows this kind.
    pub const fn supported(self, caps: &RichText) -> bool {
        match self {
            Kind::Bold => caps.bold,
            Kind::Italic => caps.italic,
            Kind::Underline => caps.underline,
            Kind::Strike => caps.strike,
            Kind::Code => caps.code,
            Kind::CodeBlock => caps.code_block,
            Kind::Quote => caps.quote,
            Kind::Lists => caps.lists,
            Kind::Links => caps.links,
            Kind::Color => caps.color,
            Kind::Headings => caps.headings,
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_hostile;
