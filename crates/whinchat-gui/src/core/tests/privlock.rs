//! The panic lock and the tracker remover through the hub: what stays visible, what the stores do,
//! the passphrase and its delay, the choices on disk. Never the real keyring.

use super::*;
use crate::core::cache::MemoryKeyStore;
use crate::core::notify::{Clock, NotificationSink, RecordingSink};
use crate::core::tray::{RecordingTray, TrayEvent, TrayHost};
use crate::core::{LockEvent, PrivacyCommand};
use std::sync::atomic::AtomicI64;

/// A clock the test sets.
struct TestClock(AtomicI64);

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }

    fn utc_offset_secs(&self) -> i32 {
        0
    }
}

struct Rig {
    h: Harness,
    keys: Arc<MemoryKeyStore>,
    fake: Arc<Fake>,
    sink: Arc<RecordingSink>,
    tray: Arc<RecordingTray>,
    clock: Arc<TestClock>,
    /// How many times the lock's second step has finished, and how many the test has waited for.
    locked_events: Arc<AtomicUsize>,
    waited: AtomicUsize,
}

fn fresh(f: &Fake) {
    let now = crate::core::state::now_ms();
    *f.convs.lock().unwrap() = vec![
        conv("c1", "Demo Bravo", Some(now - 20_000)),
        conv("c2", "Demo Charlie", Some(now - 10_000)),
    ];
    *f.history.lock().unwrap() = HashMap::from([(
        "c1".to_string(),
        vec![
            msg("c1", "m1", "one", false, now - 30_000),
            msg("c1", "m2", "two", true, now - 20_000),
        ],
    )]);
    f.caps.lock().unwrap().spaces = true;
    *f.spaces.lock().unwrap() = vec![whinchat_protocol::Space {
        id: ConversationId("!top:x.invalid".into()),
        name: "Demo Top Space".into(),
        parents: Vec::new(),
        children: vec![ConversationId("c1".into())],
        invited: false,
    }];
}

async fn rig(name: &str) -> Rig {
    let keys = Arc::new(MemoryKeyStore::default());
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(fresh));
    let sink = Arc::new(RecordingSink::default());
    let tray = Arc::new(RecordingTray::default());
    let clock = Arc::new(TestClock(AtomicI64::new(1_704_110_400_000)));
    let (k, s, t, c) = (keys.clone(), sink.clone(), tray.clone(), clock.clone());
    let h = start_with(name, &factory, move |config, dir| {
        config.paths.cache_dir = Some(dir.join("data").join("cache"));
        config.paths.drafts = Some(dir.join("drafts.bin"));
        config.key_store = Some(k);
        config.notify_sink = Some(s as Arc<dyn NotificationSink>);
        config.tray = Some(t as Arc<dyn TrayHost>);
        config.clock = Some(c as Arc<dyn Clock>);
    });
    h.ready(&["p1"]).await;
    let fake = factory.fake("p1");
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 2).await;
    let locked_events = Arc::new(AtomicUsize::new(0));
    let counter = locked_events.clone();
    h.core.add_lock_hook(Arc::new(move |e| {
        if e == LockEvent::Locked {
            counter.fetch_add(1, Ordering::SeqCst);
        }
    }));
    Rig {
        h,
        keys,
        fake,
        sink,
        tray,
        clock,
        locked_events,
        waited: AtomicUsize::new(0),
    }
}

fn pw(s: &str) -> Password {
    Password(s.into())
}

fn cmd(r: &Rig, c: PrivacyCommand) {
    r.h.send(Command::Privacy(c));
}

fn view(r: &Rig) -> serde_json::Value {
    serde_json::from_str(&r.h.core.privacy_view().json).unwrap()
}

fn cache_numbers(r: &Rig) -> serde_json::Value {
    serde_json::from_str(&r.h.core.snapshot().cache_json).unwrap_or_default()
}

/// Waits until the lock's second step is done: the cache index is empty.
async fn keys_dropped(r: &Rig) {
    let want = r.waited.fetch_add(1, Ordering::SeqCst) + 1;
    until_ok("second step done", || {
        r.locked_events.load(Ordering::SeqCst) >= want
    })
    .await;
    until_ok("keys dropped", || cache_numbers(r)["indexed"] == 0).await;
}

