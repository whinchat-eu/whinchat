//! Scheduled messages through the hub: the due send, the grace window, missed times, a send
//! that may or may not have arrived, restarts, the clock, files and the wipe. Fake backends,
//! an injected clock and a key store in memory; every file goes to a temporary folder.

use serde_json::Value;

use super::*;
use crate::core::cache::{KeyStore, MemoryKeyStore};
use crate::core::decode::Passthrough;
use crate::core::notify::{Clock, NotificationSink, RecordingSink};
use crate::core::sched::{FileRef, Item, Phase};
use crate::core::schedvault::Scheduled;
use crate::core::{MissedChoice, SchedCommand};
use std::sync::atomic::AtomicI64;

const ACCT: &str = "corp:p1";
/// Monday 2024-01-01 12:00 UTC.
const T0: i64 = 1_704_110_400_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;
/// 2024-03-31 01:00 UTC: Central European time moves from +1 h to +2 h.
const SPRING: i64 = 1_711_846_800_000;

/// A clock the test sets, with a zone that has one summer time switch.
struct TestClock {
    now: AtomicI64,
    switch: AtomicI64,
}

impl TestClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            now: AtomicI64::new(T0),
            switch: AtomicI64::new(i64::MAX),
        })
    }
    fn advance(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }
    fn set(&self, ms: i64) {
        self.now.store(ms, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
    fn utc_offset_secs(&self) -> i32 {
        self.utc_offset_at(self.now_ms())
    }
    fn utc_offset_at(&self, ms: i64) -> i32 {
        if ms >= self.switch.load(Ordering::SeqCst) {
            7200
        } else {
            3600
        }
    }
}

struct Rig {
    h: Harness,
    fake: Arc<Fake>,
    sink: Arc<RecordingSink>,
    clock: Arc<TestClock>,
    keys: Arc<MemoryKeyStore>,
}

fn caps() -> Capabilities {
    Capabilities {
        replies: true,
        mentions: true,
        max_attachment_bytes: 8 * 1024 * 1024,
        ..all_caps()
    }
}

fn factory() -> Arc<FakeFactory> {
    let f = FakeFactory::new(&["p1"]);
    *f.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        *f.caps.lock().unwrap() = caps();
    }));
    f
}

fn prepare(
    keys: Option<&Arc<MemoryKeyStore>>,
    clock: &Arc<TestClock>,
    sink: &Arc<RecordingSink>,
) -> impl FnOnce(&mut CoreConfig, &std::path::Path) + use<> {
    let (keys, clock, sink) = (keys.cloned(), clock.clone(), sink.clone());
    move |cfg, dir| {
        let staging = dir.join("staging");
        cfg.staging = Some(Arc::new(move |_, _| Some(staging.clone())));
        cfg.decoder = Some(Arc::new(Passthrough));
        cfg.paths.drafts = Some(dir.join("drafts.bin"));
        if let Some(k) = keys {
            cfg.key_store = Some(k as Arc<dyn KeyStore>);
        }
        cfg.clock = Some(clock as Arc<dyn Clock>);
        cfg.notify_sink = Some(sink as Arc<dyn NotificationSink>);
    }
}

async fn rig(name: &str) -> Rig {
    let keys = Arc::new(MemoryKeyStore::default());
    let clock = TestClock::new();
    let sink = Arc::new(RecordingSink::default());
    let f = factory();
    let h = start_with(name, &f, prepare(Some(&keys), &clock, &sink));
    h.ready(&["p1"]).await;
    let fake = h.factory.fake("p1");
    Rig {
        h,
        fake,
        sink,
        clock,
        keys,
    }
}

/// Starts again on the files of an earlier run.
async fn again(r: &Rig, clock: &Arc<TestClock>) -> Rig {
    r.h.core.shutdown();
    let dir = r.h.dir.clone();
    let sink = Arc::new(RecordingSink::default());
    let f = factory();
    let h = start_in(dir, &f, prepare(Some(&r.keys), clock, &sink));
    h.ready(&["p1"]).await;
    let fake = h.factory.fake("p1");
    Rig {
        h,
        fake,
        sink,
        clock: clock.clone(),
        keys: r.keys.clone(),
    }
}

