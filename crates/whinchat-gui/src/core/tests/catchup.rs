//! Catching up (`docs/comfort.md`): the line "New" above the first unread message, and "mark
//! all as read" of an account, an area or a space through the hub with fake backends: one
//! write of the settings, the read call only for the conversations in reach, the call that
//! takes the mark back only where there was one and the service can hold it.

use whinchat_protocol::Space;

use super::*;
use crate::core::ComfortCommand;
use crate::core::cache::MemoryKeyStore;
use crate::core::rows::MsgRow;

fn unread(s: &mut State, key: &str, conv: &str, count: u32) {
    s.apply_event(
        key,
        Event::Unread {
            conversation: ConversationId(conv.into()),
            count,
        },
    );
}

/// Six messages of `conv`: m3 is one's own.
fn history(conv: &str) -> Vec<Message> {
    (0..6)
        .map(|i| msg(conv, &format!("m{i}"), "hi", i == 3, 1_000 + i64::from(i)))
        .collect()
}

fn new_rows(rows: &[MsgRow]) -> Vec<String> {
    rows.iter()
        .filter(|r| r.first_new)
        .map(|r| r.id.clone())
        .collect()
}

#[test]
fn the_line_goes_above_the_first_unread_message_of_others_and_stays_there() {
    let (mut s, a, _) = two_accounts();
    unread(&mut s, &a, "c1", 3);
    assert!(s.select(&a, "c1").is_some());
    assert!(s.message_rows().is_empty());
    assert!(s.set_history(&a, &ConversationId("c1".into()), &history("c1")));
    // m5, m4 and m2 are the three newest of others; m3 is one's own.
    assert_eq!(new_rows(&s.message_rows()), ["m2"]);
    // A message that arrives while reading does not move it.
    s.apply_event(&a, Event::Message(msg("c1", "m6", "new", false, 2_000)));
    assert_eq!(new_rows(&s.message_rows()), ["m2"]);
    // Opened again with nothing unread: no line.
    assert!(s.select(&a, "c2").is_some());
    assert!(s.select(&a, "c1").is_some());
    assert!(s.set_history(&a, &ConversationId("c1".into()), &history("c1")));
    assert!(new_rows(&s.message_rows()).is_empty());
}

#[test]
fn more_unread_than_loaded_puts_the_line_on_the_first_row_until_older_ones_come() {
    let (mut s, a, _) = two_accounts();
    unread(&mut s, &a, "c1", 8);
    let id = ConversationId("c1".into());
    assert!(s.select(&a, "c1").is_some());
    assert!(s.set_history(&a, &id, &history("c1")));
    s.older_loaded(&a, &id, 6, 6);
    assert_eq!(new_rows(&s.message_rows()), ["m0"]);
    let job = s.begin_older(&a, "c1").expect("older");
    let window: Vec<Message> = (0..12)
        .map(|i| msg("c1", &format!("o{i}"), "old", false, i64::from(i)))
        .chain(history("c1"))
        .collect();
    s.finish_older(&job, &window);
    // Eight of others from the end: m5 m4 m2 m1 m0 o11 o10 o9.
    assert_eq!(new_rows(&s.message_rows()), ["o9"]);
}

#[test]
fn the_cached_history_and_the_second_pane_show_the_line_too() {
    let (mut s, a, _) = two_accounts();
    let id = ConversationId("c2".into());
    unread(&mut s, &a, "c2", 2);
    assert!(s.select(&a, "c1").is_some());
    assert!(s.select_second(&a, "c2").is_some());
    assert!(s.set_history_cached(&a, &id, &history("c2")));
    assert_eq!(new_rows(&s.second_message_rows()), ["m4"]);
    assert!(new_rows(&s.message_rows()).is_empty());
    // Back in the first pane, a message arrives in the second: it is unread there.
    assert!(s.set_focus(0).is_none());
    s.apply_event(&a, Event::Message(msg("c2", "m9", "later", false, 3_000)));
    unread(&mut s, &a, "c2", 1);
    // Working in the second pane again: the line goes above that message.
    assert!(s.set_focus(1).is_some());
    assert_eq!(new_rows(&s.second_message_rows()), ["m9"]);
}

#[test]
fn a_window_that_gets_the_focus_shows_the_line_above_what_came_meanwhile() {
    let (mut s, a, _) = two_accounts();
    let id = ConversationId("c1".into());
    let (open, _) = s.window_open(&a, "c1", None);
    let crate::core::state::WinOpen::Opened(win) = open else {
        panic!("window refused: {open:?}");
    };
    assert!(s.set_history(&a, &id, &history("c1")));
    s.apply_event(&a, Event::Message(msg("c1", "m7", "one", false, 3_000)));
    s.apply_event(&a, Event::Message(msg("c1", "m8", "two", false, 3_001)));
    assert!(s.window_focus(win, true).is_some());
    assert_eq!(new_rows(&s.window_message_rows(win)), ["m7"]);
}

