// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The XML of `WebDAV` and `CalDAV`: reading a `multistatus` answer, and writing
//! the few requests this backend sends.
//!
//! The answer is untrusted. The reader refuses a document type declaration
//! (so no entity is ever defined, let alone expanded: only the five
//! predefined entities and character references are resolved, any other
//! reference is an error), and the size, the depth and the number of
//! elements are bounded. Names are read without their namespace prefix.

use quick_xml::Reader;
use quick_xml::events::Event;

/// The largest document read.
pub const MAX_XML: usize = 16 << 20;
/// The most elements read.
pub const MAX_NODES: usize = 300_000;
/// The deepest nesting.
pub const MAX_DEPTH: usize = 24;

/// Why a document is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XmlError {
    TooLarge,
    NotUtf8,
    /// A document type declaration: refused.
    Doctype,
    /// An entity other than the predefined ones.
    Entity,
    TooDeep,
    TooManyNodes,
    /// Not well formed, or no root element.
    Malformed,
}

impl std::fmt::Display for XmlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "the server's answer is too large",
            Self::NotUtf8 => "the server's answer is not text",
            Self::Doctype | Self::Entity => {
                "the server's answer uses XML features that are refused"
            }
            Self::TooDeep | Self::TooManyNodes => "the server's answer is too complex",
            Self::Malformed => "the server's answer is not valid XML",
        })
    }
}

/// An element: local name, attributes, the text directly in it, children.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Node {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub text: String,
    pub children: Vec<Node>,
}

impl Node {
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// The text of the first descendant called `name` (depth first).
    pub fn find_text(&self, name: &str) -> Option<&str> {
        for c in &self.children {
            if c.name == name {
                return Some(c.text.trim());
            }
            if let Some(t) = c.find_text(name) {
                return Some(t);
            }
        }
        None
    }

    /// Every descendant called `name`.
    pub fn find_all<'a>(&'a self, name: &str, out: &mut Vec<&'a Node>) {
        for c in &self.children {
            if c.name == name {
                out.push(c);
            }
            c.find_all(name, out);
        }
    }
}

fn local(n: &str) -> String {
    n.rsplit(':').next().unwrap_or(n).to_string()
}

fn predefined(name: &str) -> Option<char> {
    Some(match name {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "apos" => '\'',
        "quot" => '"',
        _ => return None,
    })
}

/// Reads a document into its root element.
pub fn parse_tree(xml: &[u8]) -> Result<Node, XmlError> {
    if xml.len() > MAX_XML {
        return Err(XmlError::TooLarge);
    }
    let text = std::str::from_utf8(xml).map_err(|_| XmlError::NotUtf8)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = Reader::from_str(text);
    let mut stack: Vec<Node> = Vec::new();
    let mut root: Option<Node> = None;
    let mut nodes = 0usize;
    let open = |e: &quick_xml::events::BytesStart<'_>| -> Result<Node, XmlError> {
        let mut attrs = Vec::new();
        for a in e.attributes() {
            let a = a.map_err(|_| XmlError::Malformed)?;
            let key = local(a.key.as_ref());
            let value = a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map_err(|_| XmlError::Entity)?
                .into_owned();
            attrs.push((key, value));
            if attrs.len() > 32 {
                return Err(XmlError::TooManyNodes);
            }
        }
        Ok(Node {
            name: local(e.name().as_ref()),
            attrs,
            ..Node::default()
        })
    };
    loop {
        match reader.read_event().map_err(|_| XmlError::Malformed)? {
            Event::Start(e) => {
                nodes += 1;
                if nodes > MAX_NODES {
                    return Err(XmlError::TooManyNodes);
                }
                if stack.len() >= MAX_DEPTH {
                    return Err(XmlError::TooDeep);
                }
                stack.push(open(&e)?);
            }
            Event::Empty(e) => {
                nodes += 1;
                if nodes > MAX_NODES {
                    return Err(XmlError::TooManyNodes);
                }
                let n = open(&e)?;
                match stack.last_mut() {
                    Some(p) => p.children.push(n),
                    None if root.is_none() => root = Some(n),
                    None => return Err(XmlError::Malformed),
                }
            }
            Event::End(_) => {
                let n = stack.pop().ok_or(XmlError::Malformed)?;
                match stack.last_mut() {
                    Some(p) => p.children.push(n),
                    None if root.is_none() => root = Some(n),
                    None => return Err(XmlError::Malformed),
                }
            }
            Event::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&t.xml10_content());
                }
            }
            Event::CData(c) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&c.xml10_content());
                }
            }
            Event::GeneralRef(r) => {
                let ch = match r.resolve_char_ref() {
                    Ok(Some(c)) => c,
                    Ok(None) => predefined(&r).ok_or(XmlError::Entity)?,
                    Err(_) => return Err(XmlError::Entity),
                };
                if let Some(top) = stack.last_mut() {
                    top.text.push(ch);
                }
            }
            Event::DocType(_) => return Err(XmlError::Doctype),
            Event::Decl(_) | Event::PI(_) | Event::Comment(_) => {}
            Event::Eof => break,
        }
    }
    if !stack.is_empty() {
        return Err(XmlError::Malformed);
    }
    root.ok_or(XmlError::Malformed)
}

