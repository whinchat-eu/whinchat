use crate::core::calendar::marker::*;

#[test]
fn a_marker_is_stable_and_says_nothing_of_the_source() {
    let m = make("talk:acct-1", "event-42.ics");
    assert_eq!(m, make("talk:acct-1", "event-42.ics"));
    assert_ne!(m, make("talk:acct-1", "event-43.ics"));
    assert_ne!(m, make("talk:acct-2", "event-42.ics"));
    assert!(!m.contains("acct") && !m.contains("event") && !m.contains("talk"));
    assert!(
        m.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.')
    );
    let p = parse(&m).unwrap();
    assert_eq!((p.event.len(), p.account.len()), (32, 8));
    assert!(is_from(&m, "talk:acct-1") && !is_from(&m, "talk:acct-2"));
}

#[test]
fn the_ids_are_length_prefixed_so_their_boundary_cannot_be_moved() {
    assert_ne!(make("ab", "c"), make("a", "bc"));
    assert_ne!(make("a", ""), make("", "a"));
}

#[test]
fn only_this_programs_markers_parse() {
    for bad in [
        "",
        "wcb1",
        "wcb1.x.y",
        "wcb2.00000000000000000000000000000000.00000000",
        "wcb1.0000000000000000000000000000000G.00000000",
        "wcb1.00000000000000000000000000000000.00000000.x",
        "WCB1.00000000000000000000000000000000.00000000",
        "other-tool-marker",
    ] {
        assert!(parse(bad).is_none(), "{bad}");
        assert!(!is_from(bad, "x"));
    }
    assert!(parse("wcb1.00000000000000000000000000000000.00000000").is_some());
}
