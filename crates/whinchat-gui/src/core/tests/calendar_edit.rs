//! Writing appointments from the calendar view, through the hub with fake backends: off by
//! default, a proposal first, a write only with its token, once, and never over a change
//! somebody else made. No real service is involved.

use serde_json::Value;
use whinchat_protocol::{BusyStatus, CalendarEvent, CalendarId};

use super::*;
use crate::core::calendar::edit::{Draft, EditOp};
use crate::core::calendar::fake::Fake as CalFake;
use crate::core::state::now_ms;
use crate::core::{CalendarCommand, CalendarView};

const H: i64 = 3_600_000;

fn factory() -> Arc<FakeFactory> {
    let f = FakeFactory::new(&["p1", "p2"]);
    *f.setup.lock().unwrap() = Some(Box::new(|fake: &Fake| {
        let mut c = fake.caps.lock().unwrap();
        c.calendar_read = true;
        // p2 can read but not write.
        c.calendar_write = fake.profile == "p1";
    }));
    f
}

async fn ready2(name: &str) -> Harness {
    let f = factory();
    let h = start(name, &f);
    h.ready(&["p1", "p2"]).await;
    h
}

fn cal(h: &Harness, profile: &str) -> Arc<CalFake> {
    h.factory.fake(profile).cal.clone()
}

fn view(h: &Harness) -> CalendarView {
    h.core.calendar_view()
}

fn edit(h: &Harness) -> Value {
    serde_json::from_str(&view(h).edit_json).unwrap_or_default()
}

fn agenda(h: &Harness) -> Value {
    serde_json::from_str(&view(h).agenda_json).unwrap_or_default()
}

fn cmd(h: &Harness, c: CalendarCommand) {
    h.send(Command::Calendar(c));
}

/// A draft `from_h` to `to_h` hours from now.
fn draft(title: &str, from_h: i64, to_h: i64) -> Draft {
    let now = now_ms();
    Draft {
        title: title.into(),
        location: "Room 1".into(),
        start_ms: now + from_h * H,
        end_ms: now + to_h * H,
        all_day: false,
    }
}

fn propose(h: &Harness, op: EditOp, account: &str, event: &str, d: Draft) {
    cmd(
        h,
        CalendarCommand::ProposeEdit {
            op,
            account: account.into(),
            event: event.into(),
            draft: d,
        },
    );
}

fn confirm(h: &Harness, token: &str) {
    cmd(
        h,
        CalendarCommand::ConfirmEdit {
            token: token.into(),
        },
    );
}

fn allow(h: &Harness, account: &str, on: bool) {
    cmd(
        h,
        CalendarCommand::SetEditAllowed {
            account: account.into(),
            on,
        },
    );
}

async fn until_edit(h: &Harness, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    until_ok(what, || done(&edit(h))).await;
    edit(h)
}

async fn until_result(h: &Harness, state: &str) -> Value {
    until_edit(h, "result", |e| e["result"]["state"] == state).await["result"].clone()
}

async fn until_pending(h: &Harness) -> Value {
    until_edit(h, "a proposal", |e| !e["pending"].is_null()).await["pending"].clone()
}

fn show_range(h: &Harness) {
    let now = now_ms();
    cmd(
        h,
        CalendarCommand::SetRange {
            start_ms: now - 24 * H,
            end_ms: now + 7 * 24 * H,
        },
    );
}

async fn until_events(h: &Harness, n: usize) -> Value {
    until_ok("events", || {
        agenda(h)["events"].as_array().is_some_and(|e| e.len() == n)
    })
    .await;
    agenda(h)
}

