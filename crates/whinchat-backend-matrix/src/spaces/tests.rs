use super::*;
use serde_json::json;

fn child(room: &str, via: Value) -> Value {
    json!({"type":"m.space.child","state_key":room,"content":{"via":via}})
}

#[test]
fn children_need_a_via_and_a_valid_id() {
    let events = vec![
        child("!a:example.invalid", json!(["example.invalid"])),
        // Removed: empty content or empty via.
        json!({"type":"m.space.child","state_key":"!gone:example.invalid","content":{}}),
        child("!empty:example.invalid", json!([])),
        child("not-a-room", json!(["example.invalid"])),
        child("!a:example.invalid", json!(["example.invalid"])),
        child("!b:example.invalid", json!(["bad server name"])),
        json!({"type":"m.room.name","state_key":"!x:example.invalid","content":{"via":["a"]}}),
        json!({"state_key":"!y:example.invalid"}),
        child(
            "!c:example.invalid",
            json!(["example.invalid:8448", "other.invalid"]),
        ),
    ];
    assert_eq!(
        parse_children(&events),
        ["!a:example.invalid", "!c:example.invalid"]
    );
}

#[test]
fn a_claimed_parent_counts_only_when_the_parent_lists_the_room() {
    let claims = parse_parent_claims(&[
        json!({"type":"m.space.parent","state_key":"!p:example.invalid","content":{"via":["example.invalid"]}}),
        json!({"type":"m.space.parent","state_key":"!liar:example.invalid","content":{"via":["example.invalid"]}}),
        child("!childish:example.invalid", json!(["example.invalid"])),
    ]);
    assert_eq!(claims, ["!p:example.invalid", "!liar:example.invalid"]);
    let mut children_of = BTreeMap::new();
    children_of.insert(
        "!p:example.invalid".to_string(),
        vec!["!r:example.invalid".to_string()],
    );
    children_of.insert("!liar:example.invalid".to_string(), vec![]);
    assert_eq!(
        confirmed_parents("!r:example.invalid", &claims, &children_of),
        ["!p:example.invalid"]
    );
}

#[test]
fn many_children_stay_within_the_cap() {
    let events: Vec<Value> = (0..3000)
        .map(|i| {
            child(
                &format!("!r{i}:example.invalid"),
                json!(["example.invalid"]),
            )
        })
        .collect();
    assert_eq!(parse_children(&events).len(), MAX_CHILDREN);
}

#[test]
fn the_links_of_many_large_spaces_stay_within_one_frame() {
    let id = |i: usize| ConversationId(format!("!r{i}:example.invalid"));
    let mut spaces: Vec<Space> = (0..MAX_SPACES)
        .map(|s| Space {
            id: id(s),
            name: String::new(),
            parents: vec![id(0); 10],
            children: (0..MAX_CHILDREN).map(id).collect(),
            invited: false,
        })
        .collect();
    fit_links(&mut spaces);
    let links: usize = spaces
        .iter()
        .map(|s| s.parents.len() + s.children.len())
        .sum();
    assert_eq!(spaces.len(), MAX_SPACES);
    assert!(spaces.len() + links <= 20_000);
    // The first spaces keep all of theirs.
    assert_eq!(spaces[0].children.len(), MAX_CHILDREN);
}

const HIERARCHY: &str = r##"{
  "next_batch": "page2",
  "rooms": [
    {"room_id":"!space:example.invalid","name":"Root","room_type":"m.space","num_joined_members":5,
     "children_state":[
       {"type":"m.space.child","state_key":"!a:example.invalid","content":{"via":["example.invalid"],"suggested":true}},
       {"type":"m.space.child","state_key":"!sub:example.invalid","content":{"via":["example.invalid","other.invalid"]}},
       {"type":"m.space.child","state_key":"!nolink:example.invalid","content":{"via":[]}}
     ]},
    {"room_id":"!a:example.invalid","name":"Alpha\u0007","topic":"First  room","num_joined_members":3,"world_readable":false},
    {"room_id":"!sub:example.invalid","room_type":"m.space","canonical_alias":"#sub:example.invalid","num_joined_members":1},
    {"room_id":"!a:example.invalid","name":"Duplicate"},
    {"room_id":"no-bang","name":"Bad"},
    {"name":"No id"},
    {"room_id":"!nolink:example.invalid","name":"Unlinked"}
  ]
}"##;

