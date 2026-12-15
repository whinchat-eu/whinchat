// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! ES module string tables: what names a table and what doesn't.

use super::*;

#[test]
fn esm_tables_are_named_only_by_an_objects_export() {
    let js = concat!(
        // a table and a nested one
        "const n={a:\"A\",b:{c:\"C\"}},",
        // a member assignment isn't a variable's table
        "x.y={z:\"no\"},",
        // `={` with nothing before it
        "={q:\"no\"},",
        // a table of no strings
        "t={k:1};",
        // exports: e.common=n (named); e.bad=n+1 (not followed by , } ;);
        // f(=n) (no export name); .x=n (no object before the dot);
        // e.missing=zz (no such table)
        "e.common=n,e.bad=n+1;f(=n);.x=n;e.missing=zz,"
    );
    let out = parse_esm_tables(js);
    assert_eq!(out.get("common.a").map(String::as_str), Some("A"));
    assert_eq!(out.get("common.b.c").map(String::as_str), Some("C"));
    assert!(
        !out.keys()
            .any(|k| k.starts_with("bad.") || k.starts_with("y.")),
        "{out:?}"
    );
    assert!(!out.values().any(|v| v == "no"), "{out:?}");
    assert!(parse_esm_tables("").is_empty());
    assert!(parse_esm_tables("e.a=b;").is_empty());
}