/// The agenda id of the event `title` of `p1`.
fn event_id(h: &Harness, title: &str) -> String {
    agenda(h)["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["title"] == title)
        .unwrap_or_else(|| panic!("no event {title}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn own(title: &str, from_h: i64, to_h: i64) -> CalendarEvent {
    let d = draft(title, from_h, to_h);
    CalendarEvent {
        title: Some(d.title),
        start_ms: d.start_ms,
        end_ms: d.end_ms,
        busy_status: BusyStatus::Busy,
        ..CalendarEvent::default()
    }
}

#[tokio::test]
async fn editing_is_off_by_default_and_nothing_is_written_without_it() {
    let h = ready2("cal-edit-off").await;
    let e = edit(&h);
    assert_eq!(e["accounts"]["corp:p1"]["allowed"], false);
    assert_eq!(e["accounts"]["corp:p1"]["editable"], false);
    assert!(e["pending"].is_null() && e["result"].is_null());
    propose(&h, EditOp::Create, "corp:p1", "", draft("Planning", 2, 3));
    let r = until_result(&h, "refused").await;
    assert_eq!(r["reason"], "off");
    assert!(edit(&h)["pending"].is_null());
    // A token that was never given out writes nothing either.
    confirm(&h, "");
    confirm(&h, "0123456789abcdef0123456789abcdef");
    h.idle().await;
    assert_eq!(cal(&h, "p1").writes(), 0);
    // Not stored as on anywhere.
    let store = std::fs::read_to_string(h.dir.join("gui-accounts.json")).unwrap_or_default();
    assert!(!store.contains("\"calendarEdit\": true"));
}

#[tokio::test]
async fn a_proposal_names_everything_and_writes_nothing_until_its_token_comes_back() {
    let h = ready2("cal-edit-confirm").await;
    allow(&h, "corp:p1", true);
    until_edit(&h, "allowed", |e| {
        e["accounts"]["corp:p1"]["editable"] == true
    })
    .await;
    propose(&h, EditOp::Create, "corp:p1", "", draft("Planning", 2, 3));
    let p = until_pending(&h).await;
    // What the person is asked about: account, calendar, title and time.
    assert_eq!(p["op"], "create");
    assert_eq!(p["account"], "corp:p1");
    assert!(!p["accountLabel"].as_str().unwrap().is_empty());
    assert_eq!(p["calendar"], "Main");
    assert_eq!(p["event"]["title"], "Planning");
    assert_eq!(p["event"]["location"], "Room 1");
    assert!(p["event"]["endMs"].as_i64() > p["event"]["startMs"].as_i64());
    let token = p["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 32);
    // Asking changed nothing.
    h.idle().await;
    assert_eq!(cal(&h, "p1").writes(), 0);
    // A wrong token: nothing, and the proposal still waits.
    confirm(&h, "not-the-token");
    confirm(&h, &token.to_uppercase());
    h.idle().await;
    assert_eq!(cal(&h, "p1").writes(), 0);
    assert_eq!(edit(&h)["pending"]["token"], token.as_str());
    // The right one writes, once.
    confirm(&h, &token);
    let r = until_result(&h, "done").await;
    assert_eq!(
        (r["op"].as_str(), r["title"].as_str()),
        (Some("create"), Some("Planning"))
    );
    assert_eq!(cal(&h, "p1").counts().1, 1);
    assert!(edit(&h)["pending"].is_null());
    confirm(&h, &token);
    h.idle().await;
    assert_eq!(cal(&h, "p1").counts().1, 1, "a token works once");
    let stored = cal(&h, "p1").all();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].title.as_deref(), Some("Planning"));
    assert!(stored[0].origin_marker.is_none());
    assert_eq!(stored[0].calendar_id, CalendarId("main".into()));
    // The view reads the calendar again by itself.
    show_range(&h);
    until_events(&h, 1).await;
}

#[tokio::test]
async fn a_new_proposal_replaces_the_old_one_and_cancel_drops_it() {
    let h = ready2("cal-edit-cancel").await;
    allow(&h, "corp:p1", true);
    propose(&h, EditOp::Create, "corp:p1", "", draft("First", 2, 3));
    let first = until_pending(&h).await["token"]
        .as_str()
        .unwrap()
        .to_string();
    propose(&h, EditOp::Create, "corp:p1", "", draft("Second", 4, 5));
    let second = until_edit(&h, "replaced", |e| {
        e["pending"]["event"]["title"] == "Second"
    })
    .await["pending"]["token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(first, second);
    confirm(&h, &first);
    h.idle().await;
    assert_eq!(cal(&h, "p1").writes(), 0, "the old token is dead");
    cmd(&h, CalendarCommand::CancelEdit);
    until_edit(&h, "cancelled", |e| e["pending"].is_null()).await;
    confirm(&h, &second);
    h.idle().await;
    assert_eq!(cal(&h, "p1").writes(), 0);
}

#[tokio::test]
async fn the_setting_is_checked_again_at_the_confirmation() {
    let h = ready2("cal-edit-recheck").await;
    allow(&h, "corp:p1", true);
    propose(&h, EditOp::Create, "corp:p1", "", draft("Planning", 2, 3));
    let token = until_pending(&h).await["token"]
        .as_str()
        .unwrap()
        .to_string();
    allow(&h, "corp:p1", false);
    // Switching it off also drops what waits.
    until_edit(&h, "dropped", |e| e["pending"].is_null()).await;
    confirm(&h, &token);
    h.idle().await;
    assert_eq!(cal(&h, "p1").writes(), 0);
    // The setting is the person's, per account.
    assert_eq!(edit(&h)["accounts"]["corp:p2"]["allowed"], false);
}

#[tokio::test]
async fn an_account_that_cannot_write_cannot_be_edited_even_when_allowed() {
    let h = ready2("cal-edit-nowrite").await;
    allow(&h, "corp:p2", true);
    until_edit(&h, "allowed", |e| {
        e["accounts"]["corp:p2"]["allowed"] == true
    })
    .await;
    let a = &edit(&h)["accounts"]["corp:p2"];
    assert_eq!(
        (&a["canWrite"], &a["editable"]),
        (&false.into(), &false.into())
    );
    assert_eq!(a["scope"], "Calendars.ReadWrite");
    propose(&h, EditOp::Create, "corp:p2", "", draft("Nope", 2, 3));
    let r = until_result(&h, "refused").await;
    assert_eq!(r["reason"], "no-write");
    assert_eq!(cal(&h, "p2").writes(), 0);
}

#[tokio::test]
async fn bad_drafts_are_refused_before_anything_is_proposed() {
    let h = ready2("cal-edit-draft").await;
    allow(&h, "corp:p1", true);
    let long = "x".repeat(201);
    let cases: Vec<(Draft, &str)> = vec![
        (draft("", 2, 3), "title"),
        (draft("   ", 2, 3), "title"),
        (draft("a\r\nEND:VEVENT", 2, 3), "title"),
        (draft(&long, 2, 3), "too-long"),
        (draft("Ends before", 3, 2), "time"),
        (draft("Zero", 2, 2), "time"),
        (
            Draft {
                location: "a\nb".into(),
                ..draft("Place", 2, 3)
            },
            "place",
        ),
        (
            Draft {
                all_day: true,
                ..draft("Not midnight", 2, 30)
            },
            "time",
        ),
        (
            Draft {
                start_ms: -5,
                ..draft("Past", 2, 3)
            },
            "time",
        ),
    ];
    for (d, reason) in cases {
        propose(&h, EditOp::Create, "corp:p1", "", d);
        until_edit(&h, reason, |e| e["result"]["reason"] == reason).await;
        cmd(&h, CalendarCommand::DismissEditResult);
        until_edit(&h, "dismissed", |e| e["result"].is_null()).await;
        assert!(edit(&h)["pending"].is_null());
    }
    assert_eq!(cal(&h, "p1").writes(), 0);
}

#[tokio::test]
async fn a_change_and_a_delete_carry_the_version_and_need_the_token() {
    let h = ready2("cal-edit-change").await;
    allow(&h, "corp:p1", true);
    let id = cal(&h, "p1").add_event(own("Review", 2, 3));
    show_range(&h);
    until_events(&h, 1).await;
    let key = event_id(&h, "Review");
    propose(
        &h,
        EditOp::Update,
        "corp:p1",
        &key,
        draft("Review (moved)", 5, 6),
    );
    let p = until_pending(&h).await;
    assert_eq!(p["op"], "update");
    assert_eq!(p["before"]["title"], "Review");
    assert_eq!(p["event"]["title"], "Review (moved)");
    h.idle().await;
    assert_eq!(
        cal(&h, "p1").get(&id).unwrap().title.as_deref(),
        Some("Review")
    );
    confirm(&h, p["token"].as_str().unwrap());
    until_result(&h, "done").await;
    assert_eq!(
        cal(&h, "p1").get(&id).unwrap().title.as_deref(),
        Some("Review (moved)")
    );
    assert_eq!(cal(&h, "p1").counts().2, 1);
    // Delete.
    until_events(&h, 1).await;
    let key = event_id(&h, "Review (moved)");
    propose(&h, EditOp::Delete, "corp:p1", &key, Draft::default());
    let p = until_edit(&h, "delete proposal", |e| e["pending"]["op"] == "delete").await["pending"]
        .clone();
    assert_eq!(p["event"]["title"], "Review (moved)");
    assert!(cal(&h, "p1").get(&id).is_some());
    confirm(&h, p["token"].as_str().unwrap());
    until_edit(&h, "deleted", |e| {
        e["result"]["op"] == "delete" && e["result"]["state"] == "done"
    })
    .await;
    assert!(cal(&h, "p1").get(&id).is_none());
}

#[tokio::test]
async fn a_change_made_meanwhile_is_a_conflict_and_is_never_overwritten() {
    let h = ready2("cal-edit-conflict").await;
    allow(&h, "corp:p1", true);
    let id = cal(&h, "p1").add_event(own("Review", 2, 3));
    show_range(&h);
    until_events(&h, 1).await;
    let key = event_id(&h, "Review");
    propose(&h, EditOp::Update, "corp:p1", &key, draft("My title", 2, 3));
    let token = until_pending(&h).await["token"]
        .as_str()
        .unwrap()
        .to_string();
    // Somebody else changes it on the service before the person confirms.
    cal(&h, "p1").edit(&id, |e| e.title = Some("Their title".into()));
    confirm(&h, &token);
    let r = until_result(&h, "conflict").await;
    assert_eq!(r["op"], "update");
    assert_eq!(
        cal(&h, "p1").get(&id).unwrap().title.as_deref(),
        Some("Their title")
    );
    assert_eq!(cal(&h, "p1").counts().2, 0);
    // The view now shows what the service holds.
    until_ok("read again", || {
        agenda(&h)["events"][0]["title"] == "Their title"
    })
    .await;
    // The same for a delete.
    let key = event_id(&h, "Their title");
    propose(&h, EditOp::Delete, "corp:p1", &key, Draft::default());
    let token = until_edit(&h, "delete proposal", |e| e["pending"]["op"] == "delete").await["pending"]
        ["token"]
        .as_str()
        .unwrap()
        .to_string();
    cal(&h, "p1").edit(&id, |e| e.title = Some("Changed again".into()));
    confirm(&h, &token);
    until_edit(&h, "conflict", |e| {
        e["result"]["state"] == "conflict" && e["result"]["op"] == "delete"
    })
    .await;
    assert!(cal(&h, "p1").get(&id).is_some());
    assert_eq!(cal(&h, "p1").counts().3, 0);
}

#[tokio::test]
async fn appointments_that_are_not_the_persons_to_change_are_refused() {
    let h = ready2("cal-edit-refuse").await;
    allow(&h, "corp:p1", true);
    // A busy block that mirrors another calendar, one whose title the service hides,
    // and a member of a series.
    cal(&h, "p1").add_event(CalendarEvent {
        origin_marker: Some("wcb1.aa.bb".into()),
        ..own("Busy", 2, 3)
    });
    cal(&h, "p1").add_event(CalendarEvent {
        title: None,
        ..own("hidden", 4, 5)
    });
    cal(&h, "p1").add_event(own("Mine", 6, 7));
    show_range(&h);
    let a = until_events(&h, 3).await;
    let find = |f: &dyn Fn(&Value) -> bool| {
        a["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| f(e))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let mirrored = find(&|e| e["mirrored"] == true);
    let hidden = find(&|e| e["title"] == "" && e["mirrored"] == false);
    for (id, reason) in [
        (mirrored, "mirrored"),
        (hidden, "hidden"),
        ("corp:p1\u{1f}e1#99".to_string(), "unknown"),
        ("corp:p1\u{1f}nothing".to_string(), "unknown"),
    ] {
        for op in [EditOp::Update, EditOp::Delete] {
            propose(&h, op, "corp:p1", &id, draft("Changed", 2, 3));
            until_edit(&h, reason, |e| e["result"]["reason"] == reason).await;
            cmd(&h, CalendarCommand::DismissEditResult);
            until_edit(&h, "dismissed", |e| e["result"].is_null()).await;
            assert!(edit(&h)["pending"].is_null(), "{reason}");
        }
    }
    assert_eq!(cal(&h, "p1").writes(), 0);
    // The event of the other account is not reachable through this one.
    let mine = find(&|e| e["title"] == "Mine");
    propose(&h, EditOp::Delete, "corp:p2", &mine, Draft::default());
    h.idle().await;
    assert_eq!(cal(&h, "p1").writes(), 0);
}

#[tokio::test]
async fn the_busy_blocker_leaves_the_persons_own_appointments_alone() {
    use crate::core::calendar::sync::{Caps, Engine, KillSwitch, Mode, PairRun, Pause, Trigger};
    use crate::core::store::CalendarPair;
    struct NoPause;
    impl Pause for NoPause {
        fn pause(&self, _: std::time::Duration) -> whinchat_protocol::BoxFuture<'_, ()> {
            Box::pin(async {})
        }
    }
    let h = ready2("cal-edit-blocker").await;
    // The person creates an appointment in p1 through the confirmed flow ...
    allow(&h, "corp:p1", true);
    propose(&h, EditOp::Create, "corp:p1", "", draft("Mine", 2, 3));
    let token = until_pending(&h).await["token"]
        .as_str()
        .unwrap()
        .to_string();
    confirm(&h, &token);
    until_result(&h, "done").await;
    let mine = cal(&h, "p1").all()[0].clone();
    // ... and the blocker mirrors an event of p2 into p1: it adds its block and nothing else.
    let (src, dst) = (cal(&h, "p2"), cal(&h, "p1"));
    src.add_event(own("Theirs", 5, 6));
    let pair = CalendarPair {
        busy_block: true,
        ..CalendarPair::new("corp:p1")
    };
    let window = whinchat_protocol::TimeRange {
        start_ms: now_ms() - 24 * H,
        end_ms: now_ms() + 7 * 24 * H,
    };
    let run = PairRun::new("corp:p2", &pair, Trigger::Manual, Mode::Apply, window);
    let mut engine = Engine::new(Caps::default(), KillSwitch::default(), Arc::new(NoPause));
    let report = engine.run_pair(&*src, &*dst, &run, now_ms()).await;
    assert_eq!(report.created, 1);
    assert_eq!(
        dst.counts().2 + dst.counts().3,
        0,
        "nothing changed or deleted"
    );
    assert_eq!(dst.get(&mine.id), Some(mine));
    assert_eq!(dst.all().len(), 2);
    // A run with an empty source deletes only blocks, never the person's own appointment.
    src.remove(&src.all()[0].id);
    let report = engine.run_pair(&*src, &*dst, &run, now_ms() + 1).await;
    assert_eq!(report.deleted, 1);
    assert_eq!(dst.own().len(), 1);
    assert_eq!(dst.own()[0].title.as_deref(), Some("Mine"));
}

#[tokio::test]
async fn the_setting_is_stored_but_never_exported_and_an_import_cannot_set_it() {
    let h = ready2("cal-edit-export").await;
    allow(&h, "corp:p1", true);
    until_edit(&h, "allowed", |e| {
        e["accounts"]["corp:p1"]["allowed"] == true
    })
    .await;
    until_ok("stored", || {
        std::fs::read_to_string(h.dir.join("gui-accounts.json"))
            .is_ok_and(|t| t.contains("\"calendarEdit\": true"))
    })
    .await;
    let path = h.dir.join("out").join("export.json");
    h.send(Command::ExportSettings(path.to_string_lossy().into_owned()));
    // The view says "exported" only after the file is there: waiting for the file alone lets that
    // late "exported" overwrite the "preview" below.
    until_ok("exported", || {
        serde_json::from_str::<serde_json::Value>(&h.core.snapshot().backup_json)
            .is_ok_and(|v| v["state"] == "exported")
    })
    .await;
    let text = std::fs::read_to_string(&path).unwrap().to_lowercase();
    for word in ["calendar", "edit", "allowed"] {
        assert!(!text.contains(word), "{word} in the export");
    }
    // A file that claims the setting does not switch it on for an account that has it off.
    let foreign = r#"{"format":"whinchat-settings","version":1,"gui":{},"areas":[],
      "accounts":[{"ref":"corp:p2","backend":"corp","label":"Two","calendarEdit":true,"allowEditing":true}]}"#;
    let file = h.dir.join("in.json");
    std::fs::write(&file, foreign).unwrap();
    h.send(Command::PreviewImport(file.to_string_lossy().into_owned()));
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
    assert_eq!(edit(&h)["accounts"]["corp:p2"]["allowed"], false);
}