fn add_full(token: &str, text: &str, due: i64, files: Vec<String>, reply: &str) -> SchedCommand {
    SchedCommand::Add {
        token: token.into(),
        account: ACCT.into(),
        conversation: "c1".into(),
        text: text.into(),
        picked_json: "[]".into(),
        reply_to: reply.into(),
        files,
        due_ms: due,
    }
}

fn add_cmd(token: &str, text: &str, due: i64) -> SchedCommand {
    add_full(token, text, due, Vec::new(), "")
}

fn add_with(token: &str, text: &str, due: i64, files: Vec<String>) -> SchedCommand {
    add_full(token, text, due, files, "")
}

impl Rig {
    fn sched(&self, c: SchedCommand) {
        self.h.send(Command::Sched(c));
    }

    fn items(&self) -> Vec<Value> {
        serde_json::from_str(&self.h.core.sched_view().items_json).unwrap()
    }

    fn missed(&self) -> Vec<Value> {
        serde_json::from_str(&self.h.core.sched_view().missed_json).unwrap()
    }

    /// Adds and waits for the answer; returns the id.
    async fn add(&self, text: &str, due: i64) -> String {
        self.add_cmd(add_cmd("t", text, due)).await
    }

    async fn add_cmd(&self, c: SchedCommand) -> String {
        self.sched(SchedCommand::ClearResult);
        self.sched(c);
        until_ok("result", || {
            !self.h.core.sched_view().result_json.is_empty()
        })
        .await;
        let v: Value = serde_json::from_str(&self.h.core.sched_view().result_json).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        v["id"].as_str().unwrap().to_string()
    }

    async fn add_fails(&self, c: SchedCommand) -> String {
        self.sched(SchedCommand::ClearResult);
        self.sched(c);
        until_ok("result", || {
            !self.h.core.sched_view().result_json.is_empty()
        })
        .await;
        let v: Value = serde_json::from_str(&self.h.core.sched_view().result_json).unwrap();
        assert_eq!(v["ok"], false, "{v}");
        v["error"].as_str().unwrap().to_string()
    }

    fn phase(&self, id: &str) -> String {
        self.items()
            .iter()
            .find(|i| i["id"] == id)
            .map_or_else(String::new, |i| i["phase"].as_str().unwrap().to_string())
    }

    fn sent(&self) -> Vec<String> {
        self.fake
            .calls()
            .into_iter()
            .filter(|c| c.starts_with("send_with"))
            .collect()
    }

    async fn tick(&self) {
        self.h.core.sched_tick().await;
    }

    /// Waits until the item is gone from the list (sent).
    async fn gone(&self, id: &str) {
        until_ok("item gone", || self.phase(id).is_empty()).await;
    }
}

fn write(dir: &std::path::Path, name: &str, size: usize) -> String {
    let p = dir.join(name);
    std::fs::write(&p, vec![9u8; size]).unwrap();
    p.to_string_lossy().into_owned()
}

#[tokio::test]
async fn a_message_goes_out_at_its_time_through_the_normal_send_path() {
    let r = rig("sched-due").await;
    let id = r
        .add_cmd(add_full(
            "t",
            "see you soon",
            T0 + 10 * MIN,
            Vec::new(),
            "m1",
        ))
        .await;
    assert_eq!(r.phase(&id), "waiting");
    r.tick().await;
    r.clock.advance(9 * MIN);
    r.tick().await;
    r.h.idle().await;
    assert!(r.sent().is_empty(), "not before the time");
    r.clock.advance(MIN);
    r.tick().await;
    r.gone(&id).await;
    assert_eq!(r.sent(), ["send_with c1 reply=m1 mentions= see you soon"]);
    // The person is told it went; the text of the message is not in the notice.
    until_ok("notice", || !r.sink.sent().is_empty()).await;
    let n = &r.sink.sent()[0];
    assert!(!n.body.contains("see you soon") && !n.title.contains("see you soon"));
    assert!(n.body.contains("Demo Bravo"), "{n:?}");
    // Nothing is sent twice.
    r.clock.advance(MIN);
    r.tick().await;
    r.h.idle().await;
    assert_eq!(r.sent().len(), 1);
}