#[test]
fn the_hierarchy_lists_rooms_below_the_space() {
    let page = parse_hierarchy(HIERARCHY.as_bytes(), "!space:example.invalid").unwrap();
    assert_eq!(page.next.as_deref(), Some("page2"));
    let names: Vec<(&str, SpaceChildKind, bool)> = page
        .rooms
        .iter()
        .map(|r| (r.name.as_str(), r.kind, r.suggested))
        .collect();
    assert_eq!(
        names,
        [
            ("Alpha", SpaceChildKind::Room, true),
            ("#sub:example.invalid", SpaceChildKind::Space, false),
            ("Unlinked", SpaceChildKind::Room, false),
        ]
    );
    assert_eq!(page.rooms[0].via, ["example.invalid"]);
    assert_eq!(page.rooms[0].joined_members, 3);
    assert_eq!(page.rooms[0].topic.as_deref(), Some("First  room"));
    assert_eq!(page.rooms[1].via, ["example.invalid", "other.invalid"]);
    assert!(page.rooms[2].via.is_empty());
    assert!(page.rooms.iter().all(|r| !r.joined));
}

/// A hierarchy page with the given rooms (JSON objects) for the space `!s:example.invalid`.
fn page_of(rooms: &[&str]) -> HierarchyPage {
    let doc = format!(r#"{{"rooms":[{}]}}"#, rooms.join(","));
    parse_hierarchy(doc.as_bytes(), "!s:example.invalid").unwrap()
}

fn lists(rooms: &[(&str, &str)]) -> String {
    let events: Vec<String> = rooms
        .iter()
        .map(|(id, via)| {
            format!(
                r#"{{"type":"m.space.child","state_key":"{id}","content":{{"via":["{via}"]}}}}"#
            )
        })
        .collect();
    format!(r#""children_state":[{}]"#, events.join(","))
}

#[test]
fn the_servers_to_join_through_come_from_the_parent_not_from_any_space_of_the_page() {
    let root = format!(
        r#"{{"room_id":"!s:example.invalid",{}}}"#,
        lists(&[
            ("!sub:example.invalid", "good.invalid"),
            ("!x:example.invalid", "good.invalid")
        ])
    );
    // A space below the root (its admin is somebody else) lists the same room with its own server.
    let sub = format!(
        r#"{{"room_id":"!sub:example.invalid","room_type":"m.space",{}}}"#,
        lists(&[
            ("!x:example.invalid", "evil.invalid"),
            ("!y:example.invalid", "sub.invalid")
        ])
    );
    let x = r#"{"room_id":"!x:example.invalid"}"#;
    let y = r#"{"room_id":"!y:example.invalid"}"#;
    // Whatever the order of the page, the root's word counts for what the root lists.
    for order in [
        [&root[..], &sub[..], x, y],
        [&sub[..], &root[..], x, y],
        [x, &sub[..], y, &root[..]],
    ] {
        let page = page_of(&order);
        let via = |id: &str| {
            page.rooms
                .iter()
                .find(|r| r.id.0 == id)
                .map(|r| r.via.clone())
                .unwrap()
        };
        assert_eq!(via("!x:example.invalid"), ["good.invalid"]);
        assert_eq!(via("!sub:example.invalid"), ["good.invalid"]);
        // A room only the sub-space lists is reached through the sub-space's server.
        assert_eq!(via("!y:example.invalid"), ["sub.invalid"]);
    }
}

#[test]
fn a_space_that_the_root_does_not_reach_is_not_believed() {
    let root = format!(
        r#"{{"room_id":"!s:example.invalid",{}}}"#,
        lists(&[("!x:example.invalid", "good.invalid")])
    );
    let stray = format!(
        r#"{{"room_id":"!stray:example.invalid","room_type":"m.space",{}}}"#,
        lists(&[
            ("!x:example.invalid", "evil.invalid"),
            ("!z:example.invalid", "evil.invalid")
        ])
    );
    let page = page_of(&[
        &stray,
        &root,
        r#"{"room_id":"!x:example.invalid"}"#,
        r#"{"room_id":"!z:example.invalid"}"#,
    ]);
    let via = |id: &str| {
        page.rooms
            .iter()
            .find(|r| r.id.0 == id)
            .map(|r| r.via.clone())
            .unwrap()
    };
    assert_eq!(via("!x:example.invalid"), ["good.invalid"]);
    assert!(via("!z:example.invalid").is_empty());
}

#[test]
fn names_and_topics_carry_no_bidirectional_characters() {
    let page = page_of(&[
        r#"{"room_id":"!a:example.invalid","name":"Cha\u202etxe\u2066t\u200f","topic":"a\u200bb\u061cc"}"#,
    ]);
    assert_eq!(page.rooms[0].name, "Chatxet");
    assert_eq!(page.rooms[0].topic.as_deref(), Some("abc"));
}

#[test]
fn a_later_page_without_the_root_still_takes_the_via_of_its_own_spaces() {
    // The root was on an earlier page: the spaces of this page that no other space of the
    // page lists are the starting points.
    let sub = format!(
        r#"{{"room_id":"!sub:example.invalid","room_type":"m.space",{}}}"#,
        lists(&[("!y:example.invalid", "sub.invalid")])
    );
    let page = page_of(&[&sub, r#"{"room_id":"!y:example.invalid"}"#]);
    assert_eq!(page.rooms[1].via, ["sub.invalid"]);
}

#[test]
fn hostile_hierarchies_are_errors_or_bounded() {
    for bad in [&b""[..], b"null", b"{}", b"{\"rooms\":1}", b"[1]"] {
        assert!(
            parse_hierarchy(bad, "!s:example.invalid").is_err(),
            "{bad:?}"
        );
    }
    let rooms: Vec<String> = (0..4000)
        .map(|i| {
            format!(
                r#"{{"room_id":"!r{i}:example.invalid","name":"{}"}}"#,
                "n".repeat(2000)
            )
        })
        .collect();
    let doc = format!(r#"{{"rooms":[{}]}}"#, rooms.join(","));
    let page = parse_hierarchy(doc.as_bytes(), "!s:example.invalid").unwrap();
    assert_eq!(page.rooms.len(), MAX_HIERARCHY);
    assert!(page.rooms.iter().all(|r| r.name.chars().count() <= 200));
    // The root listing itself, a loop in the tree, is not its own child.
    let page = parse_hierarchy(
        br#"{"rooms":[{"room_id":"!s:example.invalid"},{"room_id":"!s:example.invalid"}]}"#,
        "!s:example.invalid",
    )
    .unwrap();
    assert!(page.rooms.is_empty());
    // A server name with odd characters never reaches a join.
    let page = parse_hierarchy(
        br#"{"rooms":[{"room_id":"!s:example.invalid","children_state":[{"type":"m.space.child","state_key":"!a:example.invalid","content":{"via":["a b","x/y","ok.invalid"]}}]},{"room_id":"!a:example.invalid"}]}"#,
        "!s:example.invalid",
    )
    .unwrap();
    assert_eq!(page.rooms[0].via, ["ok.invalid"]);
}

#[test]
fn room_ids_are_checked() {
    assert!(good_room_id("!abc:example.invalid"));
    // Room version 12 has no server part.
    assert!(good_room_id("!J2cuHbfMr0foa5hnkdh4cIUTAYYMLf2kpGGFFSWJTSc"));
    for bad in [
        "",
        "!",
        "abc:example.invalid",
        "#abc:example.invalid",
        "!a/b:x",
        "!..\\x",
        "!a b:x",
        "!a\n:x",
        &format!("!{}:x", "a".repeat(300)),
    ] {
        assert!(!good_room_id(bad), "{bad:?}");
    }
}
