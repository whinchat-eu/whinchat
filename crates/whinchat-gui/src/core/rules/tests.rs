//! Tests of the rules: matching, the order, the precedence, and the strict reader.

use super::*;

fn msg(account: &str, sender: &str, title: &str, text: &str) -> Candidate {
    Candidate {
        account: account.into(),
        sender: sender.into(),
        sender_id: format!("id-{}", sender.to_lowercase().replace(' ', "")),
        conversation: format!("conv-{}", title.to_lowercase().replace(' ', "")),
        title: title.into(),
        text: text.into(),
    }
}

fn cond(field: Field, op: Op, values: &[&str]) -> Condition {
    Condition {
        field,
        op,
        values: values.iter().map(|s| (*s).to_string()).collect(),
    }
}

fn rule(id: &str, conditions: Vec<Condition>, actions: Vec<Action>) -> Rule {
    Rule {
        id: id.into(),
        name: String::new(),
        enabled: true,
        combine: Combine::All,
        conditions,
        actions,
        stop: false,
    }
}

#[test]
fn a_keyword_is_a_whole_word_or_a_part_and_never_a_pattern() {
    let word = cond(Field::Keyword, Op::Word, &["plan"]);
    let part = cond(Field::Keyword, Op::Contains, &["plan"]);
    for (text, w, p) in [
        ("the plan is ready", true, true),
        ("PLAN", true, true),
        ("planning ahead", false, true),
        ("explanation", false, true),
        ("a plan.", true, true),
        ("(plan)", true, true),
        ("plan-b", true, true),
        ("plan2", false, true),
        ("", false, false),
        ("pläne", false, false),
    ] {
        let c = msg("a", "x", "t", text);
        assert_eq!(word.matches(&c), w, "word in {text:?}");
        assert_eq!(part.matches(&c), p, "part in {text:?}");
    }
    // Nothing is a pattern.
    let c = msg("a", "x", "t", "a.c abc a+b");
    for needle in [".*", "a.c", "^a", "a+b", "[a-c]+", "(a|b)"] {
        let k = cond(Field::Keyword, Op::Contains, &[needle]);
        assert_eq!(
            k.matches(&c),
            c.text.to_lowercase().contains(needle),
            "{needle}"
        );
    }
    assert!(!cond(Field::Keyword, Op::Word, &[".*"]).matches(&c));
}

#[test]
fn case_is_ignored_also_beyond_ascii() {
    let k = cond(Field::Keyword, Op::Word, &["ÄRGER"]);
    assert!(k.matches(&msg("a", "x", "t", "kein ärger heute")));
    let s = cond(Field::Sender, Op::Is, &["ADA example"]);
    assert!(s.matches(&msg("a", "Ada Example", "t", "")));
}

#[test]
fn a_word_search_does_not_stall_on_odd_text() {
    let k = cond(Field::Keyword, Op::Word, &["aa"]);
    let c = msg("a", "x", "t", &"a".repeat(MAX_TEXT_CHARS * 3));
    assert!(!k.matches(&c));
    let c = msg("a", "x", "t", &format!("{} aa", "ä".repeat(5000)));
    // Beyond the first MAX_TEXT_CHARS characters nothing is looked at.
    assert!(!k.matches(&c));
    assert!(cond(Field::Keyword, Op::Word, &["ß"]).matches(&msg("a", "x", "t", "straße ß")));
}

