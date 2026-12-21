//! The filters of the global search in combination: accounts, people, dates, attachments,
//! senders, and hostile values. The index is built in memory, as in the application.

use super::filters::{AttachKind, Who};
use super::index::{Filters, Found, Index};
use super::record::CachedMsg;

const DAY: i64 = 86_400_000;
const NOW: i64 = 1_000 * DAY;

fn msg(id: &str, conv: &str, who: (&str, Option<&str>), text: &str, time: i64) -> CachedMsg {
    CachedMsg {
        id: id.into(),
        conv: conv.into(),
        sender: who.0.into(),
        sender_id: who.1.map(Into::into),
        text: text.into(),
        sent_ms: time,
        seen_ms: time,
        attachments: vec![],
        from_me: false,
        edited: false,
        mentions_me: false,
    }
}

fn with_files(mut m: CachedMsg, files: &[&str]) -> CachedMsg {
    m.attachments = files.iter().map(|f| (*f).to_string()).collect();
    m
}

fn who(account: &str, person: &str) -> Who {
    Who {
        account: account.into(),
        person: person.into(),
    }
}

const ADA: (&str, Option<&str>) = ("Ada Lovelace", Some("u-ada"));
const GRACE: (&str, Option<&str>) = ("Grace Hopper", Some("u-grace"));
const NOID: (&str, Option<&str>) = ("Linus Idless", None);

/// Three accounts; Ada writes in two of them (the same id on different accounts is two people).
fn corpus() -> Index {
    let mut i = Index::new(10_000);
    i.upsert("a", &msg("1", "c1", ADA, "budget plan", NOW - DAY));
    i.upsert(
        "a",
        &with_files(
            msg("2", "c1", GRACE, "budget sheet", NOW - 2 * DAY),
            &["sheet.xlsx", "photo.png"],
        ),
    );
    i.upsert("a", &msg("3", "c2", NOID, "budget talk", NOW - 3 * DAY));
    i.upsert("b", &msg("4", "c9", ADA, "budget again", NOW - 4 * DAY));
    i.upsert(
        "b",
        &with_files(
            msg("5", "c9", GRACE, "old budget", NOW - 400 * DAY),
            &["old.zip"],
        ),
    );
    i.upsert(
        "c",
        &with_files(
            msg(
                "6",
                "c7",
                ("Ada Lovelace", Some("other-id")),
                "budget c",
                NOW - 5 * DAY,
            ),
            &["clip.mp4"],
        ),
    );
    i
}

fn ids(f: &Found) -> Vec<String> {
    let mut v: Vec<String> = f.hits.iter().map(|h| h.message.clone()).collect();
    v.sort();
    v
}

fn run(i: &Index, f: Filters) -> Vec<String> {
    ids(&i.search("budget", &f, 50, NOW))
}

#[test]
fn one_query_spans_all_accounts_and_the_account_filter_narrows_it() {
    let i = corpus();
    let all = i.search("budget", &Filters::default(), 50, NOW);
    assert_eq!(all.total, 6);
    let accounts: std::collections::BTreeSet<&str> =
        all.hits.iter().map(|h| h.account.as_str()).collect();
    assert_eq!(accounts.len(), 3, "hits of every account come back");
    // The order is by rank (recent first for equal matches), over all accounts.
    let order: Vec<&str> = all.hits.iter().map(|h| h.message.as_str()).collect();
    assert_eq!(order[0], "1");
    assert_eq!(*order.last().unwrap(), "5", "the oldest message is last");
    for (accounts, expect) in [
        (vec!["a"], vec!["1", "2", "3"]),
        (vec!["b", "c"], vec!["4", "5", "6"]),
        (vec!["c", "a", "b"], vec!["1", "2", "3", "4", "5", "6"]),
        (vec!["zzz"], vec![]),
        (vec!["zzz", "c"], vec!["6"]),
    ] {
        let f = Filters {
            accounts: accounts.iter().map(|a| (*a).to_string()).collect(),
            ..Filters::default()
        };
        assert_eq!(run(&i, f), expect, "{accounts:?}");
    }
}

#[test]
fn a_person_is_an_id_of_an_account_not_a_text() {
    let i = corpus();
    let by = |people: Vec<Who>| {
        run(
            &i,
            Filters {
                people,
                ..Filters::default()
            },
        )
    };
    assert_eq!(by(vec![who("a", "u-ada")]), ["1"]);
    assert_eq!(
        by(vec![who("b", "u-ada")]),
        ["4"],
        "the same id of another account"
    );
    assert_eq!(by(vec![who("c", "u-ada")]), Vec::<String>::new());
    // Joined people (the contact book's merge) are a union across accounts.
    assert_eq!(by(vec![who("a", "u-ada"), who("b", "u-ada")]), ["1", "4"]);
    // The same display name under another id is another person.
    assert_eq!(by(vec![who("c", "other-id")]), ["6"]);
    // A writer without an id is known by the lower case name.
    assert_eq!(by(vec![who("a", "name:linus idless")]), ["3"]);
    assert_eq!(
        by(vec![who("a", "name:LINUS IDLESS")]),
        Vec::<String>::new()
    );
    // The name of a writer with an id is no key.
    assert_eq!(
        by(vec![who("a", "name:ada lovelace")]),
        Vec::<String>::new()
    );
    // Unknown people and unknown accounts match nothing; the filter is never dropped.
    assert!(by(vec![who("a", "nobody")]).is_empty());
    assert!(by(vec![who("nope", "u-ada")]).is_empty());
    assert!(by(vec![who("nope", "u-ada"), who("zzz", "x")]).is_empty());
    // One known and one unknown: the known one counts.
    assert_eq!(by(vec![who("nope", "x"), who("a", "u-grace")]), ["2"]);
    // The text filter of the sender stays what it was (a name part, no id).
    let f = Filters {
        sender: "lovelace".into(),
        ..Filters::default()
    };
    assert_eq!(run(&i, f), ["1", "4", "6"]);
}

