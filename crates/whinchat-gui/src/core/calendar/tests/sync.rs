use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use super::*;
use crate::core::calendar::fake::Fake;
use crate::core::calendar::marker;
use crate::core::calendar::sync::*;
use crate::core::store::CalendarPair;
use whinchat_protocol::{BoxFuture, CalendarEventId, ErrorKind};

#[derive(Default)]
struct CountPause(AtomicU32);

impl Pause for CountPause {
    fn pause(&self, _d: Duration) -> BoxFuture<'_, ()> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }
}

fn engine() -> Engine {
    Engine::new(
        Caps::default(),
        KillSwitch::default(),
        Arc::new(CountPause::default()),
    )
}

fn engine_with(caps: Caps) -> (Engine, Arc<CountPause>) {
    let p = Arc::new(CountPause::default());
    (Engine::new(caps, KillSwitch::default(), p.clone()), p)
}

fn on() -> CalendarPair {
    CalendarPair {
        busy_block: true,
        realtime: true,
        ..CalendarPair::new("b")
    }
}

fn run_of(src: &str, dst: &str, trigger: Trigger, mode: Mode) -> PairRun {
    let mut p = on();
    p.target = dst.into();
    PairRun::new(src, &p, trigger, mode, window())
}

fn apply(src: &str, dst: &str) -> PairRun {
    run_of(src, dst, Trigger::Realtime, Mode::Apply)
}

async fn go(e: &mut Engine, a: &Fake, b: &Fake, run: &PairRun, now: i64) -> Report {
    e.run_pair(a, b, run, now).await
}

fn rich(title: &str, from: i64, to: i64) -> CalendarEvent {
    CalendarEvent {
        title: Some(title.into()),
        location: Some("Secret Room 7".into()),
        organizer: Some("Demo Boss".into()),
        online_meeting_url: Some("https://meet.example.invalid/secret".into()),
        ..busy(title, from, to)
    }
}

#[tokio::test]
async fn every_event_becomes_a_block_without_details() {
    let (a, b) = (Fake::new(), Fake::new());
    a.add_event(rich("Salary talk", 1, 2));
    a.add_event(rich("Doctor", 5, 6));
    b.add("Own lunch", 3, 4);
    let mut e = engine();
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert!(r.is_clean() && r.created == 2 && r.writes() == 2, "{r:?}");
    let blocks = b.blocks();
    assert_eq!(blocks.len(), 2);
    for blk in &blocks {
        assert_eq!(blk.title.as_deref(), Some(BUSY_TITLE));
        assert!(
            blk.location.is_none() && blk.organizer.is_none() && blk.online_meeting_url.is_none()
        );
        assert_eq!(blk.busy_status, BusyStatus::Busy);
        assert!(marker::is_from(blk.origin_marker.as_deref().unwrap(), "a"));
    }
    let times: Vec<_> = blocks.iter().map(|x| (x.start_ms, x.end_ms)).collect();
    assert_eq!(times, [(at(1), at(2)), (at(5), at(6))]);
    // Nothing of the source anywhere in the target, nor in the report.
    let dump = format!("{:?} {:?}", b.all(), r);
    for secret in [
        "Salary",
        "Doctor",
        "Secret Room",
        "Demo Boss",
        "meet.example",
    ] {
        assert!(!dump.contains(secret), "{secret}");
    }
    // The person's own event in b is as it was.
    assert_eq!(b.own().len(), 1);
    assert_eq!(b.own()[0].title.as_deref(), Some("Own lunch"));
    // Nothing was written to the source.
    assert_eq!(a.writes(), 0);
}

#[tokio::test]
async fn a_second_run_does_nothing() {
    let (a, b) = (Fake::new(), Fake::new());
    for i in 0..5 {
        a.add("x", i * 3, i * 3 + 1);
    }
    let mut e = engine();
    go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    let before = b.all();
    let (_, c, u, d) = b.counts();
    for _ in 0..3 {
        let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1000).await;
        assert!(r.is_clean() && r.writes() == 0 && r.unchanged == 5, "{r:?}");
    }
    assert_eq!(b.all(), before);
    assert_eq!(b.counts(), (b.counts().0, c, u, d));
    // Even with a fresh engine (a restart): the blocks are found again by their marker.
    let mut e2 = engine();
    let r = go(&mut e2, &a, &b, &apply("a", "b"), NOW + 2000).await;
    assert_eq!((r.writes(), r.unchanged), (0, 5));
}

