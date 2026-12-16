//! Status sync with fake backends: who gets a presence, loops, echoes, limits.

use super::*;
use crate::core::statussync::RATE_MAX;

fn set(account: &str, name: Option<&str>) -> Command {
    Command::SetPresence {
        account: account.into(),
        name: name.map(Into::into),
    }
}

fn presence_calls(f: &Fake) -> Vec<String> {
    f.calls()
        .into_iter()
        .filter(|c| c.starts_with("set_presence"))
        .collect()
}

async fn two(name: &str) -> (Harness, Arc<Fake>, Arc<Fake>) {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start(name, &factory);
    h.ready(&["p1", "p2"]).await;
    let (f1, f2) = (factory.fake("p1"), factory.fake("p2"));
    (h, f1, f2)
}

fn flags(h: &Harness, a: &str, out: bool, inn: bool) {
    h.send(Command::SetSyncOut(a.into(), out));
    h.send(Command::SetSyncIn(a.into(), inn));
}

fn row_presence(h: &Harness, i: usize) -> String {
    h.core.accounts_rows()[i].presence.clone()
}

#[tokio::test]
async fn by_default_nothing_is_sent_to_the_other_account() {
    let (h, f1, f2) = two("sync-default-off").await;
    let rows = h.core.accounts_rows();
    assert!(rows.iter().all(|r| !r.sync_out && !r.sync_in));
    h.send(set("corp:p1", Some("dnd")));
    h.idle().await;
    assert_eq!(presence_calls(&f1), ["set_presence Some(DoNotDisturb)"]);
    assert!(presence_calls(&f2).is_empty());
    // One switch alone does not do it either.
    flags(&h, "corp:p1", true, false);
    h.send(set("corp:p1", Some("away")));
    h.idle().await;
    assert!(presence_calls(&f2).is_empty(), "nobody follows");
    flags(&h, "corp:p1", false, false);
    flags(&h, "corp:p2", false, true);
    h.send(set("corp:p1", Some("busy")));
    h.idle().await;
    assert!(presence_calls(&f2).is_empty(), "nobody shares");
}

#[tokio::test]
async fn a_shared_status_reaches_a_following_account_in_every_mapping() {
    let (h, f1, f2) = two("sync-mapping").await;
    flags(&h, "corp:p1", true, false);
    flags(&h, "corp:p2", false, true);
    for (name, shown, call) in [
        ("available", "available", "Some(Available)"),
        ("busy", "busy", "Some(Busy)"),
        ("dnd", "dnd", "Some(DoNotDisturb)"),
        ("away", "away", "Some(Away)"),
        ("offline", "offline", "Some(Offline)"),
    ] {
        h.send(set("corp:p1", Some(name)));
        h.idle().await;
        assert_eq!(row_presence(&h, 0), shown);
        assert_eq!(row_presence(&h, 1), shown, "{name}");
        assert_eq!(
            presence_calls(&f2).last().unwrap(),
            &format!("set_presence {call}")
        );
    }
    // `auto` hands the status back to the service on the follower too.
    h.send(set("corp:p1", None));
    h.idle().await;
    assert_eq!(presence_calls(&f2).last().unwrap(), "set_presence None");
    assert_eq!(presence_calls(&f1).len(), presence_calls(&f2).len());
    // The follower does not share: its own change stays with it.
    h.send(set("corp:p2", Some("away")));
    h.idle().await;
    assert_eq!(presence_calls(&f1).len(), 6);
    assert_eq!(presence_calls(&f2).len(), 7);
}

#[tokio::test]
async fn a_cycle_does_not_loop_and_both_directions_work() {
    let (h, f1, f2) = two("sync-cycle").await;
    for a in ["corp:p1", "corp:p2"] {
        flags(&h, a, true, true);
    }
    h.send(set("corp:p1", Some("dnd")));
    h.idle().await;
    // A -> B and no B -> A.
    assert_eq!(presence_calls(&f1).len(), 1);
    assert_eq!(presence_calls(&f2).len(), 1);
    assert_eq!(
        (row_presence(&h, 0), row_presence(&h, 1)),
        ("dnd".into(), "dnd".into())
    );
    h.send(set("corp:p2", Some("away")));
    h.idle().await;
    // B -> A, once, and nothing back.
    assert_eq!(
        presence_calls(&f1),
        ["set_presence Some(DoNotDisturb)", "set_presence Some(Away)"]
    );
    assert_eq!(
        presence_calls(&f2),
        ["set_presence Some(DoNotDisturb)", "set_presence Some(Away)"]
    );
    assert_eq!(
        (row_presence(&h, 0), row_presence(&h, 1)),
        ("away".into(), "away".into())
    );
}