/// One `response` of a `multistatus`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DavResponse {
    pub href: String,
    /// The status of the response itself (`404` for a gone resource), when
    /// it has one.
    pub status: Option<u16>,
    /// The properties that came with a 2xx status.
    pub props: Vec<Node>,
}

impl DavResponse {
    pub fn prop(&self, name: &str) -> Option<&Node> {
        self.props.iter().find(|p| p.name == name)
    }

    /// The text of a property.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.prop(name).map(|p| p.text.trim())
    }

    /// The text of a property, not trimmed (calendar data).
    pub fn text_raw(&self, name: &str) -> Option<&str> {
        self.prop(name).map(|p| p.text.as_str())
    }
}

/// `HTTP/1.1 207 Multi-Status` to 207.
fn status_code(line: &str) -> Option<u16> {
    line.split_whitespace().nth(1)?.parse().ok()
}

/// The responses of a `multistatus` document.
pub fn multistatus(xml: &[u8]) -> Result<Vec<DavResponse>, XmlError> {
    let root = parse_tree(xml)?;
    if root.name != "multistatus" {
        return Err(XmlError::Malformed);
    }
    let mut out = Vec::new();
    for r in root.children.iter().filter(|c| c.name == "response") {
        let mut resp = DavResponse {
            href: r
                .child("href")
                .map_or_default(|h| h.text.trim().to_string()),
            status: r.child("status").and_then(|s| status_code(s.text.trim())),
            props: Vec::new(),
        };
        for ps in r.children.iter().filter(|c| c.name == "propstat") {
            let ok = ps
                .child("status")
                .and_then(|s| status_code(s.text.trim()))
                .is_some_and(|c| (200..300).contains(&c));
            if !ok {
                continue;
            }
            if let Some(p) = ps.child("prop") {
                resp.props.extend(p.children.iter().cloned());
            }
        }
        out.push(resp);
    }
    Ok(out)
}

/// Text for an XML text node or attribute.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

const NS: &str = r#"xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/""#;

/// `PROPFIND` for the principal of the signed-in user.
pub fn propfind_principal() -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><d:propfind {NS}><d:prop><d:current-user-principal/></d:prop></d:propfind>"#
    )
}

/// `PROPFIND` for the calendar home of a principal.
pub fn propfind_home() -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><d:propfind {NS}><d:prop><c:calendar-home-set/></d:prop></d:propfind>"#
    )
}

/// `PROPFIND` (depth 1) for the calendars of the home.
pub fn propfind_calendars() -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><d:propfind {NS}><d:prop><d:resourcetype/><d:displayname/><c:supported-calendar-component-set/><d:current-user-privilege-set/></d:prop></d:propfind>"#
    )
}