#[tokio::test]
async fn a_moved_changed_or_deleted_source_updates_the_block() {
    let (a, b) = (Fake::new(), Fake::new());
    let one = a.add("one", 1, 2);
    let two = a.add("two", 5, 6);
    let three = a.add("three", 8, 9);
    let mut e = engine();
    go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    let ids: Vec<_> = b.blocks().iter().map(|x| x.id.clone()).collect();
    // Move one, change the title of two (not mirrored), delete three.
    a.edit(&one, |x| {
        x.start_ms = at(10);
        x.end_ms = at(12);
    });
    a.edit(&two, |x| x.title = Some("renamed".into()));
    a.remove(&three);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1000).await;
    assert!(r.is_clean(), "{r:?}");
    assert_eq!((r.created, r.updated, r.deleted, r.unchanged), (0, 1, 1, 1));
    let blocks = b.blocks();
    assert_eq!(blocks.len(), 2);
    let moved = blocks.iter().find(|x| x.start_ms == at(10)).unwrap();
    assert_eq!(moved.end_ms, at(12));
    assert!(
        ids.contains(&moved.id),
        "the block was updated, not replaced"
    );
    // Run again: stable.
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 2000).await;
    assert_eq!((r.writes(), r.unchanged), (0, 2));
}

#[tokio::test]
async fn an_edited_block_is_set_right_again() {
    let (a, b) = (Fake::new(), Fake::new());
    a.add("x", 1, 2);
    let mut e = engine();
    go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    let id = b.blocks()[0].id.clone();
    b.edit(&id, |x| {
        x.title = Some("Leaked title".into());
        x.location = Some("somewhere".into());
    });
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert_eq!(r.updated, 1);
    let blk = b.get(&id).unwrap();
    assert_eq!(
        (blk.title.as_deref(), blk.location.as_deref()),
        (Some(BUSY_TITLE), None)
    );
}

#[tokio::test]
async fn foreign_events_are_never_changed_or_deleted() {
    let (a, b) = (Fake::new(), Fake::new());
    a.add("x", 1, 2);
    // Events of b: the person's, one with a marker of another tool, one with a
    // marker of this program for another source account, one that looks ours
    // but with a source tag of a different account.
    b.add("mine", 1, 2);
    b.add_event(CalendarEvent {
        origin_marker: Some("other-tool:123".into()),
        ..busy("tool", 3, 4)
    });
    b.add_event(CalendarEvent {
        origin_marker: Some(marker::make("c", "some-event")),
        ..busy(BUSY_TITLE, 5, 6)
    });
    let before = b.all();
    let mut e = engine();
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!((r.created, r.updated, r.deleted), (1, 0, 0));
    for old in &before {
        assert_eq!(b.get(&old.id).as_ref(), Some(old), "untouched");
    }
    // The source goes away: only this pair's block is deleted.
    for id in a.all().iter().map(|x| x.id.clone()).collect::<Vec<_>>() {
        a.remove(&id);
    }
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert_eq!((r.deleted, r.deletes_held_back), (1, 0));
    assert_eq!(b.all().len(), 3);
    for old in &before {
        assert_eq!(b.get(&old.id).as_ref(), Some(old));
    }
}

#[tokio::test]
async fn a_block_is_never_mirrored_again_and_rings_do_not_grow() {
    let (a, b, c) = (Fake::new(), Fake::new(), Fake::new());
    a.add("a1", 1, 2);
    b.add("b1", 3, 4);
    c.add("c1", 5, 6);
    let mut e = engine();
    let pairs = [
        ("a", "b"),
        ("b", "c"),
        ("c", "a"),
        ("b", "a"),
        ("a", "c"),
        ("c", "b"),
    ];
    let acct = |k: &str| -> &Fake {
        match k {
            "a" => &a,
            "b" => &b,
            _ => &c,
        }
    };
    let mut counts = Vec::new();
    for round in 0..4 {
        for (s, d) in pairs {
            let r = go(&mut e, acct(s), acct(d), &apply(s, d), NOW + round * 1000).await;
            assert!(r.is_clean(), "{s}->{d}: {r:?}");
        }
        counts.push((a.all().len(), b.all().len(), c.all().len()));
    }
    // Each account: its own event plus one block per other account's own event.
    assert_eq!(counts[0], (3, 3, 3));
    assert!(counts.iter().all(|c| *c == counts[0]), "stable: {counts:?}");
    for f in [&a, &b, &c] {
        assert_eq!(f.own().len(), 1);
        assert_eq!(f.blocks().len(), 2);
    }
    // Removing one source removes its two blocks, nothing else.
    let id = a.own()[0].id.clone();
    a.remove(&id);
    for (s, d) in pairs {
        go(&mut e, acct(s), acct(d), &apply(s, d), NOW + 9000).await;
    }
    assert_eq!((a.all().len(), b.all().len(), c.all().len()), (2, 2, 2));
    assert_eq!(a.own().len(), 0);
}