#[test]
fn mark_all_reaches_the_account_the_area_the_space_or_everything() {
    let (mut s, a, b) = two_accounts();
    unread(&mut s, &a, "c1", 2);
    unread(&mut s, &b, "c1", 1);
    unread(&mut s, &b, "c9", 4);
    let mut quiet = conv("c2", "Quiet", None);
    quiet.muted = true;
    quiet.unread = 7;
    with_convs(&mut s, &a, vec![conv("c1", "Old", Some(1_000)), quiet]);
    let sorted = |mut v: Vec<(String, String)>| {
        v.sort();
        v
    };
    let pair = |k: &str, c: &str| (k.to_string(), c.to_string());
    // The account: muted conversations are in.
    assert_eq!(
        sorted(s.read_targets(&a, "", "")),
        [pair(&a, "c1"), pair(&a, "c2")]
    );
    // All areas.
    assert_eq!(s.read_targets("", "", "").len(), 4);
    // An area holds only its accounts.
    let area = s.create_area("Work", "area-1".into()).unwrap();
    assert!(s.set_account_area(&b, &area));
    assert_eq!(
        sorted(s.read_targets("", &area, "")),
        [pair(&b, "c1"), pair(&b, "c9")]
    );
    // A space holds only its rooms.
    s.spaces_set(
        &b,
        vec![Space {
            id: ConversationId("sp".into()),
            name: "Space".into(),
            parents: Vec::new(),
            children: vec![ConversationId("c9".into())],
            invited: false,
        }],
    );
    assert_eq!(s.read_targets(&b, "", "sp"), [pair(&b, "c9")]);
    // A blocked account is left out.
    s.set_accounts_state(&b, AccState::Blocked);
    assert_eq!(s.read_targets("", "", "").len(), 2);
}

struct Rig {
    h: Harness,
    factory: Arc<FakeFactory>,
}

async fn rig(name: &str) -> Rig {
    let factory = FakeFactory::new(&["p1", "p2"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        *f.caps.lock().unwrap() = Capabilities {
            mark_unread: true,
            ..all_caps()
        };
    }));
    let h = start_with(name, &factory, |config, _| {
        config.key_store = Some(Arc::new(MemoryKeyStore::default()));
    });
    h.ready(&["p1", "p2"]).await;
    Rig { h, factory }
}

fn unread_of(r: &Rig, account: &str) -> u32 {
    r.h.core
        .accounts_rows()
        .into_iter()
        .find(|a| a.account_id == account)
        .map_or(0, |a| a.unread)
}

fn reads(r: &Rig, profile: &str) -> Vec<String> {
    r.factory
        .fake(profile)
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("mark_read") || c.starts_with("mark_unread"))
        .collect()
}

#[tokio::test]
async fn mark_all_of_an_account_reads_only_its_conversations_and_drops_the_marks() {
    let r = rig("catchup-account").await;
    let (f1, f2) = (r.factory.fake("p1"), r.factory.fake("p2"));
    f1.emit(Event::Message(msg("c1", "n1", "one", false, 50_000)));
    f2.emit(Event::Message(msg("c1", "n2", "two", false, 50_001)));
    r.h.send(Command::Comfort(ComfortCommand::MarkUnread {
        account: "corp:p1".into(),
        conversation: "c2".into(),
        unread: true,
    }));
    until_ok("counted", || {
        unread_of(&r, "corp:p1") == 2 && unread_of(&r, "corp:p2") == 1
    })
    .await;
    r.h.idle().await;
    let before = reads(&r, "p1").len();
    r.h.send(Command::Comfort(ComfortCommand::MarkAllRead {
        account: "corp:p1".into(),
        area: String::new(),
        space: String::new(),
    }));
    until_ok("read", || unread_of(&r, "corp:p1") == 0).await;
    until_ok("told", || reads(&r, "p1").len() >= before + 3).await;
    r.h.idle().await;
    let told = reads(&r, "p1").split_off(before);
    assert!(told.contains(&"mark_read c1".to_string()), "{told:?}");
    assert!(told.contains(&"mark_read c2".to_string()), "{told:?}");
    // Only the marked one gets its mark taken back on the service.
    assert_eq!(
        told.iter().filter(|c| c.starts_with("mark_unread")).count(),
        1,
        "{told:?}"
    );
    assert!(told.contains(&"mark_unread c2 false".to_string()));
    // The other account was not touched.
    assert_eq!(unread_of(&r, "corp:p2"), 1);
    assert!(reads(&r, "p2").is_empty(), "{:?}", reads(&r, "p2"));
    let saved = read_json(&r.h.dir.join("gui.json"));
    assert!(
        saved["comfort"]["markedUnread"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{saved}"
    );
}

#[tokio::test]
async fn mark_all_of_every_area_reads_every_account_and_nothing_without_unread() {
    let r = rig("catchup-all").await;
    let (f1, f2) = (r.factory.fake("p1"), r.factory.fake("p2"));
    f1.emit(Event::Message(msg("c2", "n1", "one", false, 50_000)));
    f2.emit(Event::Message(msg("c1", "n2", "two", false, 50_001)));
    until_ok("counted", || {
        unread_of(&r, "corp:p1") == 1 && unread_of(&r, "corp:p2") == 1
    })
    .await;
    r.h.send(Command::Comfort(ComfortCommand::MarkAllRead {
        account: String::new(),
        area: String::new(),
        space: String::new(),
    }));
    until_ok("read", || {
        reads(&r, "p1") == ["mark_read c2"] && reads(&r, "p2") == ["mark_read c1"]
    })
    .await;
    assert_eq!(unread_of(&r, "corp:p1") + unread_of(&r, "corp:p2"), 0);
    // Nothing is unread any more: a second time calls nothing.
    r.h.send(Command::Comfort(ComfortCommand::MarkAllRead {
        account: String::new(),
        area: String::new(),
        space: String::new(),
    }));
    r.h.idle().await;
    assert_eq!(reads(&r, "p1").len() + reads(&r, "p2").len(), 2);
}