#[test]
fn account_sender_and_conversation_match_by_name_or_id() {
    let c = msg("corp:p1", "Ada Example", "Demo Room", "hi");
    assert!(cond(Field::Account, Op::Is, &["corp:p2", "corp:p1"]).matches(&c));
    assert!(!cond(Field::Account, Op::Is, &["corp:p"]).matches(&c));
    assert!(cond(Field::Sender, Op::Is, &["ada example"]).matches(&c));
    assert!(!cond(Field::Sender, Op::Is, &["ada"]).matches(&c));
    assert!(cond(Field::Sender, Op::Contains, &["ada"]).matches(&c));
    assert!(
        cond(Field::Sender, Op::Is, &["id-adaexample"]).matches(&c),
        "by id"
    );
    assert!(
        !cond(Field::Sender, Op::Contains, &["id-ada"]).matches(&c),
        "an id is never matched by a part"
    );
    assert!(cond(Field::Conversation, Op::Contains, &["room"]).matches(&c));
    assert!(cond(Field::Conversation, Op::Is, &["demo room"]).matches(&c));
    assert!(!cond(Field::Conversation, Op::Is, &["room"]).matches(&c));
    assert!(
        cond(Field::Conversation, Op::Is, &["conv-demoroom"]).matches(&c),
        "by id"
    );
    // A sender without an id is only matched by name, even for an empty value.
    let anon = Candidate {
        sender_id: String::new(),
        ..c
    };
    assert!(!cond(Field::Sender, Op::Is, &[""]).matches(&anon));
    assert!(!cond(Field::Sender, Op::Contains, &[""]).matches(&anon));
}

#[test]
fn all_and_any_combine_the_conditions() {
    let c = msg("a", "Ada", "Room", "deploy done");
    let yes = cond(Field::Keyword, Op::Word, &["deploy"]);
    let no = cond(Field::Sender, Op::Is, &["Bob"]);
    let mut r = rule("r", vec![yes.clone(), no.clone()], vec![Action::Mute]);
    assert!(!r.matches(&c));
    r.combine = Combine::Any;
    assert!(r.matches(&c));
    r.conditions = vec![no];
    assert!(!r.matches(&c));
}

#[test]
fn rules_run_in_order_and_stop_when_asked() {
    let c = msg("a", "Ada", "Room", "hello");
    let hit = cond(Field::Sender, Op::Is, &["ada"]);
    let mut first = rule(
        "first",
        vec![hit.clone()],
        vec![Action::Area("area-1".into())],
    );
    let second = rule(
        "second",
        vec![hit.clone()],
        vec![
            Action::Area("area-2".into()),
            Action::LowPriority,
            Action::Bookmark,
        ],
    );
    let mut rules = Rules {
        list: vec![first.clone(), second.clone()],
    };
    let v = rules.evaluate(&c);
    assert_eq!(
        v.area.as_deref(),
        Some("area-1"),
        "the first rule decides the area"
    );
    assert!(v.low_priority && v.bookmark);
    assert_eq!(v.matched, ["first", "second"]);
    first.stop = true;
    rules.list[0] = first;
    let v = rules.evaluate(&c);
    assert_eq!(v.matched, ["first"]);
    assert!(!v.low_priority);
    // A rule that does not match does not stop.
    let other = msg("a", "Bob", "Room", "x");
    assert!(rules.evaluate(&other).is_empty());
    // A disabled rule is skipped.
    rules.list[0].enabled = false;
    assert_eq!(rules.evaluate(&c).matched, ["second"]);
}

#[test]
fn never_mute_wins_over_every_mute() {
    let c = msg("a", "Ada", "Room", "x");
    let hit = cond(Field::Sender, Op::Is, &["ada"]);
    let mute = rule(
        "m",
        vec![hit.clone()],
        vec![Action::Mute, Action::NoNotification],
    );
    let alarm = rule("n", vec![hit.clone()], vec![Action::NeverMute]);
    // Whichever comes first.
    for list in [
        vec![mute.clone(), alarm.clone()],
        vec![alarm.clone(), mute.clone()],
    ] {
        let v = Rules { list }.evaluate(&c);
        assert!(v.mute && v.no_notification && v.never_mute);
        assert!(!v.silenced());
        assert!(!v.mutes_conversation());
    }
    let v = Rules { list: vec![mute] }.evaluate(&c);
    assert!(v.silenced() && v.mutes_conversation());
    let only = rule("x", vec![hit], vec![Action::NoNotification]);
    let v = Rules { list: vec![only] }.evaluate(&c);
    assert!(v.silenced() && !v.mutes_conversation());
}

#[test]
fn the_preview_names_the_rules_that_match_each_message() {
    let rules = Rules {
        list: vec![rule(
            "news",
            vec![cond(Field::Sender, Op::Contains, &["news"])],
            vec![Action::Mute],
        )],
    };
    let sample = [msg("a", "Daily News", "t", ""), msg("a", "Ada", "t", "")];
    assert_eq!(
        rules.preview(&sample),
        vec![vec!["news".to_string()], vec![]]
    );
}