#[tokio::test]
async fn a_dry_run_reports_and_writes_nothing() {
    let (a, b) = (Fake::new(), Fake::new());
    for i in 0..4 {
        a.add("x", i * 2, i * 2 + 1);
    }
    let mut e = engine();
    // Dry runs need no switch.
    let mut run = run_of("a", "b", Trigger::Manual, Mode::DryRun);
    run.settings = CalendarPair::new("b");
    let r = go(&mut e, &a, &b, &run, NOW).await;
    assert_eq!(r.stopped, None);
    assert_eq!(r.planned.len(), 4);
    assert!(
        r.planned
            .iter()
            .all(|(k, m)| *k == OpKind::Create && marker::parse(m).is_some())
    );
    assert_eq!(b.writes(), 0);
    assert!(b.all().is_empty());
    // After a real run, the dry run plans nothing; after a change, exactly that.
    go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    let r = go(&mut e, &a, &b, &run, NOW + 1).await;
    assert!(r.planned.is_empty() && r.unchanged == 4);
    let id = a.all()[0].id.clone();
    a.remove(&id);
    let r = go(&mut e, &a, &b, &run, NOW + 2).await;
    assert_eq!(
        r.planned.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
        [OpKind::Delete]
    );
    assert_eq!(b.blocks().len(), 4);
}

#[tokio::test]
async fn nothing_runs_unless_the_pair_is_switched_on_for_the_trigger() {
    let (a, b) = (Fake::new(), Fake::new());
    a.add("x", 1, 2);
    let mut e = engine();
    let off = CalendarPair::new("b");
    let manual_only = CalendarPair {
        busy_block: true,
        ..CalendarPair::new("b")
    };
    let realtime_only = CalendarPair {
        realtime: true,
        ..CalendarPair::new("b")
    }; // inconsistent: no busy_block
    let both = on();
    let run = |p: &CalendarPair, t, m| PairRun::new("a", p, t, m, window());
    for (p, t, runs) in [
        (&off, Trigger::Manual, false),
        (&off, Trigger::Realtime, false),
        (&manual_only, Trigger::Manual, true),
        (&manual_only, Trigger::Realtime, false),
        (&realtime_only, Trigger::Realtime, false),
        (&realtime_only, Trigger::Manual, false),
        (&both, Trigger::Realtime, true),
    ] {
        let before = b.writes();
        let r = go(
            &mut e,
            &a,
            &b,
            &run(p, t, Mode::Apply),
            NOW + i64::from(b.writes()),
        )
        .await;
        assert_eq!(r.stopped == Some(Stop::Disabled), !runs, "{p:?} {t:?}");
        if !runs {
            assert_eq!(b.writes(), before);
        }
        // Start from nothing again.
        for id in b.all().iter().map(|x| x.id.clone()).collect::<Vec<_>>() {
            b.remove(&id);
        }
        e.reset_pair("a", "b");
    }
    // Mode off and a pair onto itself never run.
    let r = go(&mut e, &a, &b, &run(&both, Trigger::Manual, Mode::Off), NOW).await;
    assert_eq!(r.stopped, Some(Stop::Disabled));
    let mut same = apply("a", "a");
    same.settings = on();
    let r = go(&mut e, &a, &a, &same, NOW).await;
    assert_eq!(r.stopped, Some(Stop::Disabled));
    assert_eq!(a.writes(), 0);
}

#[test]
fn the_default_run_is_off_and_the_default_settings_are_off() {
    let p = CalendarPair::new("b");
    let r = PairRun::new("a", &p, Trigger::Realtime, Mode::Off, window());
    assert_eq!(r.mode, Mode::Off);
    assert!(!r.settings.busy_block && !r.settings.realtime);
    assert_eq!(
        Caps::default(),
        Caps {
            per_run: 50,
            per_day: 200
        }
    );
    assert!(!KillSwitch::default().is_tripped());
    assert!(Rules::default().include_all_day);
    assert!(!Rules::default().include_tentative && !Rules::default().include_free);
}

#[tokio::test]
async fn the_caps_stop_a_run_and_a_day() {
    let (a, b) = (Fake::new(), Fake::new());
    for i in 0..12 {
        a.add("x", i * 2, i * 2 + 1);
    }
    let (mut e, _) = engine_with(Caps {
        per_run: 5,
        per_day: 8,
    });
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!((r.created, r.stopped), (5, Some(Stop::RunCap)));
    assert_eq!(b.blocks().len(), 5);
    // The next run goes on where it stopped, up to the day's cap.
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1000).await;
    assert_eq!((r.created, r.stopped), (3, Some(Stop::DayCap)));
    assert_eq!(e.writes_today(), 8);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 2000).await;
    assert_eq!((r.writes(), r.stopped), (0, Some(Stop::DayCap)));
    // The next UTC day starts a new count.
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + DAY).await;
    assert_eq!((r.created, r.stopped), (4, None));
    assert_eq!(b.blocks().len(), 12);
}

