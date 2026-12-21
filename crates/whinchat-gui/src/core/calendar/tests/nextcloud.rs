//! The mirroring engine between two real accounts of the local Nextcloud test
//! instance (`scripts/talk-instance.sh`; run with `sh scripts/talk-integration.sh`).
//! Ignored by default; without the instance's env file they skip. Alice's events
//! become "Busy" blocks in bob's calendar and are removed again at the end. The
//! instance is on 127.0.0.1 and trusts only its generated CA; the events are
//! synthetic and sit in 2033.

use std::collections::HashMap;
use std::sync::Arc;

use whinchat_backend_selfhosted::test_support::backend;
use whinchat_protocol::{AccountId, Backend, CalendarEvent, SecurityPolicy, TimeRange};

use crate::core::calendar::access::{BackendAccess, CalendarAccess};
use crate::core::calendar::sync::{Caps, Engine, KillSwitch, Mode, PairRun, Pause, Trigger};
use crate::core::store::CalendarPair;

struct NoPause;

impl Pause for NoPause {
    fn pause(&self, _d: std::time::Duration) -> whinchat_protocol::BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// Alice's and bob's calendars on the instance, or `None` (skip) without its env file.
fn accounts(tag: &str) -> Option<(BackendAccess, BackendAccess)> {
    let path = std::env::var_os("WHINCHAT_TALK_ENV").map_or_else(
        || {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/talk-instance/talk.env")
        },
        Into::into,
    );
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("skipped: no Talk test instance env file");
        return None;
    };
    let vars: HashMap<&str, &str> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .collect();
    let ca = std::fs::read(vars.get("WHINCHAT_TALK_CA")?).ok()?;
    let url = *vars.get("WHINCHAT_TALK_URL")?;
    let login = |who: &str| -> Option<BackendAccess> {
        let k = who.to_uppercase();
        let user = *vars.get(format!("WHINCHAT_TALK_{k}_USER").as_str())?;
        let pw = *vars.get(format!("WHINCHAT_TALK_{k}_APP_PASSWORD").as_str())?;
        let b = backend(
            &format!("mirror-{tag}-{who}"),
            url,
            SecurityPolicy::default(),
            Some(&ca),
            Some((user, pw)),
        )
        .ok()?;
        Some(BackendAccess::new(
            Arc::new(b) as Arc<dyn Backend>,
            AccountId(user.to_string()),
        ))
    };
    Some((login("alice")?, login("bob")?))
}

/// 2033-03-01 00:00 UTC plus `hours` (a year the other calendar tests do not use).
fn t(hours: i64) -> i64 {
    1_993_248_000_000 + hours * 3_600_000
}

fn window() -> TimeRange {
    TimeRange {
        start_ms: t(-24),
        end_ms: t(24 * 30),
    }
}

fn run(mode: Mode) -> PairRun {
    let pair = CalendarPair {
        busy_block: true,
        realtime: true,
        ..CalendarPair::new("bob")
    };
    PairRun::new("alice", &pair, Trigger::Realtime, mode, window())
}

fn unique(what: &str) -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    format!("{what} {}-{}", std::process::id(), n.as_nanos())
}

async fn blocks(b: &BackendAccess) -> Vec<CalendarEvent> {
    b.list_events(window())
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.origin_marker.is_some())
        .collect()
}

#[tokio::test]
#[ignore = "needs the Talk test instance"]
async fn alices_events_become_busy_blocks_in_bobs_calendar_and_follow_her_changes() {
    let Some((alice, bob)) = accounts("flow") else {
        return;
    };
    assert!(alice.can_write() && bob.can_write());
    let title = unique("Private meeting");
    let mut mine = CalendarEvent {
        title: Some(title.clone()),
        start_ms: t(10),
        end_ms: t(11),
        location: Some("Demo Room".into()),
        busy_status: whinchat_protocol::BusyStatus::Busy,
        ..CalendarEvent::default()
    };
    let cals = alice.list_calendars().await.unwrap();
    mine.calendar_id = cals.iter().find(|c| c.writable).unwrap().id.clone();
    let made = alice.create_event(&mine).await.unwrap();
    let mut engine = Engine::new(Caps::default(), KillSwitch::default(), Arc::new(NoPause));

    // Dry run: reports, writes nothing.
    let r = engine
        .run_pair(&alice, &bob, &run(Mode::DryRun), t(0))
        .await;
    assert!(r.writes() == 0 && !r.planned.is_empty(), "{r:?}");
    assert!(blocks(&bob).await.is_empty());

    // Create: one block, no details of the source.
    let r = engine.run_pair(&alice, &bob, &run(Mode::Apply), t(0)).await;
    assert!(r.is_clean() && r.created == 1, "{r:?}");
    let got = blocks(&bob).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].title.as_deref(), Some("Busy"));
    assert_eq!((got[0].start_ms, got[0].end_ms), (t(10), t(11)));
    assert!(got[0].location.is_none() && got[0].organizer.is_none());
    assert!(!format!("{:?}", got[0]).contains("Private meeting"));

    // A second run changes nothing; bob's block is never mirrored back to alice.
    let r = engine.run_pair(&alice, &bob, &run(Mode::Apply), t(0)).await;
    assert!(r.is_clean() && r.writes() == 0, "{r:?}");
    let back = PairRun::new(
        "bob",
        &CalendarPair {
            busy_block: true,
            realtime: true,
            ..CalendarPair::new("alice")
        },
        Trigger::Realtime,
        Mode::Apply,
        window(),
    );
    let r = engine.run_pair(&bob, &alice, &back, t(0)).await;
    assert!(r.is_clean() && r.writes() == 0, "{r:?}");
    assert!(blocks(&alice).await.is_empty());

    // Move: the block follows.
    let mut moved = alice
        .list_events(window())
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.id == made.id)
        .unwrap();
    moved.start_ms = t(30);
    moved.end_ms = t(32);
    let moved = alice.update_event(&moved).await.unwrap();
    let r = engine.run_pair(&alice, &bob, &run(Mode::Apply), t(0)).await;
    assert!(r.is_clean() && r.updated == 1 && r.created == 0, "{r:?}");
    let got = blocks(&bob).await;
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].start_ms, got[0].end_ms), (t(30), t(32)));

    // Bob's own events are never touched.
    let own = CalendarEvent {
        calendar_id: got[0].calendar_id.clone(),
        title: Some(unique("Bob's lunch")),
        start_ms: t(50),
        end_ms: t(51),
        ..CalendarEvent::default()
    };
    let own = bob.create_event(&own).await.unwrap();

    // Delete: the block goes, bob's event stays.
    alice
        .delete_event(&moved.calendar_id, &made.id, moved.etag.as_deref())
        .await
        .unwrap();
    let r = engine.run_pair(&alice, &bob, &run(Mode::Apply), t(0)).await;
    assert!(r.is_clean() && r.deleted == 1, "{r:?}");
    assert!(blocks(&bob).await.is_empty());
    let still = bob.list_events(window()).await.unwrap();
    assert!(still.iter().any(|e| e.id == own.id));
    bob.delete_event(&own.calendar_id, &own.id, own.etag.as_deref())
        .await
        .unwrap();
}