#[tokio::test]
async fn items_due_together_go_out_in_a_fixed_order() {
    let r = rig("sched-order").await;
    // Written in this order, all due at the same moment.
    let mut ids = Vec::new();
    for t in ["one", "two", "three", "four"] {
        ids.push(r.add(t, T0 + 10 * MIN).await);
        r.clock.advance(1);
    }
    // An earlier time comes first even when it was written last.
    ids.push(r.add("zero", T0 + 9 * MIN).await);
    r.clock.advance(10 * MIN);
    r.tick().await;
    for id in &ids {
        r.gone(id).await;
    }
    let texts: Vec<String> = r
        .sent()
        .iter()
        .map(|c| c.rsplit(' ').next().unwrap().to_string())
        .collect();
    assert_eq!(texts, ["zero", "one", "two", "three", "four"]);
}

#[tokio::test]
async fn the_notice_hides_the_conversation_and_dnd_silences_it() {
    let r = rig("sched-notice").await;
    r.h.send(Command::SetNotificationHideContent(true));
    let id = r.add("one", T0 + MIN).await;
    r.clock.advance(MIN);
    r.tick().await;
    r.gone(&id).await;
    until_ok("notice", || r.sink.sent().len() == 1).await;
    let n = &r.sink.sent()[0];
    assert!(!n.body.contains("Demo Bravo") && !n.title.contains("Demo Bravo"));
    // Do not disturb: sent, but quiet.
    r.h.send(Command::SetPresence {
        account: ACCT.into(),
        name: Some("dnd".into()),
    });
    until_ok("dnd", || r.h.core.accounts_rows()[0].presence == "dnd").await;
    let id = r.add("two", T0 + 2 * MIN).await;
    r.clock.advance(MIN);
    r.tick().await;
    r.gone(&id).await;
    r.h.idle().await;
    assert_eq!(r.sent().len(), 2);
    assert_eq!(r.sink.sent().len(), 1, "no notice during do not disturb");
}

#[tokio::test]
async fn items_are_sealed_on_disk_and_survive_a_restart() {
    let r = rig("sched-restart").await;
    let id = r.add("a secret plan for later", T0 + HOUR).await;
    until_ok("file", || r.h.dir.join("scheduled.bin").exists()).await;
    let raw = std::fs::read(r.h.dir.join("scheduled.bin")).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("secret"));
    assert_eq!(r.h.core.sched_view().status, "stored");
    let clock = TestClock::new();
    clock.set(T0 + 30 * MIN);
    let r2 = again(&r, &clock).await;
    assert_eq!(r2.phase(&id), "waiting");
    assert_eq!(r2.items()[0]["text"], "a secret plan for later");
    assert_eq!(r2.items()[0]["title"], "Demo Bravo");
    clock.set(T0 + HOUR);
    r2.tick().await;
    r2.gone(&id).await;
    assert_eq!(r2.sent().len(), 1);
}

#[tokio::test]
async fn a_missed_time_asks_and_sends_nothing_until_the_person_decides() {
    let r = rig("sched-missed").await;
    let (a, b, c) = (
        r.add("first", T0 + 10 * MIN).await,
        r.add("second", T0 + 10 * MIN).await,
        r.add("third", T0 + 10 * MIN).await,
    );
    // The app was closed; it is open again two hours after the time.
    let clock = TestClock::new();
    clock.set(T0 + 2 * HOUR);
    let r = again(&r, &clock).await;
    for _ in 0..3 {
        r.tick().await;
    }
    r.h.idle().await;
    assert!(r.sent().is_empty(), "never silently");
    assert_eq!(r.missed().len(), 3);
    assert_eq!(r.phase(&a), "missed");
    // One notice for all of them, and only once.
    until_ok("notice", || !r.sink.sent().is_empty()).await;
    r.tick().await;
    assert_eq!(r.sink.sent().len(), 1);
    r.sched(SchedCommand::Resolve {
        id: a.clone(),
        choice: MissedChoice::SendNow,
    });
    r.sched(SchedCommand::Resolve {
        id: b.clone(),
        choice: MissedChoice::Reschedule(T0 + 3 * HOUR),
    });
    r.sched(SchedCommand::Resolve {
        id: c.clone(),
        choice: MissedChoice::Discard,
    });
    r.gone(&a).await;
    r.gone(&c).await;
    assert_eq!(r.sent(), ["send_with c1 reply=- mentions= first"]);
    assert_eq!(r.phase(&b), "waiting");
    assert!(r.missed().is_empty());
    clock.set(T0 + 3 * HOUR);
    r.tick().await;
    r.gone(&b).await;
    assert_eq!(r.sent().len(), 2);
}