#[tokio::test]
async fn the_cap_counts_updates_and_deletes_too_and_all_pairs_share_the_day() {
    let (a, b, c) = (Fake::new(), Fake::new(), Fake::new());
    for i in 0..4 {
        a.add("x", i * 2, i * 2 + 1);
    }
    let (mut e, _) = engine_with(Caps {
        per_run: 50,
        per_day: 6,
    });
    go(&mut e, &a, &b, &apply("a", "b"), NOW).await; // 4 writes
    let r = go(&mut e, &a, &c, &apply("a", "c"), NOW).await; // 2 more, then the cap
    assert_eq!((r.created, r.stopped), (2, Some(Stop::DayCap)));
    assert_eq!(c.blocks().len(), 2);
}

#[tokio::test]
async fn the_clock_going_back_does_not_reset_the_day() {
    let (a, b) = (Fake::new(), Fake::new());
    for i in 0..6 {
        a.add("x", i * 2, i * 2 + 1);
    }
    let (mut e, _) = engine_with(Caps {
        per_run: 50,
        per_day: 3,
    });
    let day2 = (NOW / DAY + 1) * DAY + 3_600_000;
    let r = go(&mut e, &a, &b, &apply("a", "b"), day2).await;
    assert_eq!((r.created, r.stopped), (3, Some(Stop::DayCap)));
    // The clock jumps back a day (skew, a wrong time zone fix): still the same budget.
    let r = go(&mut e, &a, &b, &apply("a", "b"), day2 - DAY).await;
    assert_eq!((r.writes(), r.stopped), (0, Some(Stop::DayCap)));
    let r = go(&mut e, &a, &b, &apply("a", "b"), day2 - 5 * DAY).await;
    assert_eq!(r.writes(), 0);
    // Forward again, a new day: goes on.
    let r = go(&mut e, &a, &b, &apply("a", "b"), day2 + DAY).await;
    assert_eq!(r.created, 3);
}

#[tokio::test]
async fn the_kill_switch_stops_everything_and_stays_tripped() {
    let (a, b) = (Fake::new(), Fake::new());
    for i in 0..6 {
        a.add("x", i * 2, i * 2 + 1);
    }
    let kill = KillSwitch::default();
    let mut e = Engine::new(
        Caps::default(),
        kill.clone(),
        Arc::new(CountPause::default()),
    );
    kill.trip();
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!((r.stopped, b.writes()), (Some(Stop::KillSwitch), 0));
    assert_eq!(a.counts().0 + b.counts().0, 0, "not even read");
    // Even a dry run does nothing while it is tripped.
    let r = go(
        &mut e,
        &a,
        &b,
        &run_of("a", "b", Trigger::Manual, Mode::DryRun),
        NOW,
    )
    .await;
    assert_eq!(r.stopped, Some(Stop::KillSwitch));
    kill.reset();
    // Tripped from outside in the middle of a run: stops before the next write.
    let k = kill.clone();
    let n = Arc::new(AtomicU32::new(0));
    let n2 = n.clone();
    b.before_write(move |_| {
        if n2.fetch_add(1, Ordering::SeqCst) == 2 {
            k.trip();
        }
    });
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert_eq!(r.stopped, Some(Stop::KillSwitch));
    assert!(b.writes() <= 3 && b.writes() >= 2, "{}", b.writes());
    let w = b.writes();
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 2).await;
    assert_eq!((r.stopped, b.writes()), (Some(Stop::KillSwitch), w));
}

#[tokio::test]
async fn a_rate_limit_stops_the_run_and_the_pair_backs_off() {
    let (a, b) = (Fake::new(), Fake::new());
    for i in 0..6 {
        a.add("x", i * 2, i * 2 + 1);
    }
    let (mut e, pause) = engine_with(Caps::default());
    b.script_writes(&[None, None, Some(ErrorKind::RateLimited)]);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!((r.created, r.stopped), (2, Some(Stop::RateLimited)));
    assert_eq!(
        r.failed,
        [Failed {
            kind: OpKind::Create,
            error: ErrorKind::RateLimited
        }]
    );
    assert_eq!(b.writes(), 2);
    // Straight away: backing off, nothing is asked.
    let reads = b.counts().0;
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 30_000).await;
    assert!(matches!(r.stopped, Some(Stop::BackingOff { until_ms }) if until_ms == NOW + 60_000));
    assert_eq!(b.counts().0, reads);
    // Later the rest is done, and the back-off is over for good.
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 61_000).await;
    assert!(r.is_clean() && r.created == 4, "{r:?}");
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 62_000).await;
    assert_eq!(r.stopped, None);
    assert_eq!(
        pause.0.load(Ordering::SeqCst),
        0,
        "a rate limit is not retried in the run"
    );
}