#[test]
fn dates_include_both_ends_and_a_reversed_range_matches_nothing() {
    let i = corpus();
    let between = |from: Option<i64>, to: Option<i64>| {
        run(
            &i,
            Filters {
                from_ms: from,
                to_ms: to,
                ..Filters::default()
            },
        )
    };
    assert_eq!(
        between(Some(NOW - 3 * DAY), Some(NOW - 2 * DAY)),
        ["2", "3"]
    );
    assert_eq!(between(Some(NOW - 2 * DAY), Some(NOW - 2 * DAY)), ["2"]);
    assert_eq!(
        between(Some(NOW - 2 * DAY + 1), Some(NOW - DAY - 1)),
        Vec::<String>::new()
    );
    assert_eq!(between(Some(NOW - 2 * DAY), None), ["1", "2"]);
    assert_eq!(between(None, Some(NOW - 100 * DAY)), ["5"]);
    // Reversed: nothing, and no panic.
    assert!(between(Some(NOW), Some(NOW - DAY)).is_empty());
    assert!(between(Some(i64::MAX), Some(1)).is_empty());
    // A huge range is all of them; the extremes do not overflow.
    assert_eq!(between(Some(1), Some(i64::MAX)).len(), 6);
    assert_eq!(between(Some(i64::MIN), Some(i64::MAX)).len(), 6);
    assert!(between(Some(i64::MAX), None).is_empty());
    assert_eq!(between(None, Some(i64::MAX)).len(), 6);
    assert!(between(None, Some(i64::MIN)).is_empty());
    assert!(between(Some(0), Some(0)).is_empty());
}

#[test]
fn attachment_filters_by_presence_and_kind() {
    let i = corpus();
    let kind = |k: Option<AttachKind>, has: bool| {
        run(
            &i,
            Filters {
                attachment: k,
                has_attachment: has,
                ..Filters::default()
            },
        )
    };
    assert_eq!(kind(None, true), ["2", "5", "6"]);
    assert_eq!(
        kind(Some(AttachKind::Image), false),
        ["2"],
        "a kind implies an attachment"
    );
    assert_eq!(kind(Some(AttachKind::Document), false), ["2"]);
    assert_eq!(kind(Some(AttachKind::Video), false), ["6"]);
    assert_eq!(kind(Some(AttachKind::Archive), true), ["5"]);
    assert_eq!(kind(Some(AttachKind::Audio), false), Vec::<String>::new());
    assert_eq!(kind(Some(AttachKind::Other), false), Vec::<String>::new());
    // The names of the files are searchable, with the filter on top.
    let f = Filters {
        attachment: Some(AttachKind::Image),
        ..Filters::default()
    };
    assert_eq!(ids(&i.search("photo", &f, 10, NOW)), ["2"]);
    assert!(i.search("clip", &f, 10, NOW).hits.is_empty());
}

#[test]
fn all_filters_combine_with_and() {
    let i = corpus();
    let f = Filters {
        accounts: vec!["a".into(), "b".into()],
        people: vec![who("a", "u-grace"), who("b", "u-grace"), who("a", "u-ada")],
        from_ms: Some(NOW - 10 * DAY),
        to_ms: Some(NOW),
        attachment: Some(AttachKind::Image),
        sender: "hopper".into(),
        conversation: Some(("a".into(), "c1".into())),
        ..Filters::default()
    };
    assert_eq!(run(&i, f.clone()), ["2"]);
    // Each filter alone breaks it when it does not fit.
    for broken in [
        Filters {
            accounts: vec!["b".into()],
            ..f.clone()
        },
        Filters {
            people: vec![who("a", "u-ada")],
            ..f.clone()
        },
        Filters {
            from_ms: Some(NOW - DAY),
            ..f.clone()
        },
        Filters {
            to_ms: Some(NOW - 3 * DAY),
            ..f.clone()
        },
        Filters {
            attachment: Some(AttachKind::Video),
            ..f.clone()
        },
        Filters {
            sender: "lovelace".into(),
            ..f.clone()
        },
        Filters {
            conversation: Some(("a".into(), "c2".into())),
            ..f.clone()
        },
    ] {
        assert!(run(&i, broken.clone()).is_empty(), "{broken:?}");
    }
    // The words still count too.
    assert!(i.search("zebra", &f, 10, NOW).hits.is_empty());
    assert_eq!(i.search("budget sheet", &f, 10, NOW).total, 1);
}