/// Waits for the next change of the view (a command finished).
async fn next_view(r: &Rig, from: i32) {
    until_ok("view changed", || r.h.core.privacy_view().revision > from).await;
}

#[tokio::test]
async fn the_panic_lock_hides_spaces_and_the_account_dialogs() {
    let r = rig("priv-lock-spaces").await;
    until_ok("spaces", || {
        r.h.core.snapshot().spaces_json.contains("Demo Top Space")
    })
    .await;
    assert!(r.h.core.snapshot().sso_json.contains("state"));
    r.h.core.panic_lock();
    let s = r.h.core.snapshot();
    for (name, json) in [
        ("spaces", &s.spaces_json),
        ("sso", &s.sso_json),
        ("verify", &s.verify_json),
        ("key backup", &s.key_backup_json),
    ] {
        assert!(json.is_empty(), "{name} is still shown: {json}");
    }
    cmd(&r, PrivacyCommand::Unlock(pw("")));
    until_ok("spaces are back", || {
        r.h.core.snapshot().spaces_json.contains("Demo Top Space")
    })
    .await;
}

#[tokio::test]
async fn the_panic_lock_empties_what_is_shown_stops_the_cache_and_unlocking_brings_it_back() {
    let r = rig("priv-lock").await;
    until_ok("indexed", || {
        r.h.send(Command::RefreshCache);
        cache_numbers(&r)["indexed"] == 2
    })
    .await;
    r.h.core.panic_lock();
    // Step one is synchronous: nothing is shown any more.
    assert!(r.h.core.is_locked() && r.h.core.privacy_view().locked);
    assert!(r.h.core.message_rows().is_empty() && r.h.core.conversation_rows().is_empty());
    let s = r.h.core.snapshot();
    assert!(s.current_title.is_empty() && s.current_conv_id.is_empty() && s.search_json.is_empty());
    keys_dropped(&r).await;
    let loads = r.keys.loads();
    // Commands do not pass while locked: no history is asked for.
    let calls = r.fake.calls().len();
    r.h.select("corp:p1", "c2");
    r.h.send(Command::ClearAllCaches);
    // A live message arrives (the notice that it was heard proves it was handled while locked):
    // nothing is shown and the keyring is not asked.
    r.fake.emit(Event::Message(msg(
        "c2",
        "m3",
        "three",
        false,
        crate::core::state::now_ms(),
    )));
    until_ok("heard", || !r.sink.sent().is_empty()).await;
    r.h.idle().await;
    assert_eq!(r.fake.calls().len(), calls, "{:?}", r.fake.calls());
    assert!(r.h.core.message_rows().is_empty());
    assert_eq!(
        r.keys.loads(),
        loads,
        "the keyring was not asked while locked"
    );
    // Locking twice changes nothing.
    r.h.core.panic_lock();
    // Unlock: no passphrase set.
    cmd(&r, PrivacyCommand::Unlock(pw("")));
    until_ok("unlocked", || !r.h.core.is_locked()).await;
    until_ok("reopened", || {
        r.h.core.snapshot().current_conv_id == "c1" && r.h.core.message_rows().len() >= 2
    })
    .await;
    // The cache writes after the history is shown: the keys are asked for a moment later.
    until_ok("the keys come from the keyring again", || {
        r.keys.loads() > loads
    })
    .await;
    until_ok("index back", || cache_numbers(&r)["indexed"] == 2).await;
    assert_eq!(r.h.core.conversation_rows().len(), 2);
}