#[tokio::test]
async fn the_back_off_doubles() {
    let (a, b) = (Fake::new(), Fake::new());
    a.add("x", 1, 2);
    let (mut e, _) = engine_with(Caps::default());
    let mut t = NOW;
    let mut waits = Vec::new();
    for _ in 0..4 {
        b.script_writes(&[Some(ErrorKind::RateLimited)]);
        go(&mut e, &a, &b, &apply("a", "b"), t).await;
        let r = go(&mut e, &a, &b, &apply("a", "b"), t + 1).await;
        let Some(Stop::BackingOff { until_ms }) = r.stopped else {
            panic!("{r:?}")
        };
        waits.push((until_ms - t) / 1000);
        t = until_ms;
    }
    assert_eq!(waits, [60, 120, 240, 480]);
}

#[tokio::test]
async fn transient_errors_are_retried_and_the_rest_goes_on() {
    let (a, b) = (Fake::new(), Fake::new());
    for i in 0..3 {
        a.add("x", i * 2, i * 2 + 1);
    }
    let (mut e, pause) = engine_with(Caps::default());
    // The first create fails twice, then works (3 tries).
    b.script_writes(&[Some(ErrorKind::Network), Some(ErrorKind::Network)]);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert!(r.is_clean() && r.created == 3, "{r:?}");
    assert_eq!(pause.0.load(Ordering::SeqCst), 2);
    // A create that keeps failing: three tries, then reported, the others go on.
    let (a, b) = (Fake::new(), Fake::new());
    for i in 0..3 {
        a.add("x", i * 2, i * 2 + 1);
    }
    let (mut e, _) = engine_with(Caps::default());
    b.script_writes(&[
        Some(ErrorKind::Network),
        Some(ErrorKind::Network),
        Some(ErrorKind::Network),
    ]);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!(
        r.failed,
        [Failed {
            kind: OpKind::Create,
            error: ErrorKind::Network
        }]
    );
    assert_eq!((r.created, r.stopped), (2, None));
    assert_eq!(b.blocks().len(), 2);
    // The failed run backs the pair off; after that one run finishes the job.
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert!(matches!(r.stopped, Some(Stop::BackingOff { .. })));
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 61_000).await;
    assert!(r.is_clean() && r.created == 1, "{r:?}");
    assert_eq!(b.blocks().len(), 3);
}

#[tokio::test]
async fn a_service_error_is_reported_not_retried() {
    let (a, b) = (Fake::new(), Fake::new());
    a.add("x", 1, 2);
    let (mut e, pause) = engine_with(Caps::default());
    b.script_writes(&[Some(ErrorKind::PermissionDenied)]);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!(
        r.failed,
        [Failed {
            kind: OpKind::Create,
            error: ErrorKind::PermissionDenied
        }]
    );
    assert_eq!(pause.0.load(Ordering::SeqCst), 0);
    assert_eq!(b.blocks().len(), 0);
}

#[tokio::test]
async fn a_block_changed_meanwhile_is_a_conflict_and_the_run_plans_again() {
    let (a, b) = (Fake::new(), Fake::new());
    let id = a.add("x", 1, 2);
    let mut e = engine();
    go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    a.edit(&id, |x| {
        x.start_ms = at(7);
        x.end_ms = at(8);
    });
    // Someone touches the block just before our update goes out: its etag changes.
    let touched = Arc::new(AtomicU32::new(0));
    let t2 = touched.clone();
    b.before_write(move |events| {
        if t2.fetch_add(1, Ordering::SeqCst) == 0 {
            for ev in events.values_mut() {
                ev.etag = Some("\"changed\"".into());
            }
        }
    });
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert!(r.is_clean(), "{r:?}");
    assert_eq!(r.updated, 1, "{r:?}");
    assert_eq!(b.blocks()[0].start_ms, at(7));
    // Same for a delete.
    a.remove(&id);
    let t3 = Arc::new(AtomicU32::new(0));
    let t4 = t3.clone();
    b.before_write(move |events| {
        if t4.fetch_add(1, Ordering::SeqCst) == 0 {
            for ev in events.values_mut() {
                ev.etag = Some("\"again\"".into());
            }
        }
    });
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 2).await;
    assert!(r.is_clean() && r.deleted == 1, "{r:?}");
    assert!(b.blocks().is_empty());
}

