//! Link previews: what a page says about itself, as short plain strings.
//!
//! The HTML is read with html5ever's tokenizer (the same one the Teams
//! backend's sanitiser uses), so the reading rules are a browser's: a `<meta>`
//! inside a script, style or comment is not a tag. Nothing of the page is
//! passed on except the strings below; no markup, no script, no address except
//! one `https` picture address that is not a local one.

use std::cell::RefCell;
use std::net::IpAddr;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use whinchat_ipc::decoder::LinkPreview;

const MAX_TITLE: usize = 200;
const MAX_DESCRIPTION: usize = 500;
const MAX_SITE: usize = 100;
const MAX_URL: usize = 2048;
/// What is kept raw per field before cleaning.
const MAX_RAW: usize = 8192;

#[derive(Default)]
struct State {
    in_title: bool,
    title: String,
    og_title: Option<String>,
    og_description: Option<String>,
    og_site: Option<String>,
    og_image: Option<String>,
    tw_title: Option<String>,
    tw_description: Option<String>,
    tw_image: Option<String>,
    description: Option<String>,
    /// The body has started: the head's tags are over.
    done: bool,
}

struct Sink(RefCell<State>);

fn raw_kind(name: &str) -> Option<RawKind> {
    match name {
        "script" => Some(RawKind::ScriptData),
        "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript" => Some(RawKind::Rawtext),
        "title" | "textarea" => Some(RawKind::Rcdata),
        _ => None,
    }
}

