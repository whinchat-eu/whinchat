//! The calendar through the hub, with fake backends that hold an in-memory calendar:
//! the read-only view, the settings of the mirroring (off by default, never exported),
//! the dry run and the scheduler. No real service is involved.

use serde_json::Value;
use whinchat_protocol::{BusyStatus, CalendarEvent, ErrorKind};

use super::*;
use crate::core::calendar::fake::Fake as CalFake;
use crate::core::state::now_ms;
use crate::core::{CalendarCommand, CalendarView};

const H: i64 = 3_600_000;

/// An event `from_h` to `to_h` hours from now.
fn ev(title: &str, from_h: i64, to_h: i64) -> CalendarEvent {
    let now = now_ms();
    CalendarEvent {
        title: Some(title.into()),
        start_ms: now + from_h * H,
        end_ms: now + to_h * H,
        busy_status: BusyStatus::Busy,
        ..CalendarEvent::default()
    }
}

/// Two corporate fakes that offer a calendar.
fn factory() -> Arc<FakeFactory> {
    let f = FakeFactory::new(&["p1", "p2"]);
    *f.setup.lock().unwrap() = Some(Box::new(|fake: &Fake| {
        let mut c = fake.caps.lock().unwrap();
        c.calendar_read = true;
        c.calendar_write = true;
    }));
    f
}

/// `(source, busyBlock, realtime)` of every stored pair, read from the account store file.
fn stored_pairs(h: &Harness) -> Vec<(String, bool, bool)> {
    let v = read_json(&h.dir.join("gui-accounts.json"));
    let mut out = Vec::new();
    for a in v["accounts"].as_array().into_iter().flatten() {
        for p in a["calendarPairs"].as_array().into_iter().flatten() {
            let src = format!(
                "{}:{}",
                a["backend"].as_str().unwrap_or(""),
                a["profile"].as_str().unwrap_or("")
            );
            out.push((src, p["busyBlock"] == true, p["realtime"] == true));
        }
    }
    out
}

fn cal(h: &Harness, profile: &str) -> Arc<CalFake> {
    h.factory.fake(profile).cal.clone()
}

fn view(h: &Harness) -> CalendarView {
    h.core.calendar_view()
}

fn agenda(h: &Harness) -> Value {
    serde_json::from_str(&view(h).agenda_json).unwrap_or_default()
}

fn pair(h: &Harness, src: &str, dst: &str) -> Value {
    let all: Vec<Value> = serde_json::from_str(&view(h).pairs_json).unwrap();
    all.into_iter()
        .find(|p| p["source"] == src && p["target"] == dst)
        .unwrap_or_else(|| panic!("no pair {src} to {dst}"))
}

fn cmd(h: &Harness, c: CalendarCommand) {
    h.send(Command::Calendar(c));
}

fn range(h: &Harness) {
    let now = now_ms();
    cmd(
        h,
        CalendarCommand::SetRange {
            start_ms: now - 24 * H,
            end_ms: now + 7 * 24 * H,
        },
    );
}

async fn until_agenda(h: &Harness, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    until_ok(what, || done(&agenda(h))).await;
    agenda(h)
}

async fn until_status(h: &Harness, src: &str, dst: &str, state: &str) -> Value {
    until_ok("pair status", || {
        pair(h, src, dst)["status"]["state"] == state
    })
    .await;
    pair(h, src, dst)["status"].clone()
}

async fn ready2(name: &str) -> Harness {
    let f = factory();
    let h = start(name, &f);
    h.ready(&["p1", "p2"]).await;
    h
}

fn on(h: &Harness, src: &str, dst: &str) {
    cmd(
        h,
        CalendarCommand::SetBusyBlock {
            source: src.into(),
            target: dst.into(),
            on: true,
        },
    );
}

fn realtime(h: &Harness, src: &str, dst: &str, confirmed: bool) {
    cmd(
        h,
        CalendarCommand::SetRealtime {
            source: src.into(),
            target: dst.into(),
            on: true,
            confirmed,
        },
    );
}