#[tokio::test]
async fn a_conflict_that_will_not_go_away_is_reported_after_two_plans() {
    let (a, b) = (Fake::new(), Fake::new());
    let id = a.add("x", 1, 2);
    let mut e = engine();
    go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    a.edit(&id, |x| {
        x.start_ms = at(7);
        x.end_ms = at(8);
    });
    // The etag changes before every write: nothing gets through.
    let n = Arc::new(AtomicU32::new(0));
    let n2 = n.clone();
    b.before_write(move |events| {
        n2.fetch_add(1, Ordering::SeqCst);
        for ev in events.values_mut() {
            ev.etag = Some(format!("\"x{}\"", n2.load(Ordering::SeqCst)));
        }
    });
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert_eq!(
        r.failed,
        [Failed {
            kind: OpKind::Update,
            error: ErrorKind::Conflict
        }]
    );
    assert!(
        n.load(Ordering::SeqCst) <= 3,
        "bounded: {}",
        n.load(Ordering::SeqCst)
    );
    assert_eq!(b.writes(), 1, "only the first create got through");
}

#[tokio::test]
async fn a_create_that_finds_its_block_already_there_does_not_duplicate() {
    // The target's listing misses the block (it is outside the window it listed), but the
    // server knows the marker: the create is a conflict, the run reads again.
    let (a, b) = (Fake::new(), Fake::new());
    a.add("x", 1, 2);
    let mut e = engine();
    go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!(b.blocks().len(), 1);
    // Hide it from the first listing only.
    let hidden = b.blocks()[0].clone();
    b.remove(&hidden.id);
    let mut again = hidden.clone();
    again.id = CalendarEventId("e99".into());
    let put_back = Arc::new(std::sync::Mutex::new(Some(again)));
    let p2 = put_back.clone();
    b.before_write(move |events| {
        if let Some(ev) = p2.lock().unwrap().take() {
            events.insert(ev.id.0.clone(), ev);
        }
    });
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert!(r.is_clean(), "{r:?}");
    assert_eq!(b.blocks().len(), 1, "no duplicate");
}

#[tokio::test]
async fn a_backend_that_loses_the_marker_is_stopped_and_cleaned_up() {
    let (a, b) = (Fake::new(), Fake::new());
    a.add("x", 1, 2);
    a.add("y", 3, 4);
    b.drop_markers(true);
    let mut e = engine();
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!(r.stopped, Some(Stop::MarkerNotStored));
    assert!(b.all().is_empty(), "what was made is taken back");
    assert_eq!(r.created, 0);
    // The pair stays off until the person resets it.
    b.drop_markers(false);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert_eq!(r.stopped, Some(Stop::MarkerNotStored));
    e.reset_pair("a", "b");
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 2).await;
    assert!(r.is_clean() && r.created == 2);
}

#[tokio::test]
async fn an_empty_or_failed_source_does_not_wipe_the_target() {
    let (a, b) = (Fake::new(), Fake::new());
    for i in 0..5 {
        a.add("x", i * 2, i * 2 + 1);
    }
    let mut e = engine();
    go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    // The source fails to list: nothing deleted, the pair backs off.
    a.script_lists(&[Some(ErrorKind::Network)]);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert_eq!(
        r.stopped,
        Some(Stop::SourceUnreadable(Some(ErrorKind::Network)))
    );
    assert_eq!(b.blocks().len(), 5);
    // The source lists an empty window (a partial read): deletions are held back.
    let all: Vec<_> = a.all().iter().map(|x| x.id.clone()).collect();
    for id in &all {
        a.remove(id);
    }
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 120_000).await;
    assert_eq!((r.deleted, r.deletes_held_back), (0, 5));
    assert_eq!(b.blocks().len(), 5);
    // The person allowed it: they go.
    let mut run = apply("a", "b");
    run.rules.allow_mass_delete = true;
    let r = go(&mut e, &a, &b, &run, NOW + 121_000).await;
    assert_eq!(r.deleted, 5);
    // A few blocks and an empty source: not "mass".
    let (a, b) = (Fake::new(), Fake::new());
    a.add("x", 1, 2);
    go(&mut e, &a, &b, &apply("a", "b"), NOW + 200_000).await;
    let id = a.all()[0].id.clone();
    a.remove(&id);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 200_001).await;
    assert_eq!(r.deleted, 1);
}

#[tokio::test]
async fn a_second_block_of_the_same_event_is_removed() {
    let (a, b) = (Fake::new(), Fake::new());
    a.add("x", 1, 2);
    let mut e = engine();
    go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    let mut dup = b.blocks()[0].clone();
    dup.id = CalendarEventId("zz-dup".into());
    b.add_event(dup);
    assert_eq!(b.blocks().len(), 2);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert_eq!((r.deleted, r.created, r.updated), (1, 0, 0));
    assert_eq!(b.blocks().len(), 1);
    assert_ne!(b.blocks()[0].id.0, "zz-dup");
}