#[tokio::test]
async fn the_views_of_the_new_features_show_nothing_while_locked() {
    let r = rig("priv-views").await;
    let now = crate::core::state::now_ms();
    // A mention in the other chat, a mute and a window of the one that is open.
    r.fake.emit(Event::Message({
        let mut m = msg("c2", "x1", "for you", false, now);
        m.mentions_me = true;
        m
    }));
    until_ok("counted", || r.h.core.convo_view().mentions_count == 1).await;
    r.h.send(Command::Convo(crate::core::ConvoCommand::MentionsOpen));
    r.h.send(Command::Comfort(crate::core::ComfortCommand::Mute {
        account: "corp:p1".into(),
        conversation: "c1".into(),
        how: "forever".into(),
    }));
    r.h.send(Command::Window(crate::core::WindowCommand::Open {
        account: "corp:p1".into(),
        conversation: "c1".into(),
    }));
    until_ok("shown", || {
        r.h.core.comfort_view().mutes_json.contains("Demo Bravo")
            && r.h.core.windows_view().state_json.contains("Demo Bravo")
            && r.h.core.convo_view().mentions_json.contains("for you")
    })
    .await;
    r.h.core.panic_lock();
    // Step one is synchronous: nothing of it is handed to the interface any more.
    let (convo, comfort, windows) = (
        r.h.core.convo_view(),
        r.h.core.comfort_view(),
        r.h.core.windows_view(),
    );
    assert_eq!(convo.mentions_count, 0);
    for text in [
        &convo.mentions_json,
        &comfort.mutes_json,
        &windows.state_json,
        &convo.thread_json,
        &convo.pinned_json,
    ] {
        assert!(
            !text.contains("Demo Bravo") && !text.contains("for you"),
            "{text}"
        );
    }
    // The windows themselves stay (they are hidden by the lock screen), only without titles.
    assert_eq!(windows.ids_json, "[1]");
}

#[tokio::test]
async fn unlocking_loads_each_window_once_even_when_the_account_has_several() {
    let r = rig("priv-windows-once").await;
    let loads = |c: &str| {
        r.fake
            .calls()
            .iter()
            .filter(|x| **x == format!("messages {c} 50"))
            .count()
    };
    for c in ["c1", "c2"] {
        r.h.send(Command::Window(crate::core::WindowCommand::Open {
            account: "corp:p1".into(),
            conversation: c.into(),
        }));
    }
    until_ok("two windows", || {
        r.h.core.windows_view().ids_json == "[1,2]"
    })
    .await;
    // The pane loaded c1 once; each window loads its chat.
    until_ok("loaded", || (loads("c1"), loads("c2")) == (2, 1)).await;
    r.h.core.panic_lock();
    keys_dropped(&r).await;
    cmd(&r, PrivacyCommand::Unlock(pw("")));
    until_ok("unlocked", || !r.h.core.is_locked()).await;
    until_ok("reloaded", || (loads("c1"), loads("c2")) >= (3, 2)).await;
    r.h.idle().await;
    assert_eq!(
        (loads("c1"), loads("c2")),
        (3, 2),
        "one load per window: {:?}",
        r.fake.calls()
    );
}

