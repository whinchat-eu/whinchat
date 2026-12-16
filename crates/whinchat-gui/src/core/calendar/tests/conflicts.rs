use super::*;
use crate::core::calendar::agenda::AgendaItem;
use crate::core::calendar::conflicts::*;

fn item(account: &str, e: CalendarEvent) -> AgendaItem {
    AgendaItem {
        account: account.into(),
        abbr: account.to_uppercase(),
        color: "#000000".into(),
        event: CalendarEvent {
            id: whinchat_protocol::CalendarEventId(format!("{account}-{}", e.start_ms)),
            ..e
        },
    }
}

fn groups(items: &[AgendaItem]) -> Vec<Vec<String>> {
    detect(items, &ConflictSettings::default())
        .iter()
        .map(|g| {
            g.items
                .iter()
                .map(|i| format!("{}{}", i.account, i.event.title.as_deref().unwrap_or("")))
                .collect()
        })
        .collect()
}

#[test]
fn overlaps_across_accounts_are_conflicts_and_touching_ones_are_not() {
    let v = [
        item("a", busy("1", 0, 2)),
        item("b", busy("2", 1, 3)),
        item("b", busy("3", 2, 4)), // touches 1: not a conflict with it; overlaps nothing else of a
    ];
    assert_eq!(groups(&v), [["a1", "b2"]]);
    // Back to back only.
    let v = [item("a", busy("1", 0, 2)), item("b", busy("2", 2, 3))];
    assert!(groups(&v).is_empty());
}

#[test]
fn the_same_account_does_not_conflict_with_itself() {
    let v = [item("a", busy("1", 0, 2)), item("a", busy("2", 1, 3))];
    assert!(groups(&v).is_empty());
    // But an event of another account links them into one group.
    let v = [
        item("a", busy("1", 0, 2)),
        item("a", busy("2", 1, 5)),
        item("b", busy("3", 4, 6)),
    ];
    assert_eq!(groups(&v), [["a2", "b3"]]);
}

#[test]
fn a_chain_of_overlaps_is_one_group_and_separate_ones_are_separate() {
    let v = [
        item("a", busy("1", 0, 2)),
        item("b", busy("2", 1, 4)),
        item("c", busy("3", 3, 5)),
        item("a", busy("4", 10, 12)),
        item("b", busy("5", 11, 13)),
    ];
    let g = detect(&v, &ConflictSettings::default());
    assert_eq!(g.len(), 2);
    assert_eq!((g[0].start_ms, g[0].end_ms), (at(0), at(5)));
    assert_eq!(g[0].accounts(), ["a", "b", "c"]);
    assert_eq!((g[1].start_ms, g[1].end_ms), (at(10), at(13)));
}

#[test]
fn free_and_tentative_follow_the_settings() {
    let free = CalendarEvent {
        busy_status: BusyStatus::Free,
        ..busy("f", 0, 2)
    };
    let tent = CalendarEvent {
        busy_status: BusyStatus::Tentative,
        ..busy("t", 0, 2)
    };
    let elsewhere = CalendarEvent {
        busy_status: BusyStatus::WorkingElsewhere,
        ..busy("w", 0, 2)
    };
    let oof = CalendarEvent {
        busy_status: BusyStatus::OutOfOffice,
        ..busy("o", 0, 2)
    };
    let other = item("b", busy("x", 1, 3));
    let run = |e: &CalendarEvent, s: ConflictSettings| {
        detect(&[item("a", e.clone()), other.clone()], &s).len()
    };
    let d = ConflictSettings::default();
    assert_eq!(run(&free, d), 0, "free is ignored by default");
    assert_eq!(run(&elsewhere, d), 0);
    assert_eq!(run(&tent, d), 1, "tentative counts by default");
    assert_eq!(run(&oof, d), 1);
    assert_eq!(
        run(
            &free,
            ConflictSettings {
                ignore_free: false,
                ..d
            }
        ),
        1
    );
    assert_eq!(
        run(
            &tent,
            ConflictSettings {
                ignore_tentative: true,
                ..d
            }
        ),
        0
    );
    // An event with an unknown status counts as busy.
    let unknown = CalendarEvent {
        busy_status: BusyStatus::Unknown,
        ..busy("u", 0, 2)
    };
    assert_eq!(run(&unknown, d), 1);
}

#[test]
fn all_day_events_are_left_out_unless_asked_for() {
    let day = CalendarEvent {
        all_day: true,
        start_ms: at(-12),
        end_ms: at(12),
        ..busy("d", 0, 0)
    };
    let v = [item("a", day), item("b", busy("m", 1, 2))];
    assert!(detect(&v, &ConflictSettings::default()).is_empty());
    let on = ConflictSettings {
        include_all_day: true,
        ..ConflictSettings::default()
    };
    assert_eq!(detect(&v, &on).len(), 1);
}

#[test]
fn mirrored_blocks_are_not_conflicts() {
    // The block in b copies the event of a; it must not make the pair conflict by itself.
    let block = CalendarEvent {
        origin_marker: Some("wcb1.x".into()),
        ..busy("Busy", 0, 2)
    };
    let v = [item("a", busy("1", 0, 2)), item("b", block)];
    assert!(groups(&v).is_empty());
    // A real event of b during that time is a conflict with the event of a.
    let v = [item("a", busy("1", 0, 2)), item("b", busy("real", 1, 2))];
    assert_eq!(groups(&v).len(), 1);
}

#[test]
fn zero_length_events_and_edges() {
    let point = CalendarEvent {
        end_ms: at(1),
        start_ms: at(1),
        ..busy("p", 1, 1)
    };
    let v = [item("a", busy("1", 0, 2)), item("b", point.clone())];
    assert_eq!(groups(&v).len(), 1);
    let v = [item("a", busy("1", 0, 1)), item("b", point)];
    assert!(
        groups(&v).is_empty(),
        "a point at the end is outside the half-open event"
    );
    assert!(detect(&[], &ConflictSettings::default()).is_empty());
}

#[test]
fn many_events_are_handled_quickly_and_in_order() {
    let mut v = Vec::new();
    for i in 0..3000 {
        let acct = ["a", "b", "c"][i % 3];
        v.push(item(
            acct,
            busy(&i.to_string(), (i as i64) / 3, (i as i64) / 3 + 2),
        ));
    }
    let g = detect(&v, &ConflictSettings::default());
    assert_eq!(g.len(), 1, "all linked in a chain");
    assert_eq!(g[0].items.len(), 3000);
    let mut sorted = g[0]
        .items
        .iter()
        .map(|i| i.event.start_ms)
        .collect::<Vec<_>>();
    let copy = sorted.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, copy);
}
