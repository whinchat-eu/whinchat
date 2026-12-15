// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! What `for_qt` leaves alone, and its unterminated or odd input.

use super::*;

fn qt(svg: &str) -> Option<String> {
    for_qt(svg.as_bytes()).map(|b| String::from_utf8(b).unwrap())
}

#[test]
fn pictures_that_need_nothing_are_left_alone() {
    // Not an SVG, not text, too big, or without a clip path.
    assert_eq!(qt("<html><clipPath/></html>"), None);
    assert_eq!(qt("<?xml version=\"1.0\"?><clipPath></clipPath>"), None);
    assert_eq!(for_qt(&[0xff, 0xfe, b'<']), None);
    let big = format!("<svg>{}</svg>", " ".repeat(MAX_INPUT));
    assert_eq!(qt(&big), None);
    assert_eq!(qt("<svg><rect/></svg>"), None);
    // A clip path already in <defs> with nothing to inline.
    assert_eq!(
        qt(r#"<!-- icon --><svg><defs><clipPath id="c"><rect/></clipPath></defs></svg>"#),
        None
    );
}

#[test]
fn a_clip_path_outside_defs_is_moved_into_one() {
    let out =
        qt(r#"<svg><clipPath id="c"><rect width="1"/></clipPath><g clip-path="url(#c)"/></svg>"#)
            .unwrap();
    assert_eq!(
        out,
        r#"<svg><defs><clipPath id="c"><rect width="1"/></clipPath></defs><g clip-path="url(#c)"/></svg>"#
    );
}

#[test]
fn uses_of_unknown_shapes_and_unterminated_blocks_are_kept() {
    // A <use> naming no shape stays; the clip path still moves into <defs>.
    let out = qt(r##"<svg><clipPath id="c"><use href="#missing"/></clipPath></svg>"##).unwrap();
    assert!(out.contains(r##"<use href="#missing"/>"##), "{out}");
    assert!(out.starts_with("<svg><defs><clipPath"), "{out}");
    // An unterminated clip path or <use>: nothing to rewrite.
    assert_eq!(qt(r##"<svg><clipPath id="c"><use href="#x""##), None);
    assert_eq!(
        qt(r##"<svg><defs><clipPath id="c"><use href="#x"</clipPath></defs></svg>"##),
        None
    );
}

#[test]
fn shapes_are_indexed_only_by_whole_self_closing_tags() {
    let svg = r#"<svg xml:id="no"><path id="p" d="M0"/><g id="g"><rect/></g><circle id="open" r="1"><rect id="dup"/><rect id="dup" r="2"/>"#;
    let shapes = shapes_by_id(svg);
    assert_eq!(shapes.get("p"), Some(&r#"<path id="p" d="M0"/>"#));
    assert_eq!(
        shapes.get("dup"),
        Some(&r#"<rect id="dup"/>"#),
        "the first wins"
    );
    assert!(!shapes.contains_key("no"), "xml:id isn't an id");
    assert!(!shapes.contains_key("g"), "a group isn't a single shape");
    assert!(!shapes.contains_key("open"));
    // An id never closed.
    assert!(shapes_by_id(r#"<rect id="x/>"#).is_empty());
    // An id outside any tag, and one whose tag never ends.
    assert!(shapes_by_id(r#" id="a" <rect id="b" "#).is_empty());
}

#[test]
fn defs_with_more_than_shapes_are_kept() {
    let svg = r#"<defs><rect id="r"/></defs><defs><linearGradient id="l"/></defs><defs><rect/>"#;
    assert_eq!(
        drop_shape_defs(svg),
        r#"<defs><linearGradient id="l"/></defs><defs><rect/>"#
    );
    assert_eq!(attr(r##"<use href="#a"/>"##, "href"), Some("#a"));
    assert_eq!(attr(r##"<use href="#a/>"##, "href"), None);
    assert_eq!(attr("<use/>", "href"), None);
}
