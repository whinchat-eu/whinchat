//! The typed GIF-search interface on top of the raw call. The plugin's answer is untrusted
//! input: it is parsed strictly, bounded, and every URL in it must be https without
//! credentials. The UI must show `title` as plain text.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::runtime::{CallContext, Error as RunError, Plugin, Runtime};

pub const MAX_QUERY_CHARS: usize = 100;
const MAX_RESULTS: usize = 20;
const MAX_TITLE_CHARS: usize = 120;
const MAX_URL_BYTES: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GifHit {
    pub title: String,
    pub url: String,
    pub preview_url: String,
}

#[derive(Debug)]
pub enum Error {
    BadQuery,
    Run(RunError),
    /// The plugin answered with an error text of its own.
    Plugin(String),
    /// The answer does not follow the interface.
    BadAnswer(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadQuery => write!(
                f,
                "the search text is empty, too long or has control characters"
            ),
            Error::Run(e) => write!(f, "{e}"),
            Error::Plugin(e) => write!(f, "plugin reports: {e}"),
            Error::BadAnswer(w) => write!(f, "plugin answer rejected: {w}"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Serialize)]
struct Request<'a> {
    op: &'static str,
    query: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    #[serde(default)]
    results: Vec<RawHit>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHit {
    title: String,
    url: String,
    preview_url: String,
}

/// Runs a search through the plugin.
pub fn search(
    rt: &Runtime,
    plugin: &Plugin,
    ctx: &CallContext,
    query: &str,
) -> Result<Vec<GifHit>, Error> {
    let q = query.trim();
    if q.is_empty() || q.chars().count() > MAX_QUERY_CHARS || q.chars().any(char::is_control) {
        return Err(Error::BadQuery);
    }
    let request = serde_json::to_vec(&Request {
        op: "search",
        query: q,
    })
    .map_err(|_| Error::BadQuery)?;
    let out = plugin.call(rt, &request, ctx).map_err(Error::Run)?;
    parse_response(&out.response)
}

/// Validates a plugin answer.
pub fn parse_response(bytes: &[u8]) -> Result<Vec<GifHit>, Error> {
    let a: Answer =
        serde_json::from_slice(bytes).map_err(|_| Error::BadAnswer("not the expected JSON"))?;
    if let Some(e) = a.error {
        return Err(Error::Plugin(
            e.chars().filter(|c| !c.is_control()).take(120).collect(),
        ));
    }
    if a.results.len() > MAX_RESULTS {
        return Err(Error::BadAnswer("too many results"));
    }
    a.results
        .into_iter()
        .map(|h| {
            if h.title.chars().count() > MAX_TITLE_CHARS || h.title.chars().any(char::is_control) {
                return Err(Error::BadAnswer("title"));
            }
            if !https_url(&h.url) || !https_url(&h.preview_url) {
                return Err(Error::BadAnswer("url"));
            }
            Ok(GifHit {
                title: h.title,
                url: h.url,
                preview_url: h.preview_url,
            })
        })
        .collect()
}

fn https_url(s: &str) -> bool {
    s.len() <= MAX_URL_BYTES
        && !s.bytes().any(|b| b.is_ascii_control() || b == b' ')
        && url::Url::parse(s).is_ok_and(|u| {
            u.scheme() == "https"
                && u.username().is_empty()
                && u.password().is_none()
                && u.host_str().is_some()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIT: &str = r#"{"title":"t","url":"https://g.example.invalid/a.gif","preview_url":"https://g.example.invalid/a.png"}"#;

    #[test]
    fn answers_are_validated() {
        assert_eq!(
            parse_response(format!(r#"{{"results":[{HIT}]}}"#).as_bytes())
                .unwrap()
                .len(),
            1
        );
        assert!(parse_response(br#"{"results":[]}"#).unwrap().is_empty());
        assert!(
            matches!(parse_response(br#"{"error":"boom\u0007"}"#), Err(Error::Plugin(e)) if e == "boom")
        );
        for bad in [
            r#"{"results":[{"title":"t","url":"javascript:alert(1)","preview_url":"https://a.example.invalid/"}]}"#.to_string(),
            r#"{"results":[{"title":"t","url":"http://a.example.invalid/","preview_url":"https://a.example.invalid/"}]}"#.to_string(),
            r#"{"results":[{"title":"t","url":"https://u:p@a.example.invalid/","preview_url":"https://a.example.invalid/"}]}"#.to_string(),
            r#"{"results":[{"title":"a\nb","url":"https://a.example.invalid/","preview_url":"https://a.example.invalid/"}]}"#.to_string(),
            r#"{"results":[{"title":"t","url":"https://a.example.invalid/","preview_url":"https://a.example.invalid/","x":1}]}"#.to_string(),
            format!(r#"{{"results":[{}]}}"#, vec![HIT; MAX_RESULTS + 1].join(",")),
            "[]".to_string(),
        ] {
            assert!(parse_response(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