#[tokio::test]
async fn within_the_grace_window_an_offline_account_waits_and_sends_when_it_is_back() {
    let r = rig("sched-offline").await;
    let id = r.add("hello", T0 + MIN).await;
    r.fake
        .emit(Event::Connection(ConnectionState::Reconnecting));
    until_ok("offline", || {
        r.h.core.accounts_rows()[0].state != "connected"
    })
    .await;
    r.clock.advance(3 * MIN);
    r.tick().await;
    r.h.idle().await;
    assert!(r.sent().is_empty());
    until_ok("due", || r.phase(&id) == "due").await;
    r.fake.emit(Event::Connection(ConnectionState::Connected));
    until_ok("online", || {
        r.h.core.accounts_rows()[0].state == "connected"
    })
    .await;
    r.tick().await;
    r.gone(&id).await;
    assert_eq!(r.sent().len(), 1);
    // Offline for longer than the window: the person decides.
    let id = r.add("late", r.clock.now_ms() + MIN).await;
    r.fake
        .emit(Event::Connection(ConnectionState::Reconnecting));
    until_ok("offline", || {
        r.h.core.accounts_rows()[0].state != "connected"
    })
    .await;
    r.clock.advance(10 * MIN);
    r.tick().await;
    assert_eq!(r.phase(&id), "missed");
    assert_eq!(r.sent().len(), 1);
}

#[tokio::test]
async fn a_failed_try_is_repeated_later_and_a_refusal_is_not() {
    let r = rig("sched-retry").await;
    let id = r.add("retry me", T0 + MIN).await;
    // A pause the service asked for: tried again by itself.
    *r.fake.action_error.lock().unwrap() = Some(ErrorKind::RateLimited);
    r.clock.advance(MIN);
    r.tick().await;
    until_ok("tried", || r.sent().len() == 1).await;
    until_ok("waiting again", || {
        let i = r.items();
        i.len() == 1 && i[0]["phase"] == "due" && i[0]["reason"] == "rate-limited"
    })
    .await;
    // Not again before the pause is over.
    r.tick().await;
    r.h.idle().await;
    assert_eq!(r.sent().len(), 1);
    *r.fake.action_error.lock().unwrap() = None;
    r.clock.advance(20_000);
    r.tick().await;
    r.gone(&id).await;
    assert_eq!(r.sent().len(), 2);
    // A timeout may have come after the service took the message: never repeated by itself.
    let id = r.add("maybe sent", r.clock.now_ms() + MIN).await;
    *r.fake.action_error.lock().unwrap() = Some(ErrorKind::Network);
    r.clock.advance(MIN);
    r.tick().await;
    until_ok("uncertain", || r.phase(&id) == "uncertain").await;
    *r.fake.action_error.lock().unwrap() = None;
    r.clock.advance(MIN);
    r.tick().await;
    r.h.idle().await;
    assert_eq!(r.sent().len(), 3);
    // The send may still hold the item for a moment after its phase changed (a cancel is
    // ignored then): ask again until it is gone.
    until_ok("removed", || {
        r.h.send(Command::Sched(SchedCommand::Cancel { id: id.clone() }));
        r.items().is_empty()
    })
    .await;
    // A refusal ends in `failed`, with a notice, and is not repeated.
    let id = r.add("refused", r.clock.now_ms() + MIN).await;
    *r.fake.action_error.lock().unwrap() = Some(ErrorKind::PermissionDenied);
    r.clock.advance(MIN);
    r.tick().await;
    until_ok("failed", || r.phase(&id) == "failed").await;
    assert_eq!(r.items()[0]["reason"], "denied");
    r.clock.advance(MIN);
    r.tick().await;
    r.h.idle().await;
    assert_eq!(r.sent().len(), 4);
    until_ok("notices", || r.sink.sent().len() >= 3).await;
}

