// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! RFC 3339 times as Teams' services write them: the shapes accepted and
//! every way one isn't.

use super::*;

#[test]
fn rfc3339_shapes_accepted_and_refused() {
    let at = |s: &str| parse_instant(s).map(jiff::Timestamp::as_second);
    let base = at("2026-12-11T10:00:00Z").unwrap();
    assert_eq!(at("2026-12-11t10:00:00z"), Some(base), "lower case");
    assert_eq!(at("2026-12-11 10:00:00Z"), Some(base), "a space");
    assert_eq!(at("2026-12-11T11:30:00+01:30"), Some(base));
    assert_eq!(at("2026-12-11T08:00:00-02:00"), Some(base));
    assert_eq!(
        at("2026-12-11T08:00:00\u{2212}02:00"),
        Some(base),
        "a minus sign"
    );
    assert_eq!(
        at("2026-12-11T10:00:00.123456789123Z"),
        Some(base),
        "nanoseconds kept to 9"
    );
    // A leap second reads as the next second.
    assert_eq!(at("2026-12-11T09:59:60Z"), Some(base));
    for bad in [
        "2026-12-11",
        "2026/12/11T10:00:00Z",
        "2026-12-11X10:00:00Z",
        "2026-12-11T10-00-00Z",
        "2026-13-11T10:00:00Z",
        "2026-12-11T24:00:00Z",
        "2026-12-11T10:61:00Z",
        "2026-12-11T10:00:00.Z",
        "2026-12-11T10:00:00",
        "2026-12-11T10:00:00*01:00",
        "2026-12-11T10:00:00+1:00",
        "2026-12-11T10:00:00+01:60",
        "2026-12-11T10:00:00+24:00",
        "2026-12-11T10:00:00Zjunk",
        "2O26-12-11T10:00:00Z",
    ] {
        assert_eq!(at(bad), None, "{bad}");
    }
}