#[tokio::test]
async fn the_rules_decide_what_is_mirrored() {
    let (a, b) = (Fake::new(), Fake::new());
    let mk = |status, all_day: bool, from, to| CalendarEvent {
        busy_status: status,
        all_day,
        ..busy("t", from, to)
    };
    a.add_event(mk(BusyStatus::Busy, false, 1, 2));
    a.add_event(mk(BusyStatus::OutOfOffice, false, 3, 4));
    a.add_event(mk(BusyStatus::Unknown, false, 5, 6));
    a.add_event(mk(BusyStatus::Tentative, false, 7, 8));
    a.add_event(mk(BusyStatus::Free, false, 9, 10));
    a.add_event(mk(BusyStatus::WorkingElsewhere, false, 11, 12));
    a.add_event(mk(BusyStatus::Busy, true, 24, 48));
    a.add_event(mk(BusyStatus::Busy, false, 13, 13)); // no duration
    let mut e = engine();
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!(r.created, 4, "busy, out of office, unknown, all-day");
    let all_day = b.blocks().into_iter().find(|x| x.all_day).unwrap();
    assert_eq!((all_day.start_ms, all_day.end_ms), (at(24), at(48)));
    // With the other options on.
    let b2 = Fake::new();
    let mut run = apply("a", "b");
    run.rules.include_tentative = true;
    run.rules.include_free = true;
    let r = go(&mut e, &a, &b2, &run, NOW + 1).await;
    assert_eq!(r.created, 7, "everything with a duration (and the day)");
    // And with all-day off.
    let b3 = Fake::new();
    let mut run = apply("a", "b");
    run.rules.include_all_day = false;
    let r = go(&mut e, &a, &b3, &run, NOW + 2).await;
    assert_eq!(r.created, 3);
    // Only some source calendars.
    let b4 = Fake::new();
    let mut run = apply("a", "b");
    run.rules.source_calendars = Some(vec![whinchat_protocol::CalendarId("nope".into())]);
    let r = go(&mut e, &a, &b4, &run, NOW + 3).await;
    assert_eq!(r.created, 0);
}

#[tokio::test]
async fn an_all_day_block_in_another_zone_is_unchanged() {
    let (a, b) = (Fake::new(), Fake::new());
    a.add_event(CalendarEvent {
        all_day: true,
        ..busy("d", 24, 48)
    });
    let mut e = engine();
    go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    // The target keeps the day as its own midnight, two hours earlier.
    let id = b.blocks()[0].id.clone();
    b.edit(&id, |x| {
        x.start_ms -= 2 * H;
        x.end_ms -= 2 * H;
    });
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert_eq!((r.writes(), r.unchanged), (0, 1), "{r:?}");
    // A different number of days is a change.
    let src = a.all()[0].id.clone();
    a.edit(&src, |x| x.end_ms += DAY);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 2).await;
    assert_eq!(r.updated, 1);
}

#[tokio::test]
async fn blocks_of_other_pairs_in_the_target_are_left_alone() {
    let (a, b, c) = (Fake::new(), Fake::new(), Fake::new());
    a.add("a1", 1, 2);
    c.add("c1", 3, 4);
    let mut e = engine();
    go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    go(&mut e, &c, &b, &apply("c", "b"), NOW).await;
    assert_eq!(b.blocks().len(), 2);
    // a loses everything; its pair removes only its own block (and holds back nothing: one block).
    let id = a.all()[0].id.clone();
    a.remove(&id);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert_eq!(r.deleted, 1);
    let left = b.blocks();
    assert_eq!(left.len(), 1);
    assert!(marker::is_from(
        left[0].origin_marker.as_deref().unwrap(),
        "c"
    ));
}

#[tokio::test]
async fn a_pair_that_cannot_work_says_why() {
    let (a, b) = (Fake::new(), Fake::new());
    a.add("x", 1, 2);
    let mut e = engine();
    b.read_only(true);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!(r.stopped, Some(Stop::TargetUnwritable));
    // A read-only target can still be dry-run.
    let r = go(
        &mut e,
        &a,
        &b,
        &run_of("a", "b", Trigger::Manual, Mode::DryRun),
        NOW,
    )
    .await;
    assert_eq!((r.stopped, r.planned.len()), (None, 1));
    b.read_only(false);
    a.cannot_read(true);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!(r.stopped, Some(Stop::SourceUnreadable(None)));
    a.cannot_read(false);
    b.set_calendars(vec![whinchat_protocol::Calendar {
        id: whinchat_protocol::CalendarId("ro".into()),
        name: "ro".into(),
        writable: false,
        primary: true,
    }]);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!(r.stopped, Some(Stop::TargetUnwritable));
    assert_eq!(b.writes(), 0);
    // A target that fails to list.
    b.set_calendars(vec![whinchat_protocol::Calendar {
        id: whinchat_protocol::CalendarId("main".into()),
        name: "m".into(),
        writable: true,
        primary: true,
    }]);
    b.script_lists(&[Some(ErrorKind::Network)]);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert_eq!(
        r.stopped,
        Some(Stop::TargetUnreadable(Some(ErrorKind::Network)))
    );
}

