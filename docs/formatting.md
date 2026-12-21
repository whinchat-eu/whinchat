# Formatting messages

The composer can format text. Each service gets the formatting in the form it understands;
what a service or a conversation cannot show is sent as plain text, never dropped and never
mangled, and the composer says so before you send. Received formatting is read by one
allowlist sanitizer; nothing else reaches the screen.

The code is in `crates/whinchat-protocol/src/richtext/` (model, parser, degradation,
HTML reader and writer), one serializer file per backend (`rich_out.rs` for Teams,
`rich.rs` for Matrix, Talk and Telegram) and `crates/whinchat-gui/src/core/richsend.rs`
(the send path and the preview).

## Syntax

The composer text is the source. It is a small Markdown with two additions, and the
buttons and shortcuts of the formatting bar only type these marks for you.

| You type | You get |
|---|---|
| `**text**` | bold |
| `*text*` or `_text_` | italic (`__text__` is bold too) |
| `<u>text</u>` | underline |
| `~~text~~` | strike-through |
| `` `text` `` | inline code |
| ```` ``` ```` on a line of its own, code, ```` ``` ```` again | a code block |
| `> text` | a quote (one `>` per line) |
| `- text` or `* text` | a bulleted list |
| `1. text` | a numbered list (the first number is kept) |
| `# text`, `## text`, `### text` | a heading of level 1 to 3 |
| `[text](https://example.com/)` | a link with its own text |
| `https://example.com/` | an address; shown as a link, sent as plain text where links with text are not possible |
| `{color:red}text{/color}` | coloured text (palette below) |
| `\*` | a literal `*` (a backslash protects a character the syntax uses: `` ` * _ ~ [ ] < { \ ``, and `> # - +` or the dot of `1.` where a line starts) |

Any other backslash is text: `\\server\share` and `C:\Users` are sent as typed. Two
backslashes in a row stand for one only before a character the syntax uses (or at the end
of the text).

A mark that is not closed stays plain text. A mention is one unit: a mark inside its name
neither opens nor closes anything. Nesting stops at 6 levels. Only the first 8000
characters of a message are read as formatting; the rest is plain lines. An address is cut at
2000 characters. Raw HTML is never read from the composer: `<b>` is the text `<b>`, only
`<u>` and `</u>` are marks.

Shortcuts in the composer: Ctrl+B bold, Ctrl+I italic, Ctrl+U underline, Ctrl+E and
Ctrl+Shift+C code, Ctrl+Shift+X strike-through. While the composer has the focus,
Ctrl+Shift+C is code and not the contacts of the window. The same is in the buttons of the
formatting bar.

## Palette

Colours come from this list only. Any other name, and any other CSS colour in received HTML,
is not a colour: received colours are matched to the nearest entry, and the rest is plain
text. The values are readable on a light and on a dark theme.

| Name | Value |
|---|---|
| `red` | `#d13438` |
| `orange` | `#ca5010` |
| `green` | `#107c10` |
| `teal` | `#038387` |
| `blue` | `#0063b1` |
| `purple` | `#8764b8` |
| `pink` | `#c239b3` |
| `gray` (also `grey`) | `#69797e` |

The list lives in `Color` in the protocol crate; `FormatBar.qml` repeats it for the swatches
and a test keeps both in step.

## The formatting bar and the preview

* The bar sits above the text field. It shows a button only for what the service of the
  conversation shows (`caps.richText`); a conversation of a service with no formatting has
  no bar. "Aa" beside the field shows or hides it, and the choice is kept (setting
  `formatBar`, on by default).
* The "Preview" button shows the message as the other side will get it, after the
  degradation below.
* Before sending, a note under the field names the kinds that will arrive as plain text,
  for example "Formatting not supported here: strike-through, colour will be sent as plain
  text". It never blocks sending.
* Every button has an accessible name and a tooltip, and can be reached with Tab; Enter or
  Space presses it.

## What each service gets

| Kind | Teams (corp) | Matrix | Nextcloud Talk | Telegram |
|---|---|---|---|---|
| bold, italic | `b`, `i` | `strong`, `em` | `**`, `*` | entities `bold`, `italic` |
| underline | `u` | `u` | plain (marks are removed) | entity `underline` |
| strike-through | `s` | `del` | `~~` | entity `strikethrough` |
| inline code, code block | `code`, `pre` | `code`, `pre><code` | backticks, fence | entities `code`, `pre` |
| quote | `blockquote` | `blockquote` | `> ` | entity `block_quote` |
| lists | `ul`, `ol` | `ul`, `ol` | `- `, `N. ` | plain lines `- `, `N. ` |
| link with text | `a href` | `a href` | `[text](url)` | entity `text_url` |
| colour | `span style="color:#hex"` | `span data-mx-color` | plain | plain |
| headings | `h1` to `h3` | `h1` to `h3` | bold line | bold line |
| mention | Teams mention span and `mentions` property | `matrix.to` link | `@"id"` | entity `mentionName` |

Teams HTML goes through the same sanitizer as received Teams HTML (`html_safe`), so what
leaves is exactly what the program would accept. Matrix messages carry `format:
org.matrix.custom.html` and `formatted_body`, and the plain `body` is always the
degraded text, so clients without HTML show the same words. Telegram takes the text without
marks plus entities with UTF-16 offsets. Edits carry the same formatting as sends.

## What degrades, and how

A kind the service cannot show is rewritten into plain characters, in a form people read:

| Kind | Becomes |
|---|---|
| bold, italic, strike-through, code | the marks stay: `**x**`, `*x*`, `~~x~~`, `` `x` `` |
| code block | the fence lines stay |
| quote | lines start with `> ` |
| list | lines start with `- ` or `N. ` |
| link with text | `text (https://example.com/)` |
| heading | a bold line when the service shows bold, else a plain line |
| underline, colour | the text alone (there is no readable plain form) |

Formatting that is too large for a service is refused with a message and never sent
without it: Matrix allows 24 KiB of HTML, Telegram 500 entities (Teams has its own
limit). OpenPGP: an edit encrypts the same plain text a send does.

The note under the field lists every kind that took part. Nothing is dropped: the words,
addresses and mentions are all in the sent text. The marks that were kept as text are the
same ones typed, so the other side can read them as Markdown; the backslash that protects
a literal mark is removed on a service that shows no formatting, as the mark is no longer
special there.

## Incoming formatting

Matrix `formatted_body`, Teams message HTML and Telegram entities are turned into the same
document by the same reader, and from it into the source syntax above, which is the text of
the message in the interface. The reader keeps only: `b strong i em u s del strike code pre
blockquote ul ol li p br a h1 h2 h3 span`, links with `http`, `https` or `mailto` addresses
(no user information, no blanks, no control or direction marks), and `span` colours that
match the palette. Everything else, its attributes, scripts, styles, images, tables and
unknown tags, is dropped and the text inside stays. Matrix reply fallbacks are removed. The
reader is bounded: 256 KiB of HTML, 200 open elements, 8 open marks, 20000
blocks, 64 KiB of link addresses and 2048 marks written again on a following line. A link
or mark that runs over a line break (`<br>`) is written once for its first line, so the
text never grows beyond a small multiple of the HTML. Addresses need an ASCII host name
(letters, digits, hyphens), a port up to 65535 and, for `mailto:`, no `?query`. Text from messages without formatting is shown as received.

The interface renders the document with underline, headings, ordered lists and palette
colours; links open only after the confirmation that shows the real address.

## Limits and testing

* The parser is quadratic in the worst case for an unclosed mark, bounded by the 8000
  character limit.
* Fuzz target `richtext_parse` (`docs/fuzzing.md`) and the hostile-input tests in
  `richtext/tests.rs`, the backend serializer tests and `tools/run-gui-tests.sh`
  (`tst_format.qml`) cover the code.
* Demo accounts differ on purpose: the first shows everything, the second shows only bold,
  italic, code and links, the third nothing, so every degradation can be tried with
  `whinchat --demo`.