#[test]
fn the_people_list_follows_the_index() {
    let mut i = corpus();
    let list = |i: &Index, accounts: &[&str], q: &str| -> Vec<(String, String, String, usize)> {
        let a: Vec<String> = accounts.iter().map(|a| (*a).to_string()).collect();
        i.people(&a, q, 100)
            .into_iter()
            .map(|r| (r.account, r.person, r.name, r.messages))
            .collect()
    };
    let all = list(&i, &[], "");
    assert_eq!(all.len(), 6, "{all:?}");
    assert!(all.contains(&("a".into(), "u-ada".into(), "Ada Lovelace".into(), 1)));
    assert!(all.contains(&(
        "a".into(),
        "name:linus idless".into(),
        "Linus Idless".into(),
        1
    )));
    assert_eq!(list(&i, &["b"], "").len(), 2);
    assert_eq!(list(&i, &[], "LOVELACE").len(), 3, "a name part, folded");
    assert_eq!(list(&i, &[], "lövelace").len(), 3);
    assert!(list(&i, &[], "nobody").is_empty());
    assert!(list(&i, &["zzz"], "").is_empty());
    // The most active first; the limit cuts.
    i.upsert("a", &msg("7", "c1", ADA, "more", NOW));
    i.upsert("a", &msg("8", "c1", ADA, "more", NOW));
    assert_eq!(list(&i, &[], "")[0].1, "u-ada");
    assert_eq!(list(&i, &[], "")[0].3, 3);
    assert_eq!(i.people(&[], "", 2).len(), 2);
    assert!(i.people(&[], "", 0).is_empty());
    // The last name used wins; a removal updates the counts; the last message removes the person.
    i.upsert(
        "a",
        &msg("9", "c1", ("Ada King", Some("u-ada")), "renamed", NOW + DAY),
    );
    assert!(
        list(&i, &["a"], "")
            .iter()
            .any(|p| p.1 == "u-ada" && p.2 == "Ada King")
    );
    for id in ["1", "7", "8", "9"] {
        assert!(i.remove("a", "c1", id));
    }
    assert!(!list(&i, &["a"], "").iter().any(|p| p.1 == "u-ada"));
    assert_eq!(i.remove_account("b"), 2);
    assert!(list(&i, &["b"], "").is_empty());
}

#[test]
fn the_people_list_equals_a_scan_after_churn() {
    let mut i = Index::new(10_000);
    let mut model: std::collections::BTreeMap<(String, String), usize> = Default::default();
    let mut live: Vec<(String, String, String, Option<String>)> = Vec::new();
    let mut n = 0u32;
    // A small deterministic generator, no external randomness.
    let mut x = 0x9e37_79b9_u32;
    let mut rnd = |m: u32| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x % m
    };
    for _ in 0..600 {
        if live.is_empty() || rnd(3) != 0 {
            n += 1;
            let acc = ["a", "b"][rnd(2) as usize];
            let id = (rnd(2) == 0).then(|| format!("u{}", rnd(5)));
            let name = format!("Person {}", rnd(5));
            let mm = msg(
                &format!("m{n}"),
                "c",
                (&name, id.as_deref()),
                "text",
                1_000 + i64::from(n),
            );
            i.upsert(acc, &mm);
            live.push((acc.into(), format!("m{n}"), name.clone(), id.clone()));
            let key = super::filters::person_key(id.as_deref(), &name);
            *model.entry((acc.into(), key)).or_default() += 1;
        } else {
            let at = rnd(live.len() as u32) as usize;
            let (acc, id, name, sid) = live.swap_remove(at);
            assert!(i.remove(&acc, "c", &id));
            let key = super::filters::person_key(sid.as_deref(), &name);
            let e = model.get_mut(&(acc, key.clone())).unwrap();
            *e -= 1;
        }
    }
    model.retain(|_, v| *v > 0);
    let got: std::collections::BTreeMap<(String, String), usize> = i
        .people(&[], "", 1_000)
        .into_iter()
        .map(|r| ((r.account, r.person), r.messages))
        .collect();
    assert_eq!(got, model);
}

#[test]
fn hostile_filters_do_not_panic_or_widen_the_result() {
    let i = corpus();
    let long = "x".repeat(100_000);
    let f = Filters {
        accounts: (0..5_000).map(|n| format!("acc{n}")).collect(),
        people: (0..5_000).map(|n| who("a", &format!("p{n}"))).collect(),
        sender: long.clone(),
        ..Filters::default()
    };
    assert!(run(&i, f).is_empty());
    // A query of nothing but filters words: still nothing without words.
    assert!(i.search("", &Filters::default(), 10, NOW).hits.is_empty());
    assert!(
        i.search(&long, &Filters::default(), 10, NOW)
            .hits
            .is_empty()
    );
    // Control characters and quotes in the person key are only data.
    let f = Filters {
        people: vec![who("a", "\0\"'\n<>"), who("\u{202e}", "u-ada")],
        ..Filters::default()
    };
    assert!(run(&i, f).is_empty());
}
