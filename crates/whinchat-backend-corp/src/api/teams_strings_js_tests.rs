// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! JavaScript string literals as Teams' bundles write them.

use super::*;

#[test]
fn every_escape_reads_as_javascript_reads_it() {
    let lit = r#""a\tb\rc\0d\be\ff\vg\nh""#;
    let (s, end) = js_string(lit, 0).unwrap();
    assert_eq!(s, "a\tb\rc\0d\u{8}e\u{c}f\u{b}g\nh");
    assert_eq!(end, lit.len());
    // \u{…}, \uXXXX, \xXX, and an escaped quote or other character.
    let (s, _) = js_string(r#"'\u{1F600}é\x41\'\q'"#, 0).unwrap();
    assert_eq!(s, "\u{1F600}éA'q");
    // A surrogate pair in \uXXXX form.
    let (s, _) = js_string(r#""😀""#, 0).unwrap();
    assert_eq!(s, "\u{1F600}");
    // Unterminated, or a broken escape: none.
    assert!(js_string(r#""abc"#, 0).is_none());
    assert!(js_string(r#""\u12"#, 0).is_none());
    assert!(js_string(r#""\x4""#, 0).is_none());
    assert!(js_string(r#""\u{zz}""#, 0).is_none());
    assert!(js_string("\"\\", 0).is_none());
    // Starting at a quote inside a longer text: the index after it.
    let text = r#"key:"v",next"#;
    assert_eq!(js_string(text, 4), Some(("v".to_string(), 7)));
}
