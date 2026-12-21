// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! HTTP API clients of the backend.

pub mod app_details;
pub mod better_together;
pub mod calendar_graph;
pub mod channel_meetings;
pub mod channels;
pub mod chat;
pub mod chat_notes;
pub mod chat_shared;
pub mod chat_sync;
pub mod client;
pub mod contacts;
pub mod custom_emoji;
pub mod directory;
pub mod disk_cache;
pub mod downloads;
pub mod drive_speed;
pub mod ecs;
pub mod emoticons;
pub mod files;
pub mod link_unfurl;
pub mod me;
pub mod messages;
pub mod msgactions;
pub mod outbox;
pub mod personal_files;
pub mod presence;
pub mod quick_views;
pub mod reader_text;
pub mod sharing;
pub mod store_content;
pub mod tab_add;
pub mod tabs;
pub mod team_create;
pub mod teams;
pub mod url_preview;

pub use chat::{forget_kept_names, strip_html};

/// JavaScript's `encodeURIComponent`, for one URL path segment taken from
/// data (a conversation, thread, message, tab or app id). Keeps ASCII
/// alphanumerics and `-_.!~*'()`, and writes every other byte of the UTF-8
/// form as `%XX` (uppercase hex), so `/`, `?`, `#`, `:` and `@` can't change
/// which resource a request hits. `.` is kept, so `..` stays `..`; callers
/// put ids into a path, never a bare `..`.
pub fn path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The value of attribute `name` in one tag (`<img ...>`, `<a ...>`), as
/// written, or None. Attributes are read in order and matched by their
/// whole name (without case), so `data-src` never answers for `src`, nor
/// `alt="x src=y"`'s text; only a `name=value` pair counts.
pub fn tag_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let b = tag.as_bytes();
    let mut i = 0;
    if b.first() == Some(&b'<') {
        i = 1;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' && b[i] != b'/' {
            i += 1;
        }
    }
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        if i >= b.len() || b[i] == b'>' {
            return None;
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        let n = &tag[start..i];
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if b.get(i) != Some(&b'=') {
            if i == start {
                i += 1;
            }
            continue;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = match b.get(i) {
            Some(&q) if q == b'"' || q == b'\'' => {
                let end = tag[i + 1..]
                    .find(q as char)
                    .map_or(tag.len(), |e| i + 1 + e);
                let v = &tag[i + 1..end];
                i = (end + 1).min(tag.len());
                v
            }
            _ => {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                &tag[vs..i]
            }
        };
        if n.eq_ignore_ascii_case(name) {
            return Some(value);
        }
    }
    None
}

/// A remote https picture address the front end may load as it is: on a host
/// `host_ok` accepts, with no user info, port, backslash, whitespace or
/// control character, and written out again as parsed. The check here
/// parses as browsers do (WHATWG), but the front end's Image and text documents load
/// through the toolkit's `QUrl`, which reads some addresses differently: in
/// `https://allowed\@other/x.gif` this check sees `allowed` and the UI toolkit fetches
/// `other`. Without those characters both read one host.
pub fn qt_picture_url(url: &str, host_ok: impl Fn(&str) -> bool) -> Option<String> {
    let raw = url.trim();
    if raw
        .chars()
        .any(|c| c == '\\' || c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let u = url::Url::parse(raw).ok()?;
    (u.scheme() == "https"
        && u.username().is_empty()
        && u.password().is_none()
        && u.port().is_none()
        && u.host_str().is_some_and(host_ok))
    .then(|| u.to_string())
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod path_segment_tests {
    use super::path_segment;

    #[test]
    fn encodes_like_encode_uri_component() {
        assert_eq!(path_segment("19:abc@thread.v2"), "19%3Aabc%40thread.v2");
        assert_eq!(path_segment("a/b?c#d"), "a%2Fb%3Fc%23d");
        assert_eq!(path_segment("a b+c%"), "a%20b%2Bc%25");
        assert_eq!(path_segment("-_.!~*'()"), "-_.!~*'()");
        assert_eq!(path_segment("1700000000000"), "1700000000000");
        // `.` is unreserved, so a bare `..` passes through unchanged.
        assert_eq!(path_segment(".."), "..");
        // Non-ASCII: each UTF-8 byte as %XX.
        assert_eq!(path_segment("é"), "%C3%A9");
        assert_eq!(path_segment("日"), "%E6%97%A5");
        assert_eq!(path_segment(""), "");
    }
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tag_attr_tests {
    use super::tag_attr;

    #[test]
    fn an_attribute_is_read_by_its_whole_name() {
        let tag = r#"<img data-src="https://a.example/x" src="data:image/png;base64,AA==" alt="x src=y" data-href='https://b.example'>"#;
        assert_eq!(tag_attr(tag, "src"), Some("data:image/png;base64,AA=="));
        assert_eq!(tag_attr(tag, "data-src"), Some("https://a.example/x"));
        assert_eq!(tag_attr(tag, "alt"), Some("x src=y"));
        assert_eq!(tag_attr(tag, "href"), None);
        assert_eq!(tag_attr(r#"<img data-src="x""#, "src"), None);
        assert_eq!(
            tag_attr("<a HREF=https://c.example/ title=t>", "href"),
            Some("https://c.example/")
        );
        assert_eq!(tag_attr(r#"<img src = "é.png">"#, "src"), Some("é.png"));
        assert_eq!(tag_attr("<input disabled src=x>", "disabled"), None);
        assert_eq!(
            tag_attr(r#"<img src="unterminated"#, "src"),
            Some("unterminated")
        );
        assert_eq!(tag_attr("", "src"), None);
    }
}