#[tokio::test]
async fn a_hostile_burst_of_locks_and_commands_from_many_threads_ends_locked_without_a_deadlock() {
    let r = rig("priv-burst").await;
    let core = r.h.core.clone();
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let c = core.clone();
            std::thread::spawn(move || {
                for _ in 0..20 {
                    c.panic_lock();
                    c.dispatch(Command::Privacy(PrivacyCommand::SetFlag {
                        name: "stripDisplay".into(),
                        on: i % 2 == 0,
                    }));
                    let _ = c.message_rows();
                    let _ = c.snapshot();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert!(r.h.core.is_locked());
    keys_dropped(&r).await;
    // The flag cannot be changed while locked: it is what it was.
    assert_eq!(view(&r)["stripDisplay"], false);
}

#[tokio::test]
async fn a_send_that_is_under_way_finishes_but_shows_nothing_while_locked() {
    let r = rig("priv-send").await;
    let (tx, rx) = oneshot::channel();
    *r.fake.send_gate.lock().unwrap() = Some(rx);
    r.h.send(send_cmd("corp:p1", "c1", "hello there"));
    until_ok("sending", || {
        r.fake.calls().iter().any(|c| c.starts_with("send"))
    })
    .await;
    r.h.core.panic_lock();
    assert!(r.h.core.message_rows().is_empty());
    let _ = tx.send(());
    r.h.idle().await;
    assert!(
        r.h.core.message_rows().is_empty(),
        "the result is not shown"
    );
    // The server has the message; nothing was cached while locked, so the history of the
    // conversation, asked for again at unlock, is where it comes back from.
    r.fake
        .history
        .lock()
        .unwrap()
        .get_mut("c1")
        .unwrap()
        .push(msg(
            "c1",
            "m3",
            "hello there",
            true,
            crate::core::state::now_ms(),
        ));
    cmd(&r, PrivacyCommand::Unlock(pw("")));
    until_ok("shown after unlock", || {
        r.h.core
            .message_rows()
            .iter()
            .any(|m| m.text == "hello there")
    })
    .await;
}

#[tokio::test]
async fn notifications_show_neither_text_nor_name_while_locked_and_shown_ones_are_withdrawn() {
    let r = rig("priv-notify").await;
    let n = |id: &str, text: &str| Event::Message(msg("c2", id, text, false, 100));
    r.fake.emit(n("n1", "before the lock"));
    until_ok("notified", || !r.sink.sent().is_empty()).await;
    assert_eq!(r.sink.sent()[0].body, "before the lock");
    r.h.core.panic_lock();
    assert_eq!(
        r.sink.withdrawn(),
        ["corp:p1|c2"],
        "the notice on screen goes"
    );
    assert!(r.sink.sent().is_empty());
    r.clock.0.fetch_add(10_000, Ordering::SeqCst);
    r.fake.emit(n("n2", "secret words"));
    until_ok("notified while locked", || !r.sink.sent().is_empty()).await;
    let got = r.sink.sent()[0].clone();
    assert_eq!(got.body, "New message");
    assert_ne!(got.title, "Demo Charlie");
    assert!(!format!("{got:?}").contains("secret"));
}

#[tokio::test]
async fn the_tray_menu_locks() {
    let r = rig("priv-tray").await;
    r.h.core.notify_tick();
    let lock_label = r
        .tray
        .states()
        .last()
        .map_or_default(|s| s.labels.lock.clone());
    assert_eq!(lock_label, "Lock now");
    r.tray.emit(TrayEvent::Lock);
    assert!(r.h.core.is_locked());
}

#[tokio::test]
async fn a_passphrase_guards_the_unlock_and_wrong_tries_cost_time() {
    let r = rig("priv-pass").await;
    let rev = || r.h.core.privacy_view().revision;
    // Too short, then set. The file holds a hash and no passphrase.
    let before = rev();
    cmd(
        &r,
        PrivacyCommand::SetPassphrase {
            current: pw(""),
            next: pw("short"),
        },
    );
    next_view(&r, before).await;
    assert_eq!(view(&r)["passphraseResult"], "short");
    let before = rev();
    cmd(
        &r,
        PrivacyCommand::SetPassphrase {
            current: pw(""),
            next: pw("correct horse battery"),
        },
    );
    next_view(&r, before).await;
    assert_eq!(view(&r)["passphraseResult"], "set");
    assert_eq!(view(&r)["hasPassphrase"], true);
    let file = r.h.dir.join("privacy.json");
    until_ok("saved", || {
        std::fs::read_to_string(&file).is_ok_and(|t| t.contains("pbkdf2-sha256"))
    })
    .await;
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("correct") && !text.contains("horse"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // Changing it needs the current one.
    let before = rev();
    cmd(
        &r,
        PrivacyCommand::SetPassphrase {
            current: pw("not it at all"),
            next: pw("another long one"),
        },
    );
    next_view(&r, before).await;
    assert_eq!(view(&r)["passphraseResult"], "wrong");

    r.h.core.panic_lock();
    // Three wrong tries are free, the fourth makes the next one wait. The wrong "current
    // passphrase" above was the first of them: the tries of both doors are counted together.
    for i in 0..3 {
        let before = rev();
        cmd(&r, PrivacyCommand::Unlock(pw(&format!("wrong {i} wrong"))));
        next_view(&r, before).await;
        assert_eq!(view(&r)["unlockError"], "wrong");
        assert!(r.h.core.is_locked());
    }
    assert!(view(&r)["retryInMs"].as_i64().unwrap() > 0);
    // The right passphrase during the delay is not even looked at.
    let before = rev();
    cmd(&r, PrivacyCommand::Unlock(pw("correct horse battery")));
    next_view(&r, before).await;
    assert_eq!(view(&r)["unlockError"], "wait");
    assert!(r.h.core.is_locked());
    // After the delay it works.
    r.clock.0.fetch_add(3_000, Ordering::SeqCst);
    cmd(&r, PrivacyCommand::Unlock(pw("correct horse battery")));
    until_ok("unlocked", || !r.h.core.is_locked()).await;
    assert_eq!(view(&r)["unlockError"], "");
    // Removing it needs the current one too.
    cmd(
        &r,
        PrivacyCommand::SetPassphrase {
            current: pw("correct horse battery"),
            next: pw(""),
        },
    );
    until_ok("removed", || view(&r)["passphraseResult"] == "removed").await;
    assert_eq!(view(&r)["hasPassphrase"], false);
}

#[tokio::test]
async fn parallel_tries_cannot_get_around_the_delay() {
    let r = rig("priv-parallel").await;
    cmd(
        &r,
        PrivacyCommand::SetPassphrase {
            current: pw(""),
            next: pw("correct horse battery"),
        },
    );
    until_ok("set", || view(&r)["hasPassphrase"] == true).await;
    r.h.core.panic_lock();
    // Nineteen wrong tries at once: the pool runs them in any order, one at a time, and the
    // fourth failure starts the delay.
    for i in 0..19 {
        cmd(&r, PrivacyCommand::Unlock(pw(&format!("wrong {i} wrong"))));
    }
    until_ok("the delay started", || {
        view(&r)["retryInMs"].as_i64().unwrap() > 0
    })
    .await;
    // The right one now, with the delay on (the test clock does not move): it is not even looked at.
    let before = r.h.core.privacy_view().revision;
    cmd(&r, PrivacyCommand::Unlock(pw("correct horse battery")));
    next_view(&r, before).await;
    r.h.idle().await;
    assert!(
        r.h.core.is_locked(),
        "four wrong tries and the delay stop the rest"
    );
    assert_eq!(view(&r)["unlockError"], "wait");
}

#[tokio::test]
async fn locking_can_delete_the_cache_and_disconnect_the_accounts() {
    let r = rig("priv-options").await;
    until_ok("key", || r.keys.accounts() == ["corp:p1"]).await;
    cmd(
        &r,
        PrivacyCommand::SetFlag {
            name: "wipeCacheOnLock".into(),
            on: true,
        },
    );
    cmd(
        &r,
        PrivacyCommand::SetFlag {
            name: "disconnectOnLock".into(),
            on: true,
        },
    );
    until_ok("flags", || {
        view(&r)["wipeCacheOnLock"] == true && view(&r)["disconnectOnLock"] == true
    })
    .await;
    let events = || r.fake.calls().iter().filter(|c| *c == "events").count();
    let before = events();
    r.h.core.panic_lock();
    until_ok("cache deleted", || {
        r.keys.accounts().is_empty()
            && !r
                .h
                .dir
                .join("data")
                .join("cache")
                .join("corp%3Ap1")
                .exists()
    })
    .await;
    assert!(
        r.h.core
            .accounts_rows()
            .iter()
            .all(|a| a.state == "offline"),
        "the accounts are disconnected"
    );
    // Accounts and the sign-in stay; unlocking connects again.
    assert_eq!(r.h.core.accounts_rows().len(), 1);
    cmd(&r, PrivacyCommand::Unlock(pw("")));
    until_ok("events again", || events() > before).await;
    assert!(
        r.h.core
            .privacy_view()
            .json
            .contains("\"wipeCacheOnLock\":true")
    );
}

#[tokio::test]
async fn locking_keeps_the_drafts_unless_asked_to_delete_them() {
    let r = rig("priv-drafts").await;
    let path = r.h.dir.join("drafts.bin");
    let save = |conv: &str, text: &str| {
        r.h.send(Command::Message(crate::core::MessageCommand::SaveDraft {
            account: "corp:p1".into(),
            conversation: conv.into(),
            text: text.into(),
            picked_json: "[]".into(),
            reply_to: String::new(),
        }));
        r.h.send(Command::Message(crate::core::MessageCommand::FlushDrafts));
    };
    let draft = |conv: &str| r.h.core.draft_of("corp:p1", conv);
    let unlocked = || async {
        cmd(&r, PrivacyCommand::Unlock(pw("")));
        until_ok("unlocked", || !r.h.core.privacy_view().locked).await;
    };
    // By default the drafts outlive the lock; the list shows no marks while it lasts.
    save("c1", "kept over the lock");
    until_ok("written", || path.exists()).await;
    assert_eq!(view(&r)["wipeDraftsOnLock"], false);
    r.h.core.panic_lock();
    assert_eq!(r.h.core.messaging_view().draft_keys_json, "{}");
    keys_dropped(&r).await;
    assert_eq!(draft("c1"), "", "nothing in memory while locked");
    assert!(path.exists());
    unlocked().await;
    assert!(draft("c1").contains("kept over the lock"));
    assert!(
        r.h.core
            .messaging_view()
            .draft_keys_json
            .contains("corp:p1|c1")
    );
    // With the choice, the file and the key in the keyring go at the lock.
    cmd(
        &r,
        PrivacyCommand::SetFlag {
            name: "wipeDraftsOnLock".into(),
            on: true,
        },
    );
    until_ok("flag", || view(&r)["wipeDraftsOnLock"] == true).await;
    assert!(r.keys.counter("drafts-v1").is_some());
    r.h.core.panic_lock();
    keys_dropped(&r).await;
    assert!(!path.exists());
    assert_eq!(r.keys.counter("drafts-v1"), None);
    unlocked().await;
    assert_eq!(draft("c1"), "");
    assert_eq!(r.h.core.messaging_view().draft_keys_json, "{}");
    // A new draft gets a new key and a new file.
    save("c2", "after the wipe");
    until_ok("written again", || path.exists()).await;
    assert!(r.keys.counter("drafts-v1").is_some());
    assert!(draft("c2").contains("after the wipe"));
    assert!(
        r.h.core
            .privacy_view()
            .json
            .contains("\"wipeDraftsOnLock\":true")
    );
}

#[tokio::test]
async fn the_key_rotation_hook_and_the_other_stores_hear_of_lock_and_unlock() {
    let r = rig("priv-hooks").await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    r.h.core
        .add_lock_hook(Arc::new(move |e| s.lock().unwrap().push(e)));
    let rotated = Arc::new(AtomicUsize::new(0));
    // The wiring registers the rotator of the local stores at start.
    cmd(
        &r,
        PrivacyCommand::SetFlag {
            name: "rotateOnUnlock".into(),
            on: true,
        },
    );
    until_ok("flag", || view(&r)["rotateOnUnlock"] == true).await;
    assert_eq!(view(&r)["keyRotationAvailable"], true);
    r.h.core.panic_lock();
    keys_dropped(&r).await;
    cmd(&r, PrivacyCommand::Unlock(pw("")));
    until_ok("unlocked", || !r.h.core.is_locked()).await;
    until_ok("rotated by the wiring", || {
        view(&r)["rotationResult"] == "done"
    })
    .await;
    // A registered rotator runs once per unlock, after the stores were read again.
    let n = rotated.clone();
    r.h.core.set_key_rotator(Arc::new(move || {
        n.fetch_add(1, Ordering::SeqCst);
        true
    }));
    assert_eq!(view(&r)["keyRotationAvailable"], true);
    r.h.core.panic_lock();
    keys_dropped(&r).await;
    cmd(&r, PrivacyCommand::Unlock(pw("")));
    until_ok("rotated", || rotated.load(Ordering::SeqCst) == 1).await;
    until_ok("result", || view(&r)["rotationResult"] == "done").await;
    assert_eq!(
        *seen.lock().unwrap(),
        [
            LockEvent::Locked,
            LockEvent::Unlocked,
            LockEvent::Locked,
            LockEvent::Unlocked
        ]
    );
}

#[tokio::test]
async fn the_choices_are_kept_in_their_own_private_file_and_a_wipe_resets_them() {
    let r = rig("priv-prefs").await;
    cmd(&r, PrivacyCommand::SetShortcut("Ctrl+Shift+F9".into()));
    cmd(&r, PrivacyCommand::SetShortcut("L".into()));
    cmd(
        &r,
        PrivacyCommand::SetFlag {
            name: "stripTracking".into(),
            on: false,
        },
    );
    cmd(
        &r,
        PrivacyCommand::SetFlag {
            name: "bogus".into(),
            on: true,
        },
    );
    cmd(
        &r,
        PrivacyCommand::SetTrackerParams(vec!["mine".into(), "bad name".into(), "tk_*".into()]),
    );
    until_ok("saved", || {
        let v = read_json(&r.h.dir.join("privacy.json"));
        v["panicShortcut"] == "Ctrl+Shift+F9"
            && v["trackerParams"] == serde_json::json!(["mine", "tk_*"])
    })
    .await;
    let v = view(&r);
    assert_eq!(
        v["panicShortcut"], "Ctrl+Shift+F9",
        "an invalid shortcut is refused"
    );
    assert_eq!(v["stripTracking"], false);
    assert_eq!(v["trackerIsDefault"], false);
    // Not in the settings file that is exported.
    let gui = std::fs::read_to_string(r.h.dir.join("gui.json")).unwrap_or_default();
    assert!(!gui.contains("panicShortcut") && !gui.contains("trackerParams"));
    // The next start reads it.
    let dir = r.h.dir.clone();
    r.h.core.shutdown();
    drop(r);
    let factory = FakeFactory::new(&["p1"]);
    let h = start_in(dir.clone(), &factory, |_, _| {});
    let v: serde_json::Value = serde_json::from_str(&h.core.privacy_view().json).unwrap();
    assert_eq!(v["panicShortcut"], "Ctrl+Shift+F9");
    assert_eq!(v["trackerParams"], serde_json::json!(["mine", "tk_*"]));
    // "Delete all local data" removes the file and goes back to the defaults.
    h.send(Command::DeleteAllLocalData);
    until_ok("wiped", || !dir.join("privacy.json").exists()).await;
    until_ok("defaults", || {
        let v: serde_json::Value = serde_json::from_str(&h.core.privacy_view().json).unwrap();
        v["panicShortcut"] == "Ctrl+Alt+L" && v["trackerIsDefault"] == true
    })
    .await;
}

#[tokio::test]
async fn links_are_cleaned_by_the_choices() {
    let r = rig("priv-links").await;
    let clean =
        |u: &str| -> serde_json::Value { serde_json::from_str(&r.h.core.clean_link(u)).unwrap() };
    let dirty = "https://example.invalid/a?id=1&utm_source=x&fbclid=y#top";
    let c = clean(dirty);
    assert_eq!(c["url"], "https://example.invalid/a?id=1#top");
    assert_eq!(
        (c["removed"].as_u64(), c["changed"].as_bool()),
        (Some(2), Some(true))
    );
    // A list of the person's own replaces the standard one.
    cmd(&r, PrivacyCommand::SetTrackerParams(vec!["id".into()]));
    until_ok("own list", || {
        clean(dirty)["url"] == "https://example.invalid/a?utm_source=x&fbclid=y#top"
    })
    .await;
    cmd(&r, PrivacyCommand::ResetTrackerParams);
    until_ok("reset", || clean(dirty)["removed"] == 2).await;
    // Off: the address as it was.
    cmd(
        &r,
        PrivacyCommand::SetFlag {
            name: "stripTracking".into(),
            on: false,
        },
    );
    until_ok("off", || clean(dirty)["changed"] == false).await;
    assert_eq!(clean(dirty)["url"], dirty);
    // The display of links is separate and off by default.
    let html = "<a href=\"https://example.invalid/a?utm_source=x&amp;k=1\">https://example.invalid/a?utm_source=x&amp;k=1</a>";
    assert_eq!(r.h.core.display_html(html), html);
    cmd(
        &r,
        PrivacyCommand::SetFlag {
            name: "stripTracking".into(),
            on: true,
        },
    );
    cmd(
        &r,
        PrivacyCommand::SetFlag {
            name: "stripDisplay".into(),
            on: true,
        },
    );
    until_ok("display", || r.h.core.display_html(html) != html).await;
    assert_eq!(
        r.h.core.display_html(html),
        "<a href=\"https://example.invalid/a?k=1\">https://example.invalid/a?k=1</a>"
    );
}