const GOOD: &str = r#"{
  "version": 1,
  "rules": [
    {"id": "news", "name": "Newsletters", "enabled": true, "match": "any",
     "conditions": [
        {"field": "sender", "op": "contains", "values": ["news", "digest"]},
        {"field": "keyword", "values": ["unsubscribe"]}],
     "actions": [{"type": "mute"}, {"type": "low_priority"}, {"type": "area", "area": "area-ab12"}],
     "stop": true}
  ]
}"#;

#[test]
fn a_good_file_reads_and_writes_back_the_same() {
    let p = parse(GOOD).unwrap();
    assert!(p.warnings.is_empty());
    let r = &p.rules.list[0];
    assert_eq!(r.id, "news");
    assert_eq!(r.combine, Combine::Any);
    assert_eq!(r.conditions[1].op, Op::Word, "the default of a keyword");
    assert!(r.stop);
    assert_eq!(r.actions.len(), 3);
    let text = p.rules.to_value().to_string();
    assert_eq!(parse(&text).unwrap().rules, p.rules);
}

#[test]
fn defaults_fill_what_is_left_out_and_ids_are_made() {
    let p = parse(
        r#"{"version":1,"rules":[
        {"conditions":[{"field":"account","values":["corp:p1"]}],"actions":[{"type":"never_mute"}]},
        {"conditions":[{"field":"conversation","values":["x"]}],"actions":[{"type":"bookmark"}]}]}"#,
    )
    .unwrap();
    let [a, b] = &p.rules.list[..] else { panic!() };
    assert!(a.enabled && !a.stop);
    assert_eq!(a.combine, Combine::All);
    assert_eq!(a.conditions[0].op, Op::Is);
    assert_eq!(b.conditions[0].op, Op::Contains);
    assert!(a.id.starts_with("r-") && a.id != b.id);
}

#[test]
fn keys_that_are_not_known_are_ignored_with_a_warning() {
    let p = parse(
        r#"{"version":1,"extra":1,"rules":[{"colour":"red",
        "conditions":[{"field":"keyword","values":["x"],"note":"y"}],
        "actions":[{"type":"mute","volume":3}]}]}"#,
    )
    .unwrap();
    assert_eq!(p.rules.list.len(), 1);
    assert_eq!(
        p.warnings,
        [
            "root.extra",
            "rules[1].colour",
            "rules[1].conditions[1].note",
            "rules[1].actions[1].volume"
        ]
    );
    // The routes of the stored file are known; an import carries none.
    assert!(
        parse(r#"{"version":1,"rules":[],"routes":{}}"#)
            .unwrap()
            .warnings
            .is_empty()
    );
}