#[tokio::test]
async fn three_accounts_in_a_ring_set_each_other_once() {
    let factory = FakeFactory::new(&["p1", "p2", "p3"]);
    let h = start("sync-ring", &factory);
    h.ready(&["p1", "p2", "p3"]).await;
    for a in ["corp:p1", "corp:p2", "corp:p3"] {
        flags(&h, a, true, true);
    }
    h.send(set("corp:p2", Some("busy")));
    h.idle().await;
    for p in ["p1", "p2", "p3"] {
        assert_eq!(
            presence_calls(&factory.fake(p)),
            ["set_presence Some(Busy)"],
            "{p}"
        );
    }
}

#[tokio::test]
async fn an_account_without_the_presence_capability_is_skipped() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        if f.profile == "p2" {
            f.caps.lock().unwrap().presence = false;
        }
    }));
    let h = start("sync-nocap", &factory);
    h.ready(&["p1", "p2"]).await;
    flags(&h, "corp:p1", true, false);
    flags(&h, "corp:p2", false, true);
    h.send(set("corp:p1", Some("away")));
    h.idle().await;
    assert!(presence_calls(&factory.fake("p2")).is_empty());
    assert_eq!(presence_calls(&factory.fake("p1")).len(), 1);
}

#[tokio::test]
async fn a_change_for_all_accounts_is_not_shared_again() {
    let (h, f1, f2) = two("sync-all").await;
    for a in ["corp:p1", "corp:p2"] {
        flags(&h, a, true, true);
    }
    h.send(set("", Some("away")));
    h.idle().await;
    assert_eq!(presence_calls(&f1).len(), 1);
    assert_eq!(presence_calls(&f2).len(), 1);
}

#[tokio::test]
async fn the_services_echo_of_a_presence_the_core_set_is_ignored() {
    let (h, f1, _f2) = two("sync-echo").await;
    h.send(set("corp:p1", Some("dnd")));
    h.idle().await;
    assert_eq!(row_presence(&h, 0), "dnd");
    // The service reports the old value late: the person's choice stays.
    f1.emit(Event::Presence {
        account: AccountId("p1-acct".into()),
        presence: Presence::Available,
    });
    // The next event of the same stream is the barrier: its effect shows
    // that the presence event before it was handled.
    f1.emit(Event::Connection(ConnectionState::Reconnecting));
    until_ok("barrier", || {
        h.core.accounts_rows()[0].state == "reconnecting"
    })
    .await;
    assert_eq!(row_presence(&h, 0), "dnd");
}

#[tokio::test]
async fn sync_writes_are_rate_limited() {
    let (h, f1, f2) = two("sync-rate").await;
    flags(&h, "corp:p1", true, false);
    flags(&h, "corp:p2", false, true);
    for i in 0..RATE_MAX + 5 {
        h.send(set(
            "corp:p1",
            Some(if i % 2 == 0 { "away" } else { "busy" }),
        ));
        h.idle().await;
    }
    assert_eq!(presence_calls(&f1).len(), RATE_MAX + 5);
    assert_eq!(presence_calls(&f2).len(), RATE_MAX);
}

#[tokio::test]
async fn the_switches_are_stored_and_survive_a_restart() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start("sync-store", &factory);
    h.ready(&["p1", "p2"]).await;
    flags(&h, "corp:p1", true, false);
    flags(&h, "corp:p2", false, true);
    let path = h.dir.join("gui-accounts.json");
    until_ok("store", || {
        let v = read_json(&path);
        v["accounts"][0]["syncOut"] == true && v["accounts"][1]["syncIn"] == true
    })
    .await;
    let v = read_json(&path);
    assert_eq!(v["version"], 2);
    assert_eq!(v["accounts"][0]["syncIn"], false);
    let dir = h.dir.clone();
    let factory2 = FakeFactory::new(&["p1", "p2"]);
    let h2 = start_in(dir, &factory2, |_, _| {});
    h2.ready(&["p1", "p2"]).await;
    let rows = h2.core.accounts_rows();
    assert!(rows[0].sync_out && !rows[0].sync_in);
    assert!(!rows[1].sync_out && rows[1].sync_in);
}