#[tokio::test]
async fn a_send_that_was_under_way_at_a_crash_is_asked_about_never_repeated() {
    let keys = Arc::new(MemoryKeyStore::default());
    let clock = TestClock::new();
    let sink = Arc::new(RecordingSink::default());
    let f = factory();
    let h = start_with("sched-crash", &f, prepare(Some(&keys), &clock, &sink));
    let dir = h.dir.clone();
    h.core.shutdown();
    drop(h);
    // What a crash in the middle of a send leaves: the item in the state `sending`.
    {
        let store = Scheduled::open(
            Some(dir.to_path_buf()),
            Some(keys.clone() as Arc<dyn KeyStore>),
        );
        let item = |id: &str, progress: u32| Item {
            id: id.into(),
            account: ACCT.into(),
            conversation: "c1".into(),
            title: "Demo Bravo".into(),
            text: "maybe sent".into(),
            due_ms: T0 - MIN,
            created_ms: T0 - HOUR,
            phase: Phase::Sending,
            progress,
            ..Item::default()
        };
        store.insert(item(&"a".repeat(32), 0)).unwrap();
        store.insert(item(&"b".repeat(32), 1)).unwrap();
        assert!(store.flush());
    }
    let sink = Arc::new(RecordingSink::default());
    let h = start_in(dir, &factory(), prepare(Some(&keys), &clock, &sink));
    h.ready(&["p1"]).await;
    let r = Rig {
        fake: h.factory.fake("p1"),
        h,
        sink,
        clock: clock.clone(),
        keys,
    };
    for _ in 0..3 {
        r.tick().await;
    }
    r.h.idle().await;
    assert!(r.sent().is_empty(), "no second send");
    // The one whose every part is out is not asked about: nothing is left to send.
    until_ok("settled", || r.items().len() == 1).await;
    let a = "a".repeat(32);
    assert_eq!(r.phase(&a), "uncertain");
    assert_eq!(r.missed().len(), 1);
    r.sched(SchedCommand::Resolve {
        id: a.clone(),
        choice: MissedChoice::Discard,
    });
    r.gone(&a).await;
    assert!(r.sent().is_empty());
}

/// The panic lock comes while a due item is being sent: the send finishes behind the lock. After
/// the unlock the item is gone, not asked about as if it might not have arrived (a second try
/// would send it twice).
#[tokio::test]
async fn a_send_that_finishes_behind_the_panic_lock_is_not_asked_about_after_the_unlock() {
    let r = rig("sched-hub-lock").await;
    let locked = Arc::new(AtomicUsize::new(0));
    let counter = locked.clone();
    r.h.core.add_lock_hook(Arc::new(move |e| {
        if e == crate::core::LockEvent::Locked {
            counter.fetch_add(1, Ordering::SeqCst);
        }
    }));
    let id = r.add("sent behind the lock", T0 + MIN).await;
    let (open, gate) = oneshot::channel();
    *r.fake.send_with_gate.lock().unwrap() = Some(gate);
    r.clock.advance(MIN);
    r.tick().await;
    until_ok("under way", || r.sent().len() == 1).await;
    r.h.core.panic_lock();
    until_ok("locked", || locked.load(Ordering::SeqCst) == 1).await;
    open.send(()).unwrap();
    until_ok("sent notice", || !r.sink.sent().is_empty()).await;
    r.h.send(Command::Privacy(crate::core::PrivacyCommand::Unlock(
        crate::core::Password(String::new()),
    )));
    until_ok("unlocked", || !r.h.core.privacy_view().locked).await;
    r.tick().await;
    r.h.idle().await;
    assert_eq!(r.phase(&id), "", "{:?}", r.items());
    assert!(r.missed().is_empty());
    assert_eq!(r.sent().len(), 1);
    // Nor after a restart.
    let r = again(&r, &r.clock.clone()).await;
    r.tick().await;
    r.h.idle().await;
    assert!(r.items().is_empty(), "{:?}", r.items());
}