fn set(slot: &mut Option<String>, value: &str) {
    if slot.is_none() {
        *slot = Some(value.chars().take(MAX_RAW).collect());
    }
}

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut st = self.0.borrow_mut();
        if st.done {
            return TokenSinkResult::Continue;
        }
        match token {
            Token::TagToken(tag) => return tag_token(&mut st, &tag),
            Token::CharacterTokens(t) if st.in_title && st.title.len() < MAX_RAW => {
                st.title.push_str(&t);
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn tag_token(st: &mut State, tag: &Tag) -> TokenSinkResult<()> {
    let name = &*tag.name;
    if tag.kind == TagKind::EndTag {
        if name == "title" {
            st.in_title = false;
        } else if name == "head" {
            st.done = true;
        }
        return TokenSinkResult::Continue;
    }
    match name {
        "body" | "frameset" => st.done = true,
        "title" if !tag.self_closing && st.title.is_empty() => st.in_title = true,
        "meta" => {
            let attr = |n: &str| {
                tag.attrs
                    .iter()
                    .find(|a| &*a.name.local == n)
                    .map(|a| &*a.value)
            };
            if let (Some(key), Some(content)) =
                (attr("property").or_else(|| attr("name")), attr("content"))
            {
                match key.to_ascii_lowercase().as_str() {
                    "og:title" => set(&mut st.og_title, content),
                    "og:description" => set(&mut st.og_description, content),
                    "og:site_name" => set(&mut st.og_site, content),
                    "og:image" | "og:image:secure_url" => set(&mut st.og_image, content),
                    "twitter:title" => set(&mut st.tw_title, content),
                    "twitter:description" => set(&mut st.tw_description, content),
                    "twitter:image" | "twitter:image:src" => set(&mut st.tw_image, content),
                    "description" => set(&mut st.description, content),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    if tag.self_closing {
        return TokenSinkResult::Continue;
    }
    raw_kind(name).map_or(TokenSinkResult::Continue, TokenSinkResult::RawData)
}

/// A line of plain text: no control or direction characters, spaces collapsed,
/// at most `max` characters.
pub fn clean(s: &str, max: usize) -> Option<String> {
    let mut out = String::new();
    let mut space = false;
    for c in s.chars() {
        let invisible = matches!(
            c,
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{061c}'
        );
        if invisible {
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            // Control characters other than line breaks and tabs vanish; the
            // whitespace ones become one space.
            if c.is_whitespace() {
                space = !out.is_empty();
            }
            continue;
        }
        // The space before a character counts too: no more than `max`, no space at the end.
        if out.chars().count() + usize::from(space) >= max {
            break;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    (!out.is_empty()).then_some(out)
}

/// An `https` address of a picture on a public-looking host, or nothing.
pub fn picture_url(s: &str) -> Option<String> {
    let u = s.trim();
    if u.len() > MAX_URL
        || u.chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let rest = u
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("https://"))
        .map(|_| &u[8..])?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = match authority.strip_prefix('[') {
        Some(_) => return None, // an IPv6 literal is no public picture host
        None => authority.rsplit_once(':').map_or(authority, |(h, _)| h),
    }
    .trim_end_matches('.')
    .to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
    {
        return None;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        let public = match ip {
            IpAddr::V4(v4) => {
                !(v4.is_private()
                    || v4.is_loopback()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.octets()[0] == 0
                    || (v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1])))
            }
            IpAddr::V6(_) => false,
        };
        if !public {
            return None;
        }
    }
    Some(u.to_string())
}

pub fn extract(html: &[u8]) -> LinkPreview {
    extract_with(html, picture_url)
}

/// As [`extract`]; `picture` turns the raw picture address of the page into the one that is
/// passed on (or nothing). [`picture_url`] takes only absolute addresses; the page parser
/// resolves relative ones against the address of the page first.
pub fn extract_with(html: &[u8], picture: impl Fn(&str) -> Option<String>) -> LinkPreview {
    let html = &html[..html.len().min(whinchat_ipc::decoder::MAX_HTML_BYTES)];
    let text = String::from_utf8_lossy(html);
    let sink = Sink(RefCell::new(State::default()));
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(&text));
    let tok = Tokenizer::new(sink, TokenizerOpts::default());
    let _ = tok.feed(&input);
    tok.end();
    let st = tok.sink.0.into_inner();
    let pick = |a: &Option<String>, b: &Option<String>, c: Option<&str>, max| {
        [a.as_deref(), b.as_deref(), c]
            .into_iter()
            .flatten()
            .find_map(|s| clean(s, max))
    };
    LinkPreview {
        title: pick(&st.og_title, &st.tw_title, Some(&st.title), MAX_TITLE),
        description: pick(
            &st.og_description,
            &st.tw_description,
            st.description.as_deref(),
            MAX_DESCRIPTION,
        ),
        site_name: st.og_site.as_deref().and_then(|s| clean(s, MAX_SITE)),
        image_url: [st.og_image.as_deref(), st.tw_image.as_deref()]
            .into_iter()
            .flatten()
            .find_map(picture),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_open_graph_tags_and_the_title() {
        let p = extract(
            br#"<html><head><title> Plain  title </title>
            <meta property="og:title" content="Shared &amp; title">
            <meta property="og:description" content="Line one
              line two">
            <meta property="og:site_name" content="Example">
            <meta property="og:image" content="https://img.example.invalid/a.png">
            </head><body><meta property="og:title" content="late"></body></html>"#,
        );
        assert_eq!(p.title.as_deref(), Some("Shared & title"));
        assert_eq!(p.description.as_deref(), Some("Line one line two"));
        assert_eq!(p.site_name.as_deref(), Some("Example"));
        assert_eq!(
            p.image_url.as_deref(),
            Some("https://img.example.invalid/a.png")
        );
        let t = extract(b"<title>Only a title</title>");
        assert_eq!(t.title.as_deref(), Some("Only a title"));
        assert_eq!(t.description, None);
    }

    #[test]
    fn markup_in_scripts_and_comments_is_no_tag() {
        let p = extract(
            br#"<head><script>document.write('<meta property="og:title" content="evil">')</script>
            <!-- <meta property="og:title" content="comment"> -->
            <style>@import "<meta property=og:title content=css>"</style>
            <title>Real</title></head>"#,
        );
        assert_eq!(p.title.as_deref(), Some("Real"));
    }

    #[test]
    fn strings_are_plain_and_short() {
        assert_eq!(
            clean("a\u{202e}b\u{0}c\td\u{a0}e", 50).as_deref(),
            Some("abc d e")
        );
        assert_eq!(clean("   ", 10), None);
        assert_eq!(clean(&"x".repeat(1000), 20).unwrap().chars().count(), 20);
        let p = extract(format!("<title>{}</title>", "é".repeat(5000)).as_bytes());
        assert_eq!(p.title.unwrap().chars().count(), MAX_TITLE);
        // Markup in an attribute value is only text.
        let q = extract(br#"<meta property="og:title" content="<img src=x onerror=alert(1)>">"#);
        assert_eq!(q.title.as_deref(), Some("<img src=x onerror=alert(1)>"));
    }

    #[test]
    fn a_space_at_the_cut_does_not_go_over_the_limit() {
        // Found by fuzzing: the space was added before the character and the limit checked
        // after it, so a cut after a space gave max + 1 characters, and with four-byte
        // characters an answer that the interface takes for a crash of the decoder.
        let wide = format!("{} \u{1d538}\u{1d538}", "\u{1d538}".repeat(MAX_TITLE - 1));
        let t = clean(&wide, MAX_TITLE).unwrap();
        assert_eq!(t.chars().count(), MAX_TITLE - 1);
        assert!(t.len() <= MAX_TITLE * 4 && !t.ends_with(' '));
        let ascii = format!("{} b", "a".repeat(MAX_TITLE - 1));
        assert_eq!(clean(&ascii, MAX_TITLE).unwrap(), "a".repeat(MAX_TITLE - 1));
        let fits = format!("{} bc", "a".repeat(MAX_TITLE - 2));
        assert_eq!(
            clean(&fits, MAX_TITLE).unwrap(),
            format!("{} b", "a".repeat(MAX_TITLE - 2))
        );
    }

    #[test]
    fn only_public_https_pictures() {
        for ok in [
            "https://cdn.example.invalid/x.jpg",
            "https://8.8.8.8/x.png",
            "HTTPS://A.example.invalid:8443/p?q=1",
        ] {
            assert!(picture_url(ok).is_some(), "{ok}");
        }
        for bad in [
            "http://cdn.example.invalid/x.jpg",
            "javascript:alert(1)",
            "data:image/png;base64,AAAA",
            "https://user:pw@cdn.example.invalid/x",
            "https://localhost/x",
            "https://127.0.0.1/x",
            "https://10.0.0.5/x",
            "https://192.168.1.1/x",
            "https://169.254.169.254/latest",
            "https://100.64.0.1/x",
            "https://[::1]/x",
            "https://printer.local/x",
            "https://a b.example.invalid/x",
            "https:///x",
            "//cdn.example.invalid/x.jpg",
            "",
        ] {
            assert!(picture_url(bad).is_none(), "{bad}");
        }
        assert!(picture_url(&format!("https://a.example.invalid/{}", "x".repeat(3000))).is_none());
    }

    #[test]
    fn garbage_does_not_panic() {
        for input in [
            &b""[..],
            b"<",
            b"<<<<>>>>",
            b"<meta",
            b"\xff\xfe\x00<title>",
            b"<title><title><title>",
        ] {
            let _ = extract(input);
        }
    }
}