#[tokio::test]
async fn skew_between_the_clocks_makes_no_duplicates_and_no_deletions() {
    let (a, b) = (Fake::new(), Fake::new());
    // Events around the edges of the window (the window moves with `now`).
    for h in [-30, -23, -1, 0, 1, 24, 24 * 29, 24 * 30 - 1] {
        a.add("x", h, h + 1);
    }
    let mut e = engine();
    let mut seen = std::collections::BTreeSet::new();
    // The clock jitters a few minutes and an hour back and forth.
    for (i, skew) in [
        0, -600_000, 600_000, -3_600_000, 3_600_000, 0, 59_000, -59_000,
    ]
    .iter()
    .enumerate()
    {
        let mut run = apply("a", "b");
        run.window = TimeRange {
            start_ms: NOW + skew - DAY,
            end_ms: NOW + skew + 30 * DAY,
        };
        let r = go(&mut e, &a, &b, &run, NOW + skew + (i as i64) * 61_000).await;
        assert!(
            r.is_clean() || matches!(r.stopped, Some(Stop::BackingOff { .. })),
            "{r:?}"
        );
        assert_eq!(r.deleted, 0, "a window edge never deletes a block");
        for blk in b.blocks() {
            seen.insert(blk.origin_marker.clone().unwrap());
        }
        // One block per marker, always.
        let mut markers: Vec<_> = b
            .blocks()
            .iter()
            .map(|x| x.origin_marker.clone().unwrap())
            .collect();
        markers.sort();
        let n = markers.len();
        markers.dedup();
        assert_eq!(n, markers.len(), "no duplicates");
    }
    assert_eq!(b.blocks().len(), seen.len());
    assert!(b.blocks().len() >= 6);
}

#[tokio::test]
async fn reports_and_logs_hold_no_event_details() {
    let (a, b) = (Fake::new(), Fake::new());
    a.add_event(rich("Confidential merger call", 1, 2));
    let mut e = engine();
    let dry = go(
        &mut e,
        &a,
        &b,
        &run_of("a", "b", Trigger::Manual, Mode::DryRun),
        NOW,
    )
    .await;
    let real = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    for r in [&dry, &real] {
        let text = format!("{r:?}");
        assert!(
            !text.contains("Confidential")
                && !text.contains("Secret")
                && !text.contains("meet.example")
        );
    }
}

#[tokio::test]
async fn recurring_instances_are_mirrored_one_by_one() {
    let (a, b) = (Fake::new(), Fake::new());
    for i in 0..3 {
        a.add_event(CalendarEvent {
            id: CalendarEventId(format!("series.ics#{}", at(i * 24))),
            ..busy("daily", i * 24 + 1, i * 24 + 2)
        });
    }
    // (The fake assigns ids itself: use what it made.)
    let mut e = engine();
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW).await;
    assert_eq!(r.created, 3);
    // One instance is cancelled.
    let id = a.all()[1].id.clone();
    a.remove(&id);
    let r = go(&mut e, &a, &b, &apply("a", "b"), NOW + 1).await;
    assert_eq!((r.deleted, r.unchanged), (1, 2));
}

#[test]
fn the_planner_is_pure_and_deterministic() {
    let src: Vec<CalendarEvent> = (0..5)
        .map(|i| CalendarEvent {
            id: CalendarEventId(format!("s{i}")),
            ..busy("x", i * 2, i * 2 + 1)
        })
        .collect();
    let cal = whinchat_protocol::CalendarId("main".into());
    let rules = Rules::default();
    let input = PlanInput {
        source_account: "a",
        target_calendar: &cal,
        source: &src,
        target: &[],
        rules: &rules,
    };
    let (p1, p2) = (plan(&input), plan(&input));
    assert_eq!(p1, p2);
    assert_eq!(p1.ops.len(), 5);
    assert!(
        p1.ops
            .iter()
            .all(|o| matches!(o, Op::Create(e) if e.title.as_deref() == Some(BUSY_TITLE)))
    );
    // Plan from its own result: nothing left.
    let made: Vec<CalendarEvent> = p1
        .ops
        .iter()
        .enumerate()
        .map(|(i, o)| match o {
            Op::Create(e) => CalendarEvent {
                id: CalendarEventId(format!("t{i}")),
                etag: Some("\"1\"".into()),
                ..e.clone()
            },
            _ => unreachable!(),
        })
        .collect();
    let again = plan(&PlanInput {
        target: &made,
        ..input
    });
    assert!(again.ops.is_empty() && again.unchanged == 5);
}
