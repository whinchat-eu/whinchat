// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Make Teams' SVG pictures draw right in the UI toolkit.
//!
//! Some of Teams' template icons (Illustrator exports) clip a shape with
//! `<clipPath><use xlink:href="#shape"/></clipPath>`, the shape kept in
//! `<defs>` and the clip path outside it. The UI toolkit's SVG renderer draws such a
//! clip path's shape (black) over the picture. `for_qt` puts a copy of the
//! shape in the clip path in place of the `<use>`, drops `<defs>` blocks
//! that hold only shapes (which SVG never draws anyway) and puts the clip
//! path in `<defs>`, where the UI toolkit uses it as a clip (checked with a current release).
//!
//! Every pass reads the picture once, front to back (the shapes are
//! indexed by id first), and the result may grow only to
//! [`MAX_OUTPUT`]: a picture whose clip paths `<use>` a big shape many
//! times is left as it is instead of being multiplied out.

use std::collections::HashMap;

/// The biggest picture `for_qt` rewrites; Teams' icons are a few KiB.
pub const MAX_INPUT: usize = 512 * 1024;
/// The biggest rewritten picture: past it the original is kept.
pub const MAX_OUTPUT: usize = 2 * MAX_INPUT;

/// The picture rewritten for the UI toolkit, or None when it needs nothing (or isn't
/// an SVG, or is too big to rewrite).
pub fn for_qt(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() > MAX_INPUT {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let head = text.trim_start();
    if !(head.starts_with("<?xml") || head.starts_with("<svg") || head.starts_with("<!--"))
        || !text.contains("<svg")
    {
        return None;
    }
    if !text.contains("<clipPath") {
        return None;
    }
    let (out, inlined) = inline_clip_uses(text)?;
    let out = if inlined { drop_shape_defs(&out) } else { out };
    let (out, moved) = clip_paths_in_defs(&out);
    (inlined || moved).then(|| out.into_bytes())
}

/// Each `<use href="#id">` inside a clip path replaced by a copy of the
/// shape with that id (without the id); whether any was. None when the
/// result would pass [`MAX_OUTPUT`].
fn inline_clip_uses(text: &str) -> Option<(String, bool)> {
    let shapes = shapes_by_id(text);
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    let mut rest = text;
    while let Some(start) = rest.find("<clipPath") {
        let Some(end) = rest[start..].find("</clipPath>").map(|i| i + start) else {
            break;
        };
        out.push_str(&rest[..start]);
        let mut block = &rest[start..end];
        while let Some(u) = block.find("<use") {
            let Some(close) = block[u..].find('>').map(|i| i + u + 1) else {
                break;
            };
            out.push_str(&block[..u]);
            let tag = &block[u..close];
            let id = attr(tag, "xlink:href")
                .or_else(|| attr(tag, "href"))
                .and_then(|h| h.strip_prefix('#'));
            match id.and_then(|id| shapes.get(id).map(|e| (id, *e))) {
                Some((id, element)) => {
                    out.push_str(&element.replacen(&format!("id=\"{id}\""), "", 1));
                    changed = true;
                }
                None => out.push_str(tag),
            }
            if out.len() > MAX_OUTPUT {
                return None;
            }
            block = &block[close..];
        }
        out.push_str(block);
        rest = &rest[end..];
    }
    out.push_str(rest);
    (out.len() <= MAX_OUTPUT).then_some((out, changed))
}

/// Every single self-closing element with an `id`, by its id (the first
/// one when ids repeat). Each tag is read from its `<` to its `/>`, so the
/// whole index takes one pass.
fn shapes_by_id(svg: &str) -> HashMap<&str, &str> {
    let mut shapes = HashMap::new();
    let mut from = 0;
    while let Some(at) = svg[from..].find("id=\"").map(|i| i + from) {
        let value = at + "id=\"".len();
        let Some(id_end) = svg[value..].find('"').map(|i| i + value) else {
            break;
        };
        from = id_end + 1;
        // ` id=` is an attribute of its own, not `xml:id=` or `clip-pathid=`.
        if !svg[..at].ends_with(|c: char| c.is_ascii_whitespace()) {
            continue;
        }
        let Some(start) = svg[..at]
            .rfind(['<', '>'])
            .filter(|&i| svg[i..].starts_with('<'))
        else {
            continue;
        };
        // The tag's end: its `/>` before anything else opens or closes.
        let Some(stop) = svg[id_end..].find(['<', '>']).map(|i| i + id_end) else {
            continue;
        };
        // (Bytes, not a slice: the byte before may be inside a character.)
        if stop == 0 || svg.as_bytes()[stop] != b'>' || svg.as_bytes()[stop - 1] != b'/' {
            continue;
        }
        shapes
            .entry(&svg[value..id_end])
            .or_insert(&svg[start..=stop]);
    }
    shapes
}

/// `<defs>` blocks that hold only shapes, dropped (SVG never draws them).
fn drop_shape_defs(svg: &str) -> String {
    const KEEPS: [&str; 9] = [
        "<clipPath",
        "<linearGradient",
        "<radialGradient",
        "<pattern",
        "<mask",
        "<symbol",
        "<filter",
        "<style",
        "<marker",
    ];
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(start) = rest.find("<defs") {
        let Some(end) = rest[start..]
            .find("</defs>")
            .map(|i| i + start + "</defs>".len())
        else {
            break;
        };
        out.push_str(&rest[..start]);
        let block = &rest[start..end];
        if KEEPS.iter().any(|k| block.contains(k)) {
            out.push_str(block);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Each clip path outside `<defs>` wrapped in one (the UI toolkit draws a clip path's
/// shape unless it sits in `<defs>`); whether any was. How deep in
/// `<defs>` a clip path sits is counted as the text goes by.
fn clip_paths_in_defs(svg: &str) -> (String, bool) {
    let mut out = String::with_capacity(svg.len() + 64);
    let mut changed = false;
    let mut depth: isize = 0;
    let mut rest = svg;
    while let Some(start) = rest.find("<clipPath") {
        let Some(end) = rest[start..]
            .find("</clipPath>")
            .map(|i| i + start + "</clipPath>".len())
        else {
            break;
        };
        let before = &rest[..start];
        depth += before.matches("<defs").count() as isize;
        depth -= before.matches("</defs>").count() as isize;
        out.push_str(before);
        let block = &rest[start..end];
        if depth > 0 {
            out.push_str(block);
        } else {
            out.push_str("<defs>");
            out.push_str(block);
            out.push_str("</defs>");
            changed = true;
        }
        // A clip path holds no <defs> of its own worth counting.
        rest = &rest[end..];
    }
    out.push_str(rest);
    (out, changed)
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let i = tag.find(&key)? + key.len();
    let j = tag[i..].find('"')? + i;
    Some(&tag[i..j])
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    #[test]
    fn clip_path_uses_are_inlined_for_qt() {
        // Teams' incident_response.svg, shortened.
        let svg = r##"<?xml version="1.0" encoding="utf-8"?>
<svg version="1.1" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 56 56">
<g>
	<rect fill="#C3F2F4" width="56" height="56"/>
	<g>
		<defs>
			<polygon id="SVGID_1_" points="31.2319,15.0401 26.068,15.0401 18.388,41.5706 38.9119,41.5706 			"/>
		</defs>
		<clipPath id="SVGID_2_">
			<use xlink:href="#SVGID_1_"  overflow="visible"/>
		</clipPath>
		<rect x="18.2374" y="22.299" clip-path="url(#SVGID_2_)" fill="#F8F8FB" width="20.6745" height="4.433"/>
	</g>
</g>
</svg>"##;
        let fixed = String::from_utf8(for_qt(svg.as_bytes()).unwrap()).unwrap();
        assert!(!fixed.contains("<use"));
        assert!(!fixed.contains("id=\"SVGID_1_\""));
        assert!(
            fixed.contains("<defs><clipPath id=\"SVGID_2_\">\n\t\t\t<polygon  points=\"31.2319")
        );
        assert!(fixed.contains("</clipPath></defs>"));
        assert_eq!(fixed.matches("<defs").count(), 1);
        assert!(fixed.contains("clip-path=\"url(#SVGID_2_)\""));
        // A picture fixed before (its clip path outside <defs>) is fixed
        // again; one already right is left alone.
        let older = fixed
            .replace("<defs><clipPath", "<clipPath")
            .replace("</clipPath></defs>", "</clipPath>");
        assert_eq!(
            String::from_utf8(for_qt(older.as_bytes()).unwrap()).unwrap(),
            fixed
        );
        assert!(for_qt(fixed.as_bytes()).is_none());
        // Pictures without that need nothing.
        assert!(for_qt(b"<svg viewBox=\"0 0 1 1\"><rect/></svg>").is_none());
        assert!(for_qt(b"\x89PNG").is_none());
    }

    /// Many `<use>`s of one big shape aren't multiplied out (the result
    /// would pass the cap), and the work stays linear: a picture built to
    /// take quadratic time finishes at once.
    #[test]
    fn many_uses_of_a_big_shape_stay_bounded() {
        let points = "1,2 ".repeat(20_000);
        let uses = "<use xlink:href=\"#S\"/>".repeat(15_000);
        let svg = format!(
            "<svg><defs><polygon id=\"S\" points=\"{points}\"/></defs><clipPath id=\"C\">{uses}</clipPath></svg>"
        );
        assert!(svg.len() <= MAX_INPUT);
        let started = std::time::Instant::now();
        assert!(for_qt(svg.as_bytes()).is_none());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        // Many small clip paths, each using its own shape, are rewritten in
        // one pass however many there are.
        let mut svg = String::from("<svg>");
        for i in 0..5_000 {
            svg.push_str(&format!(
                "<defs><rect id=\"R{i}\" width=\"1\"/></defs><clipPath id=\"C{i}\"><use xlink:href=\"#R{i}\"/></clipPath>"
            ));
        }
        svg.push_str("</svg>");
        let started = std::time::Instant::now();
        let fixed = String::from_utf8(for_qt(svg.as_bytes()).unwrap()).unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(fixed.matches("<use").count(), 0);
        assert_eq!(fixed.matches("<defs><clipPath").count(), 5_000);
        // An id= in a comment, before a multibyte character, is no shape
        // (and no panic).
        assert!(
            for_qt(r#"<svg><!-- id="x"é> --><clipPath></clipPath></svg>"#.as_bytes()).is_some()
        );
        let fixed = for_qt(
            r##"<svg><rect id="x" é/><clipPath><use href="#x"/></clipPath></svg>"##.as_bytes(),
        )
        .unwrap();
        assert!(String::from_utf8(fixed).unwrap().contains("<rect  é/>"));
        // Too big to rewrite at all.
        let huge = format!("<svg><clipPath>{}</clipPath></svg>", " ".repeat(MAX_INPUT));
        assert!(for_qt(huge.as_bytes()).is_none());
    }
}

#[cfg(test)]
#[path = "svg_edge_tests.rs"]
mod edge_tests;