/// `REPORT calendar-query` for the events that touch `[start, end)` (UTC
/// stamps `YYYYMMDDTHHMMSSZ`), with the data of the resources.
pub fn calendar_query(start: &str, end: &str) -> String {
    let (start, end) = (escape(start), escape(end));
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><c:calendar-query {NS}><d:prop><d:getetag/><c:calendar-data/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{start}" end="{end}"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(body: &str) -> String {
        format!(
            r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">{body}</d:multistatus>"#
        )
    }

    #[test]
    fn a_multistatus_reads_into_responses() {
        let x = ms(r"<d:response><d:href>/a/</d:href>
               <d:propstat><d:prop><d:displayname>Work &amp; Home &#65;</d:displayname><c:calendar-data><![CDATA[BEGIN:X <&>]]></c:calendar-data></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
               <d:propstat><d:prop><d:getetag/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response>
               <d:response><d:href>/gone</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>");
        let r = multistatus(x.as_bytes()).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].href, "/a/");
        assert_eq!(r[0].text("displayname"), Some("Work & Home A"));
        assert_eq!(r[0].text_raw("calendar-data"), Some("BEGIN:X <&>"));
        assert!(
            r[0].prop("getetag").is_none(),
            "a 404 property is not there"
        );
        assert_eq!(r[1].status, Some(404));
        assert!(r[1].props.is_empty());
    }

    #[test]
    fn a_doctype_and_foreign_entities_are_refused() {
        let doc = r#"<?xml version="1.0"?><!DOCTYPE x [<!ENTITY e "boom">]><d:multistatus xmlns:d="DAV:"/>"#;
        assert_eq!(multistatus(doc.as_bytes()).unwrap_err(), XmlError::Doctype);
        // An entity reference without a DOCTYPE is not defined: refused.
        let x = ms("<d:response><d:href>&e;</d:href></d:response>");
        assert_eq!(multistatus(x.as_bytes()).unwrap_err(), XmlError::Entity);
        let x = ms("<d:response><d:href>&#0;</d:href></d:response>");
        assert!(multistatus(x.as_bytes()).is_err());
        let x = ms("<d:response><d:href>&#xD800;</d:href></d:response>");
        assert!(multistatus(x.as_bytes()).is_err());
    }

    #[test]
    fn size_depth_and_count_are_bounded() {
        assert_eq!(
            parse_tree(&vec![b' '; MAX_XML + 1]).unwrap_err(),
            XmlError::TooLarge
        );
        let deep = format!(
            "{}{}",
            "<a>".repeat(MAX_DEPTH + 2),
            "</a>".repeat(MAX_DEPTH + 2)
        );
        assert_eq!(parse_tree(deep.as_bytes()).unwrap_err(), XmlError::TooDeep);
        let many = format!("<a>{}</a>", "<b/>".repeat(MAX_NODES + 1));
        assert_eq!(
            parse_tree(many.as_bytes()).unwrap_err(),
            XmlError::TooManyNodes
        );
        let attrs: String = (0..40).map(|i| format!(" a{i}=\"1\"")).collect();
        assert!(parse_tree(format!("<a{attrs}/>").as_bytes()).is_err());
    }

    #[test]
    fn malformed_documents_are_errors() {
        for bad in [
            "", "   ", "<a>", "<a></b>", "</a>", "<a/><b/>", "not xml", "<a x=1/>", "\u{0}",
        ] {
            assert!(parse_tree(bad.as_bytes()).is_err(), "{bad:?}");
        }
        assert_eq!(
            parse_tree(&[0xff, 0xfe, b'<']).unwrap_err(),
            XmlError::NotUtf8
        );
        // Another root than multistatus.
        assert!(multistatus(b"<a/>").is_err());
    }

    #[test]
    fn requests_escape_what_they_carry() {
        let q = calendar_query("20261216T000000Z", "\"><x/>");
        assert!(q.contains("&quot;&gt;&lt;x/&gt;"));
        assert!(parse_tree(q.as_bytes()).is_ok());
        for body in [propfind_principal(), propfind_home(), propfind_calendars()] {
            assert!(parse_tree(body.as_bytes()).is_ok());
        }
    }
}