#[tokio::test]
async fn the_clock_going_back_or_far_forward_never_sends_by_surprise() {
    let r = rig("sched-clock").await;
    let id = r.add("hello", T0 + 10 * MIN).await;
    // The clock jumps back a day: still waiting, nothing goes.
    r.clock.set(T0 - DAY);
    r.tick().await;
    r.h.idle().await;
    assert_eq!(r.phase(&id), "waiting");
    assert!(r.sent().is_empty());
    // Back to the time: sent.
    r.clock.set(T0 + 10 * MIN);
    r.tick().await;
    r.gone(&id).await;
    // A jump a day forward turns a waiting item into a missed one, not into a send.
    let id = r.add("later", r.clock.now_ms() + HOUR).await;
    r.clock.advance(DAY);
    r.tick().await;
    r.h.idle().await;
    assert_eq!(r.phase(&id), "missed");
    assert_eq!(r.sent().len(), 1);
    // A time in the past is refused.
    let e = r
        .add_fails(add_cmd("p", "x", r.clock.now_ms() - HOUR))
        .await;
    assert_eq!(e, "sched-error-past");
    // So is one more than 366 days ahead, with its own reason.
    let e = r
        .add_fails(add_cmd("f", "x", r.clock.now_ms() + 367 * DAY))
        .await;
    assert_eq!(e, "sched-error-far");
}

#[tokio::test]
async fn local_times_follow_the_zone_also_across_the_summer_time_switch() {
    let r = rig("sched-dst").await;
    r.clock.switch.store(SPRING, Ordering::SeqCst);
    r.clock.set(SPRING - 2 * DAY);
    let res = |h, m| -> Value {
        serde_json::from_str(&r.h.core.sched_resolve_json(2024, 3, 31, h, m)).unwrap()
    };
    // 01:30 local is before the switch (+1 h): 00:30 UTC.
    let v = res(1, 30);
    assert_eq!(v["ms"], SPRING - 30 * MIN);
    assert_eq!(
        (v["shifted"].as_bool(), v["ambiguous"].as_bool()),
        (Some(false), Some(false))
    );
    // 02:30 local does not exist: it becomes 03:30 (+2 h) = 01:30 UTC.
    let v = res(2, 30);
    assert_eq!(v["ms"], SPRING + 30 * MIN);
    assert_eq!(v["shifted"], true);
    // 04:00 local after the switch: 02:00 UTC.
    assert_eq!(res(4, 0)["ms"], SPRING + HOUR);
    assert_eq!(
        r.h.core.sched_resolve_json(2024, 2, 30, 1, 0),
        r#"{"ok":false}"#
    );
    // The presets are moments of the zone: "tomorrow 08:00" is 07:00 UTC before the switch.
    let presets: Vec<Value> = serde_json::from_str(&r.h.core.sched_presets_json()).unwrap();
    let tomorrow = presets.iter().find(|p| p["id"] == "tomorrow").unwrap();
    assert_eq!(tomorrow["ms"].as_i64().unwrap() % DAY, 7 * HOUR);
}

#[tokio::test]
async fn an_item_can_be_changed_sent_early_or_deleted() {
    let r = rig("sched-edit").await;
    let id = r.add("draft text", T0 + HOUR).await;
    r.sched(SchedCommand::SetText {
        id: id.clone(),
        text: "better text".into(),
    });
    r.sched(SchedCommand::SetTime {
        id: id.clone(),
        due_ms: T0 + 2 * HOUR,
    });
    until_ok("changed", || {
        let i = r.items();
        i[0]["text"] == "better text" && i[0]["dueMs"] == T0 + 2 * HOUR
    })
    .await;
    // A time in the past is not taken.
    r.sched(SchedCommand::SetTime {
        id: id.clone(),
        due_ms: T0 - HOUR,
    });
    r.h.idle().await;
    assert_eq!(r.items()[0]["dueMs"], T0 + 2 * HOUR);
    let by_conv: Value = serde_json::from_str(&r.h.core.sched_view().by_conv_json).unwrap();
    assert_eq!(by_conv["corp:p1|c1"]["count"], 1);
    r.sched(SchedCommand::SendNow { id: id.clone() });
    r.gone(&id).await;
    assert_eq!(r.sent(), ["send_with c1 reply=- mentions= better text"]);
    let id = r.add("not this one", T0 + HOUR).await;
    r.sched(SchedCommand::Cancel { id: id.clone() });
    r.gone(&id).await;
    r.clock.advance(2 * HOUR);
    r.tick().await;
    r.h.idle().await;
    assert_eq!(r.sent().len(), 1);
    assert_eq!(r.h.core.sched_view().by_conv_json, "{}");
}

