// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The webpack module id before a module's start, for the shapes the
//! bundle tests don't have: digits that are part of a name, an id at the
//! very start of what's read, a tail cut inside a character, and none.

use super::*;

#[test]
fn a_module_id_is_digits_on_their_own() {
    assert_eq!(module_id("},12345:function(e,t,n){"), Some("12345"));
    assert_eq!(module_id("ab7(f)"), None, "the end of a name, not an id");
    // Digits that end a name aren't an id; the earlier one is.
    assert_eq!(module_id("9:function(e){a1(f)"), Some("9"));
    assert_eq!(module_id("$1(f)"), None);
    assert_eq!(module_id("_1:"), None);
    // At the very start.
    assert_eq!(module_id("42("), Some("42"));
    // No digits before the mark.
    assert_eq!(module_id("x:(f)"), None);
}

#[test]
fn a_long_prefix_cut_inside_a_character_is_read_from_the_next_one() {
    // 64 bytes back lands inside the "é"s: reading starts at the next
    // character.
    let before = format!("{}{},77:function(e)", "é".repeat(40), "x".repeat(10));
    assert_eq!((before.len() - 64) % 2, 1, "starts inside a character");
    assert_eq!(module_id(&before), Some("77"));
}

#[test]
fn a_cut_off_chunk_keeps_what_came_before_the_cut() {
    let mut out = Strings::new();
    // A namespace whose name never ends: nothing.
    parse_chunk("{namespace:\"never-ends", &mut out);
    assert!(out.is_empty());
    // A key whose string never ends: the strings before it stay.
    parse_chunk(
        "{namespace:\"calling\",locale:\"en-us\",translations:{\"a\":\"One\",\"b",
        &mut out,
    );
    assert_eq!(out["calling"]["a"], "One");
    assert_eq!(out["calling"].len(), 1);
}

#[test]
fn object_literals_need_a_brace_and_named_keys() {
    assert_eq!(object_literal("x{a:\"1\"}", 0), None, "not at a brace");
    assert_eq!(object_literal("{-:\"1\"}", 0), None, "a key with no name");
    let (v, end) = object_literal("{a:\"1\",b:{c:\"2\"}}", 0).unwrap();
    assert_eq!(v, serde_json::json!({"a": "1", "b": {"c": "2"}}));
    assert_eq!(end, 17);
}