#[test]
fn the_schema_is_strict() {
    let cases: &[(&str, ParseError)] = &[
        ("", ParseError::NotRules),
        ("[]", ParseError::NotRules),
        ("null", ParseError::NotRules),
        ("{}", ParseError::NotRules),
        (r#"{"rules":[]}"#, ParseError::NotRules),
        (r#"{"version":"1","rules":[]}"#, ParseError::NotRules),
        (r#"{"version":0,"rules":[]}"#, ParseError::NotRules),
        (r#"{"version":-1,"rules":[]}"#, ParseError::NotRules),
        (r#"{"version":1.5,"rules":[]}"#, ParseError::NotRules),
        (r#"{"version":2,"rules":[]}"#, ParseError::TooNew),
        (
            r#"{"version":99999999999999999999,"rules":[]}"#,
            ParseError::NotRules,
        ),
        (r#"{"version":1}"#, ParseError::NotRules),
        (r#"{"version":1,"rules":{}}"#, ParseError::NotRules),
        (r#"{"version":1,"rules":[1]}"#, ParseError::Rule(1)),
        (r#"{"version":1,"rules":[{}]}"#, ParseError::Rule(1)),
    ];
    for (text, want) in cases {
        assert_eq!(parse(text).unwrap_err(), *want, "{text}");
    }
    let rule = |extra: &str| {
        format!(
            r#"{{"version":1,"rules":[{{"conditions":[{{"field":"keyword","values":["x"]}}],"actions":[{{"type":"mute"}}]{extra}}}]}}"#
        )
    };
    assert!(parse(&rule("")).is_ok());
    for bad in [
        r#","name":5"#,
        r#","name":"line\nbreak""#,
        r#","enabled":"yes""#,
        r#","stop":1"#,
        r#","match":"some""#,
        r#","id":"Has Space""#,
        r#","id":"../x""#,
        r#","id":5"#,
    ] {
        assert_eq!(parse(&rule(bad)).unwrap_err(), ParseError::Rule(1), "{bad}");
    }
    let with = |c: &str, a: &str| {
        format!(r#"{{"version":1,"rules":[{{"conditions":[{c}],"actions":[{a}]}}]}}"#)
    };
    let ok_c = r#"{"field":"keyword","values":["x"]}"#;
    let ok_a = r#"{"type":"mute"}"#;
    assert!(parse(&with(ok_c, ok_a)).is_ok());
    for (c, a) in [
        ("", ok_a),
        (ok_c, ""),
        (r#"{"field":"colour","values":["x"]}"#, ok_a),
        (r#"{"field":"keyword","op":"regex","values":["x"]}"#, ok_a),
        (r#"{"field":"keyword","op":"is","values":["x"]}"#, ok_a),
        (
            r#"{"field":"account","op":"contains","values":["x"]}"#,
            ok_a,
        ),
        (r#"{"field":"sender","op":"word","values":["x"]}"#, ok_a),
        (r#"{"field":"keyword","values":[]}"#, ok_a),
        (r#"{"field":"keyword","values":[""]}"#, ok_a),
        (r#"{"field":"keyword","values":["  "]}"#, ok_a),
        (r#"{"field":"keyword","values":[5]}"#, ok_a),
        (r#"{"field":"keyword","values":"x"}"#, ok_a),
        (r#"{"field":"keyword"}"#, ok_a),
        (r#"{"values":["x"]}"#, ok_a),
        (ok_c, r#"{"type":"delete"}"#),
        (ok_c, r#"{"type":"area"}"#),
        (ok_c, r#"{"type":"area","area":"Not An Id"}"#),
        (ok_c, r#"{"type":"area","area":""}"#),
        (ok_c, r#"{"type":5}"#),
        (ok_c, r#""mute""#),
    ] {
        assert_eq!(
            parse(&with(c, a)).unwrap_err(),
            ParseError::Rule(1),
            "{c} / {a}"
        );
    }
}

#[test]
fn every_list_and_string_has_a_bound() {
    let many_cond = [r#"{"field":"keyword","values":["x"]}"#; MAX_CONDITIONS + 1].join(",");
    let text = format!(
        r#"{{"version":1,"rules":[{{"conditions":[{many_cond}],"actions":[{{"type":"mute"}}]}}]}}"#
    );
    assert_eq!(parse(&text).unwrap_err(), ParseError::Rule(1));
    let five = [r#"{"field":"keyword","values":["x"]}"#; MAX_CONDITIONS].join(",");
    let text = format!(
        r#"{{"version":1,"rules":[{{"conditions":[{five}],"actions":[{{"type":"mute"}}]}}]}}"#
    );
    assert!(parse(&text).is_ok());
    let values = (0..=MAX_VALUES)
        .map(|i| format!("\"v{i}\""))
        .collect::<Vec<_>>()
        .join(",");
    let text = format!(
        r#"{{"version":1,"rules":[{{"conditions":[{{"field":"keyword","values":[{values}]}}],"actions":[{{"type":"mute"}}]}}]}}"#
    );
    assert_eq!(parse(&text).unwrap_err(), ParseError::Rule(1));
    let long = "x".repeat(MAX_VALUE_CHARS + 1);
    let text = format!(
        r#"{{"version":1,"rules":[{{"conditions":[{{"field":"keyword","values":["{long}"]}}],"actions":[{{"type":"mute"}}]}}]}}"#
    );
    assert_eq!(parse(&text).unwrap_err(), ParseError::Rule(1));
    let one = r#"{"conditions":[{"field":"keyword","values":["x"]}],"actions":[{"type":"mute"}]}"#;
    let list = |n: usize| format!(r#"{{"version":1,"rules":[{}]}}"#, vec![one; n].join(","));
    assert_eq!(parse(&list(MAX_RULES)).unwrap().rules.list.len(), MAX_RULES);
    assert_eq!(
        parse(&list(MAX_RULES + 1)).unwrap_err(),
        ParseError::TooMany
    );
    // Size: past the cap nothing is parsed at all.
    let big = format!(
        r#"{{"version":1,"rules":[],"pad":"{}"}}"#,
        "x".repeat(MAX_JSON_BYTES)
    );
    assert_eq!(parse(&big).unwrap_err(), ParseError::TooBig);
    // Deep nesting is refused by the reader, not by a stack overflow.
    let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
    assert_eq!(parse(&deep).unwrap_err(), ParseError::NotRules);
    let deep_obj = format!(
        r#"{{"version":1,"rules":[],"x":{}{}}}"#,
        "[".repeat(5000),
        "]".repeat(5000)
    );
    assert_eq!(parse(&deep_obj).unwrap_err(), ParseError::NotRules);
}

#[test]
fn the_same_id_twice_and_the_same_action_twice() {
    let r = |id: &str| {
        format!(
            r#"{{"id":"{id}","conditions":[{{"field":"keyword","values":["x","x"]}}],"actions":[{{"type":"mute"}},{{"type":"mute"}},{{"type":"area","area":"a-1"}},{{"type":"area","area":"a-2"}}]}}"#
        )
    };
    let text = format!(r#"{{"version":1,"rules":[{},{}]}}"#, r("same"), r("same"));
    assert_eq!(parse(&text).unwrap_err(), ParseError::Rule(2));
    let text = format!(r#"{{"version":1,"rules":[{}]}}"#, r("one"));
    let p = parse(&text).unwrap();
    assert_eq!(p.rules.list[0].actions.len(), 2, "one mute, the first area");
    assert_eq!(p.rules.list[0].actions[1], Action::Area("a-1".into()));
    assert_eq!(p.rules.list[0].conditions[0].values, ["x"]);
}

#[test]
fn hostile_text_is_data() {
    // Control characters, odd Unicode and long runs never reach a rule.
    let text = r#"{"version":1,"rules":[{"name":"a\u0000b","conditions":[{"field":"keyword","values":["x"]}],"actions":[{"type":"mute"}]}]}"#;
    assert_eq!(parse(text).unwrap_err(), ParseError::Rule(1));
    let text = r#"{"version":1,"rules":[{"name":"Ünï 🚀","conditions":[{"field":"keyword","values":["\u202eevil"]}],"actions":[{"type":"mute"}]}]}"#;
    assert!(parse(text).is_ok());
    // Warnings are bounded and cleaned.
    let keys: String = (0..100).map(|i| format!(r#""k{i}\u0007":1,"#)).collect();
    let text = format!(r#"{{{keys}"version":1,"rules":[]}}"#);
    let p = parse(&text).unwrap();
    assert_eq!(p.warnings.len(), MAX_WARNINGS);
    assert!(p.warnings.iter().all(|w| !w.chars().any(char::is_control)));
    // A rule that is one rule parses on its own.
    let one = parse_one(
        r#"{"conditions":[{"field":"keyword","values":["x"]}],"actions":[{"type":"mute"}]}"#,
    )
    .unwrap();
    assert!(one.id.starts_with("r-"));
    assert_eq!(parse_one("[]").unwrap_err(), ParseError::Rule(1));
}

#[test]
fn nothing_parsed_ever_panics_on_the_edges_of_the_alphabet() {
    for text in [
        "\u{0}",
        "{",
        "}",
        "{\"version\":1,\"rules\":[null]}",
        "\u{feff}{\"version\":1,\"rules\":[]}",
        "{\"version\":1,\"rules\":[[]]}",
        "{\"version\":1,\"rules\":[{\"conditions\":null}]}",
        "{\"version\":1,\"rules\":[{\"conditions\":[null],\"actions\":[null]}]}",
        "{\"version\":18446744073709551615,\"rules\":[]}",
    ] {
        let _ = parse(text);
    }
}