#[tokio::test]
async fn a_removed_account_leaves_items_that_cannot_be_sent() {
    let r = rig("sched-gone").await;
    let id = r.add("orphan", T0 + HOUR).await;
    r.h.send(Command::SignOut(ACCT.into()));
    until_ok("cannot", || r.phase(&id) == "cannot").await;
    assert_eq!(r.items()[0]["reason"], "account");
    r.clock.advance(HOUR);
    r.tick().await;
    r.h.idle().await;
    assert!(r.sent().is_empty());
    // The person can still delete it.
    r.sched(SchedCommand::Cancel { id: id.clone() });
    r.gone(&id).await;
}

#[tokio::test]
async fn files_are_sealed_and_sent_from_the_staging_folder_which_is_emptied_after() {
    let r = rig("sched-files").await;
    let small = write(&r.h.dir, "small.bin", 10_000);
    let big = write(&r.h.dir, "big.bin", 2 * 1024 * 1024);
    let id = r
        .add_cmd(add_with("t", "with files", T0 + MIN, vec![small, big]))
        .await;
    let item = &r.items()[0];
    assert_eq!(item["parts"], 3);
    assert_eq!(item["files"].as_array().unwrap().len(), 2);
    // The blobs hold nothing readable.
    let blobs: Vec<_> = std::fs::read_dir(r.h.dir.join("scheduled"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(blobs.len(), 2);
    for b in &blobs {
        let raw = std::fs::read(b.path()).unwrap();
        assert!(!raw.windows(64).any(|w| w.iter().all(|x| *x == 9)));
    }
    r.clock.advance(MIN);
    r.tick().await;
    r.gone(&id).await;
    assert_eq!(r.sent(), ["send_with c1 reply=- mentions= with files"]);
    let ups = r.fake.uploads.lock().unwrap().clone();
    assert_eq!(
        ups,
        [
            ("small.bin".to_string(), 10_000, true),
            ("big.bin".to_string(), 2 * 1024 * 1024, false)
        ]
    );
    // Nothing stays decrypted, and the sealed copies are gone with the item.
    let staging = r.h.dir.join("staging");
    assert!(
        !staging.exists() || std::fs::read_dir(&staging).unwrap().next().is_none(),
        "staging not empty"
    );
    // The item leaves the list before its sealed copies are deleted: wait for them.
    let sealed = r.h.dir.join("scheduled");
    until_ok("sealed copies deleted", || {
        std::fs::read_dir(&sealed).unwrap().count() == 0
    })
    .await;
}

#[tokio::test]
async fn limits_are_kept_and_refused_with_a_reason() {
    let r = rig("sched-limits").await;
    let big = write(&r.h.dir, "big.bin", 9 * 1024 * 1024);
    let ok = write(&r.h.dir, "ok.bin", 100);
    let with = |files: Vec<String>, text: &str, due: i64| add_with("t", text, due, files);
    // Larger than the service takes.
    assert_eq!(
        r.add_fails(with(vec![big], "x", T0 + HOUR)).await,
        "sched-error-too-big"
    );
    // Nothing at all.
    assert_eq!(
        r.add_fails(with(vec![], "  ", T0 + HOUR)).await,
        "sched-error-empty"
    );
    // A conversation id (from a server) longer than the stored list keeps.
    let mut long = add_cmd("t", "x", T0 + HOUR);
    if let SchedCommand::Add { conversation, .. } = &mut long {
        *conversation = "c".repeat(401);
    }
    assert_eq!(r.add_fails(long).await, "sched-error-account");
    // A folder, a missing file.
    let dir = r.h.dir.to_string_lossy().into_owned();
    assert_eq!(
        r.add_fails(with(vec![dir], "x", T0 + HOUR)).await,
        "sched-error-not-file"
    );
    let gone = r.h.dir.join("nope").to_string_lossy().into_owned();
    assert!(
        r.add_fails(with(vec![gone], "x", T0 + HOUR))
            .await
            .starts_with("sched-error-")
    );
    // Too many.
    let many = vec![ok.clone(); 11];
    assert_eq!(
        r.add_fails(with(many, "x", T0 + HOUR)).await,
        "sched-error-too-many-files"
    );
    // A refused item leaves no sealed file behind.
    assert!(r.items().is_empty());
    let sealed = std::fs::read_dir(r.h.dir.join("scheduled")).map_or(0, Iterator::count);
    assert_eq!(sealed, 0);
    // The count is bounded.
    for i in 0..100 {
        r.add(&format!("m{i}"), T0 + HOUR).await;
    }
    assert_eq!(
        r.add_fails(add_cmd("x", "one more", T0 + HOUR)).await,
        "sched-error-full"
    );
}

#[tokio::test]
async fn without_a_keyring_text_waits_in_memory_and_files_are_refused() {
    let clock = TestClock::new();
    let sink = Arc::new(RecordingSink::default());
    let f = factory();
    let h = start_with("sched-nokeys", &f, prepare(None, &clock, &sink));
    h.ready(&["p1"]).await;
    let r = Rig {
        fake: h.factory.fake("p1"),
        h,
        sink,
        clock,
        keys: Arc::new(MemoryKeyStore::default()),
    };
    let id = r.add("only in memory", T0 + MIN).await;
    assert_eq!(r.h.core.sched_view().status, "memory");
    let file = write(&r.h.dir, "a.bin", 10);
    let e = r.add_fails(add_with("t", "x", T0 + MIN, vec![file])).await;
    assert_eq!(e, "sched-error-no-store");
    assert!(!r.h.dir.join("scheduled.bin").exists());
    r.clock.advance(MIN);
    r.tick().await;
    r.gone(&id).await;
}

#[tokio::test]
async fn delete_all_local_data_removes_items_files_and_the_key() {
    let r = rig("sched-wipe").await;
    let file = write(&r.h.dir, "a.bin", 100);
    r.add_cmd(add_with("t", "wipe me", T0 + HOUR, vec![file]))
        .await;
    until_ok("file", || r.h.dir.join("scheduled.bin").exists()).await;
    r.h.send(Command::DeleteAllLocalData);
    until_ok("wiped", || {
        !r.h.dir.join("scheduled.bin").exists() && !r.h.dir.join("scheduled").exists()
    })
    .await;
    assert!(r.items().is_empty());
    assert!(r.keys.load("sched-v1").unwrap().is_none());
}

#[tokio::test]
async fn the_key_rotation_reseals_the_items_and_their_files() {
    let r = rig("sched-hub-rotate").await;
    let file = write(&r.h.dir, "a.bin", 5_000);
    let id = r
        .add_cmd(add_with("t", "rotate me", T0 + HOUR, vec![file]))
        .await;
    until_ok("file", || r.h.dir.join("scheduled.bin").exists()).await;
    let before = std::fs::read(r.h.dir.join("scheduled.bin")).unwrap();
    let old_key = r
        .keys
        .load("sched-v1")
        .unwrap()
        .unwrap()
        .key
        .to_hex()
        .to_string();
    r.h.send(Command::RotateKeys);
    until_ok("rotated", || {
        r.keys
            .load("sched-v1")
            .unwrap()
            .is_some_and(|k| *k.key.to_hex() != *old_key)
    })
    .await;
    until_ok("index sealed again", || {
        std::fs::read(r.h.dir.join("scheduled.bin")).is_ok_and(|b| b != before)
    })
    .await;
    // A new start reads it and the file still goes out intact.
    let clock = TestClock::new();
    clock.set(T0 + 30 * MIN);
    let r2 = again(&r, &clock).await;
    assert_eq!(r2.phase(&id), "waiting");
    clock.set(T0 + HOUR);
    r2.tick().await;
    r2.gone(&id).await;
    assert_eq!(r2.fake.uploads.lock().unwrap().len(), 1);
}

#[test]
fn the_unused_file_ref_type_is_what_the_view_counts() {
    let f = FileRef {
        blob: "b".repeat(32),
        name: "n".into(),
        mime: "text/plain".into(),
        size: 3,
    };
    let i = Item {
        text: String::new(),
        files: vec![f],
        ..Item::default()
    };
    assert_eq!(i.parts(), 1);
}