#[tokio::test]
async fn the_view_merges_the_accounts_and_marks_overlaps_between_them() {
    let h = ready2("cal-view").await;
    assert!(view(&h).available);
    cal(&h, "p1").add_event(ev("Review", 2, 4));
    cal(&h, "p1").add_event(ev("Later", 30, 31));
    cal(&h, "p2").add_event(CalendarEvent {
        title: None,
        ..ev("hidden", 3, 5)
    });
    range(&h);
    let a = until_agenda(&h, "events", |a| {
        a["events"].as_array().is_some_and(|e| e.len() == 3)
    })
    .await;
    let events = a["events"].as_array().unwrap();
    // In time order, with the account's colour slot; the hidden title is empty.
    assert_eq!(events[0]["title"], "Review");
    assert_eq!(events[1]["title"], "");
    assert_eq!(events[0]["account"], "corp:p1");
    assert_eq!(events[1]["account"], "corp:p2");
    // The two that overlap share a conflict group and name the other account.
    assert!(events[0]["conflict"].as_i64().unwrap() >= 0);
    assert_eq!(events[0]["conflict"], events[1]["conflict"]);
    assert_eq!(events[2]["conflict"], -1);
    assert_eq!(a["conflicts"].as_array().unwrap().len(), 1);
    assert_eq!(a["conflicts"][0]["count"], 2);
    assert!(
        events[0]["conflictWith"]
            .as_array()
            .is_some_and(|w| w.len() == 1)
    );
    assert!(
        a["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["status"] == "ok")
    );
    // Reading only: nothing was written anywhere.
    for p in ["p1", "p2"] {
        assert_eq!(cal(&h, p).writes(), 0);
    }
    assert!(!view(&h).loading);
}

#[tokio::test]
async fn an_account_without_the_permission_says_which_one_is_missing() {
    let h = ready2("cal-denied").await;
    cal(&h, "p1").add_event(ev("Mine", 1, 2));
    cal(&h, "p2").script_lists(&[Some(ErrorKind::PermissionDenied)]);
    range(&h);
    let a = until_agenda(&h, "denied", |a| {
        a["accounts"]
            .as_array()
            .is_some_and(|l| l.iter().any(|x| x["status"] == "denied"))
    })
    .await;
    let denied = a["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["status"] == "denied")
        .unwrap();
    assert_eq!(denied["key"], "corp:p2");
    assert_eq!(denied["scope"], "Calendars.Read");
    // The other account still shows its events.
    assert_eq!(a["events"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_failing_account_is_marked_and_the_calendar_switch_stops_the_call() {
    let h = ready2("cal-failed").await;
    cal(&h, "p1").script_lists(&[Some(ErrorKind::Network)]);
    range(&h);
    let a = until_agenda(&h, "error", |a| {
        a["accounts"]
            .as_array()
            .is_some_and(|l| l.iter().any(|x| x["status"] == "error"))
    })
    .await;
    let bad = a["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["status"] == "error")
        .unwrap();
    assert_eq!(
        (bad["key"].as_str(), bad["error"].as_str()),
        (Some("corp:p1"), Some("network"))
    );
    // Switched off in the privacy settings: not asked at all.
    h.send(Command::SetFeatureEnabled {
        account: "corp:p2".into(),
        feature: "calendar".into(),
        enabled: false,
    });
    let before = cal(&h, "p2").counts().0;
    cmd(&h, CalendarCommand::Refresh { force: true });
    let a = until_agenda(&h, "off", |a| {
        a["accounts"]
            .as_array()
            .is_some_and(|l| l.iter().any(|x| x["status"] == "off"))
    })
    .await;
    assert_eq!(cal(&h, "p2").counts().0, before);
    assert_eq!(a["accounts"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn every_switch_is_off_until_the_person_sets_it() {
    let h = ready2("cal-switches").await;
    let p = pair(&h, "corp:p1", "corp:p2");
    assert_eq!(
        (&p["busyBlock"], &p["realtime"]),
        (&false.into(), &false.into())
    );
    assert!(p["canWrite"].as_bool().unwrap());
    // Real time without the mirroring, or without the warning, stays off.
    realtime(&h, "corp:p1", "corp:p2", true);
    on(&h, "corp:p1", "corp:p2");
    until_ok("busy on", || {
        pair(&h, "corp:p1", "corp:p2")["busyBlock"] == true
    })
    .await;
    realtime(&h, "corp:p1", "corp:p2", false);
    h.idle().await;
    assert_eq!(pair(&h, "corp:p1", "corp:p2")["realtime"], false);
    realtime(&h, "corp:p1", "corp:p2", true);
    until_ok("realtime on", || {
        pair(&h, "corp:p1", "corp:p2")["realtime"] == true
    })
    .await;
    // The other direction is its own pair.
    assert_eq!(pair(&h, "corp:p2", "corp:p1")["busyBlock"], false);
    // The switches are kept in the account store, as `calendarPairs`.
    until_ok("stored", || {
        stored_pairs(&h).contains(&("corp:p1".into(), true, true))
    })
    .await;
    // Switching the mirroring off switches real time off with it.
    cmd(
        &h,
        CalendarCommand::SetBusyBlock {
            source: "corp:p1".into(),
            target: "corp:p2".into(),
            on: false,
        },
    );
    until_ok("off", || {
        let p = pair(&h, "corp:p1", "corp:p2");
        p["busyBlock"] == false && p["realtime"] == false
    })
    .await;
    // A pair of an account with itself does not exist.
    let all: Vec<Value> = serde_json::from_str(&view(&h).pairs_json).unwrap();
    assert!(all.iter().all(|p| p["source"] != p["target"]));
}

#[tokio::test]
async fn a_dry_run_says_what_would_happen_and_writes_nothing() {
    let h = ready2("cal-dry").await;
    cal(&h, "p1").add_event(ev("One", 1, 2));
    cal(&h, "p1").add_event(ev("Two", 3, 4));
    cmd(
        &h,
        CalendarCommand::DryRun {
            source: "corp:p1".into(),
            target: "corp:p2".into(),
        },
    );
    let s = until_status(&h, "corp:p1", "corp:p2", "done").await;
    assert_eq!(
        (s["dry"].as_bool(), s["create"].as_u64()),
        (Some(true), Some(2))
    );
    assert_eq!(cal(&h, "p2").writes(), 0);
    // The switch is still off.
    assert_eq!(pair(&h, "corp:p1", "corp:p2")["busyBlock"], false);
}

#[tokio::test]
async fn mirroring_on_request_needs_its_switch_and_makes_blocks_without_details() {
    let h = ready2("cal-now").await;
    let secret = CalendarEvent {
        location: Some("Secret Room".into()),
        organizer: Some("Demo Boss".into()),
        ..ev("Salary talk", 2, 3)
    };
    cal(&h, "p1").add_event(secret);
    let own = cal(&h, "p2").add("Own appointment", 10, 11);
    let mirror = || {
        cmd(
            &h,
            CalendarCommand::MirrorNow {
                source: "corp:p1".into(),
                target: "corp:p2".into(),
            },
        );
    };
    mirror();
    let s = until_status(&h, "corp:p1", "corp:p2", "stopped").await;
    assert_eq!(s["stop"], "disabled");
    assert_eq!(cal(&h, "p2").writes(), 0);
    on(&h, "corp:p1", "corp:p2");
    until_ok("on", || pair(&h, "corp:p1", "corp:p2")["busyBlock"] == true).await;
    mirror();
    let s = until_status(&h, "corp:p1", "corp:p2", "done").await;
    assert_eq!(s["create"], 1);
    let blocks = cal(&h, "p2").blocks();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].title.as_deref(), Some("Busy"));
    assert!(blocks[0].location.is_none() && blocks[0].organizer.is_none());
    assert!(blocks[0].origin_marker.is_some());
    // The person's own event is untouched, and a second run does nothing.
    assert!(cal(&h, "p2").get(&own).is_some());
    mirror();
    until_ok("second run", || cal(&h, "p2").counts().0 >= 2).await;
    h.idle().await;
    assert_eq!(cal(&h, "p2").writes(), 1);
}

#[tokio::test]
async fn the_scheduler_acts_only_on_pairs_switched_on_for_real_time() {
    let h = ready2("cal-tick").await;
    let src = cal(&h, "p1");
    let dst = cal(&h, "p2");
    let id = src.add_event(ev("Standup", 2, 3));
    let own = dst.add("Own appointment", 6, 7);
    // Nothing is switched on: a tick does nothing, not even a read.
    h.core.calendar_tick().await;
    assert_eq!((src.counts().0, dst.counts().0), (0, 0));
    // Mirroring on request only: still nothing by itself.
    on(&h, "corp:p1", "corp:p2");
    until_ok("on", || pair(&h, "corp:p1", "corp:p2")["busyBlock"] == true).await;
    h.core.calendar_tick().await;
    assert_eq!(dst.writes(), 0);
    // Real time on: the block appears, moves with the source and goes with it.
    realtime(&h, "corp:p1", "corp:p2", true);
    until_ok("rt", || pair(&h, "corp:p1", "corp:p2")["realtime"] == true).await;
    h.core.calendar_tick().await;
    assert_eq!(dst.blocks().len(), 1);
    h.core.calendar_tick().await;
    assert_eq!(dst.writes(), 1, "a second tick finds nothing to do");
    src.edit(&id, |e| {
        e.start_ms += H;
        e.end_ms += H;
    });
    h.core.calendar_tick().await;
    assert_eq!(dst.blocks()[0].start_ms, src.get(&id).unwrap().start_ms);
    src.remove(&id);
    h.core.calendar_tick().await;
    assert!(dst.blocks().is_empty());
    // Whatever happened, the person's own event is still there, unchanged.
    assert_eq!(
        dst.get(&own).unwrap().title.as_deref(),
        Some("Own appointment")
    );
    assert_eq!(dst.own().len(), 1);
}

#[tokio::test]
async fn two_directions_do_not_chase_each_other() {
    let h = ready2("cal-loop").await;
    let (a, b) = (cal(&h, "p1"), cal(&h, "p2"));
    a.add_event(ev("From A", 2, 3));
    b.add_event(ev("From B", 5, 6));
    for (s, t) in [("corp:p1", "corp:p2"), ("corp:p2", "corp:p1")] {
        on(&h, s, t);
        until_ok("on", || pair(&h, s, t)["busyBlock"] == true).await;
        realtime(&h, s, t, true);
        until_ok("rt", || pair(&h, s, t)["realtime"] == true).await;
    }
    for _ in 0..4 {
        h.core.calendar_tick().await;
    }
    // One block each way, nothing more, and no block of a block.
    assert_eq!((a.blocks().len(), b.blocks().len()), (1, 1));
    assert_eq!((a.own().len(), b.own().len()), (1, 1));
    let writes = (a.writes(), b.writes());
    for _ in 0..3 {
        h.core.calendar_tick().await;
    }
    assert_eq!((a.writes(), b.writes()), writes);
}

#[tokio::test]
async fn real_time_stops_when_the_mirroring_feature_is_switched_off() {
    let h = ready2("cal-feature").await;
    cal(&h, "p1").add_event(ev("Standup", 2, 3));
    on(&h, "corp:p1", "corp:p2");
    until_ok("on", || pair(&h, "corp:p1", "corp:p2")["busyBlock"] == true).await;
    realtime(&h, "corp:p1", "corp:p2", true);
    until_ok("rt", || pair(&h, "corp:p1", "corp:p2")["realtime"] == true).await;
    h.send(Command::SetFeatureEnabled {
        account: "corp:p2".into(),
        feature: "calendar-sync".into(),
        enabled: false,
    });
    until_ok("off", || pair(&h, "corp:p1", "corp:p2")["off"] == true).await;
    h.core.calendar_tick().await;
    assert_eq!(cal(&h, "p2").writes(), 0);
}

#[tokio::test]
async fn a_sign_out_removes_the_pairs_that_name_the_account() {
    let h = ready2("cal-signout").await;
    on(&h, "corp:p1", "corp:p2");
    on(&h, "corp:p2", "corp:p1");
    until_ok("on", || pair(&h, "corp:p1", "corp:p2")["busyBlock"] == true).await;
    h.send(Command::SignOut("corp:p2".into()));
    until_ok("gone", || h.account_ids() == ["corp:p1"]).await;
    let all: Vec<Value> = serde_json::from_str(&view(&h).pairs_json).unwrap();
    assert!(all.is_empty());
    until_ok("stored", || {
        stored_pairs(&h).is_empty() && h.dir.join("gui-accounts.json").exists()
    })
    .await;
}

// ---- export and import ----

fn file(dir: &std::path::Path, name: &str, text: &str) -> String {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p.to_string_lossy().into_owned()
}

#[tokio::test]
async fn the_export_never_carries_the_switches() {
    let h = ready2("cal-export").await;
    on(&h, "corp:p1", "corp:p2");
    until_ok("on", || pair(&h, "corp:p1", "corp:p2")["busyBlock"] == true).await;
    realtime(&h, "corp:p1", "corp:p2", true);
    until_ok("rt", || pair(&h, "corp:p1", "corp:p2")["realtime"] == true).await;
    let path = h.dir.join("out").join("export.json");
    h.send(Command::ExportSettings(path.to_string_lossy().into_owned()));
    until_ok("exported", || path.exists()).await;
    let text = std::fs::read_to_string(&path).unwrap().to_lowercase();
    for word in ["calendar", "busyblock", "realtime", "mirror", "target"] {
        assert!(!text.contains(word), "{word} in the export");
    }
}

const FOREIGN: &str = r#"{"format":"whinchat-settings","version":1,
  "gui":{"theme":"dark"},
  "calendar":{"busyBlock":true,"realtime":true},
  "areas":[],
  "accounts":[
    {"ref":"corp:p1","backend":"corp","label":"One",
     "calendarPairs":[{"target":"corp:p2","busyBlock":true,"realtime":true}],
     "busyBlock":true,"realtime":true},
    {"ref":"corp:p2","backend":"corp","label":"Two","calendarPairs":[{"target":"corp:p1","busyBlock":true}]}
  ]}"#;

#[tokio::test]
async fn an_import_cannot_switch_the_mirroring_on() {
    let h = ready2("cal-import").await;
    h.send(Command::PreviewImport(file(&h.dir, "in.json", FOREIGN)));
    until_ok("preview", || {
        serde_json::from_str::<Value>(&h.core.snapshot().backup_json)
            .is_ok_and(|v| v["state"] == "preview")
    })
    .await;
    h.send(Command::ApplyImport);
    until_ok("applied", || {
        serde_json::from_str::<Value>(&h.core.snapshot().backup_json)
            .is_ok_and(|v| v["state"] == "applied")
    })
    .await;
    for (s, t) in [("corp:p1", "corp:p2"), ("corp:p2", "corp:p1")] {
        let p = pair(&h, s, t);
        assert_eq!(
            (&p["busyBlock"], &p["realtime"]),
            (&false.into(), &false.into()),
            "{s}"
        );
    }
    // Nor does one that was on come back from a file when it is off now: a switch
    // the person set stays as it was, an import does not change it.
    on(&h, "corp:p1", "corp:p2");
    until_ok("on", || pair(&h, "corp:p1", "corp:p2")["busyBlock"] == true).await;
    h.send(Command::PreviewImport(file(&h.dir, "in2.json", FOREIGN)));
    until_ok("preview 2", || {
        serde_json::from_str::<Value>(&h.core.snapshot().backup_json)
            .is_ok_and(|v| v["state"] == "preview")
    })
    .await;
    h.send(Command::ApplyImport);
    until_ok("applied 2", || {
        serde_json::from_str::<Value>(&h.core.snapshot().backup_json)
            .is_ok_and(|v| v["state"] == "applied")
    })
    .await;
    assert_eq!(pair(&h, "corp:p1", "corp:p2")["busyBlock"], true);
    assert_eq!(pair(&h, "corp:p1", "corp:p2")["realtime"], false);
    assert_eq!(pair(&h, "corp:p2", "corp:p1")["busyBlock"], false);
}
