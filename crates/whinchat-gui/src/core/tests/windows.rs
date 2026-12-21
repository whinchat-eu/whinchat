//! Chats in windows of their own: the state of the windows, and what the hub keeps and restores.

use super::*;
use crate::core::state::WinOpen;
use crate::core::winprefs::{Geometry, MAX_WINDOWS};
use crate::core::{WindowCommand, WindowsView};

fn open(s: &mut State, a: &str, c: &str) -> (WinOpen, Option<crate::core::state::SelectJob>) {
    s.window_open(a, c, None, true)
}

fn json(s: &State) -> serde_json::Value {
    s.windows_json()
}

fn unread(s: &State, acct: &str, c: &str) -> u32 {
    s.conversation_rows()
        .into_iter()
        .find(|r| r.account_id == acct && r.conv_id == c)
        .unwrap()
        .unread
}

#[test]
fn a_window_takes_the_conversation_out_of_the_panes_and_keeps_its_own_history() {
    let (mut s, a, b) = two_accounts();
    let first = s.select(&a, "c1").unwrap();
    s.set_history(
        &a,
        &first.conversation,
        &[msg("c1", "m1", "one", false, 10)],
    );
    s.select_second(&b, "c9").unwrap();
    // Unknown conversations are refused.
    assert_eq!(open(&mut s, &a, "nope").0, WinOpen::Refused);
    // The conversation of the first pane moves into the window; the pane is empty then.
    let (res, job) = open(&mut s, &a, "c1");
    assert_eq!(res, WinOpen::Opened(1));
    let job = job.unwrap();
    assert_eq!(s.snapshot().current_conv_id, "");
    assert!(s.message_rows().is_empty());
    // The one of the second pane too.
    assert_eq!(open(&mut s, &b, "c9").0, WinOpen::Opened(2));
    assert_eq!(s.snapshot().second, "");
    // The history lands in the window only; so do new messages.
    assert!(s.set_history(&a, &job.conversation, &[msg("c1", "m1", "one", false, 10)]));
    assert_eq!(s.window_message_rows(1)[0].text, "one");
    s.apply_event(&a, Event::Message(msg("c1", "m2", "two", false, 20)));
    assert_eq!(s.window_message_rows(1).len(), 2);
    assert!(s.window_message_rows(2).is_empty());
    assert!(s.message_rows().is_empty());
    // An edit and a removal reach the window.
    let mut edited = msg("c1", "m2", "two, edited", false, 20);
    edited.edited = true;
    s.apply_event(&a, Event::MessageEdited(edited));
    assert_eq!(s.window_message_rows(1)[1].text, "two, edited");
    s.apply_event(
        &a,
        Event::MessageDeleted {
            conversation: ConversationId("c1".into()),
            message: MessageId("m2".into()),
        },
    );
    assert_eq!(s.window_message_rows(1).len(), 1);
}

#[test]
fn the_window_header_and_geometry_are_in_the_json() {
    let (mut s, a, _) = two_accounts();
    let g = Geometry::checked(10, 20, 400, 500);
    let (res, _) = s.window_open(&a, "c1", g, true);
    assert_eq!(res, WinOpen::Opened(1));
    let j = json(&s);
    let w = &j["windows"][0];
    assert_eq!(
        (w["id"].as_u64(), w["title"].as_str()),
        (Some(1), Some("Old"))
    );
    assert_eq!(w["accountId"], a);
    assert_eq!(w["key"], conv_key(&a, "c1"));
    assert_eq!(w["geometry"]["w"], 400);
    assert_eq!(
        (j["max"].as_u64(), j["restore"].as_bool()),
        (Some(8), Some(true))
    );
    // Moving it is remembered.
    let moved = Geometry::checked(30, 40, 500, 600).unwrap();
    assert_eq!(
        s.window_set_geometry(1, moved),
        Some((a.clone(), "c1".into()))
    );
    assert_eq!(json(&s)["windows"][0]["geometry"]["x"], 30);
    assert!(s.window_set_geometry(9, moved).is_none());
}

#[test]
fn a_chat_has_one_window_and_the_list_brings_it_forward() {
    let (mut s, a, _) = two_accounts();
    assert_eq!(open(&mut s, &a, "c1").0, WinOpen::Opened(1));
    let raised = |s: &State| json(s)["raise"]["n"].as_u64().unwrap();
    let before = raised(&s);
    // Opening it again, or choosing it in a pane, raises the window and opens nothing.
    let (again, job) = open(&mut s, &a, "c1");
    assert_eq!(again, WinOpen::Exists(1));
    assert!(job.is_none());
    assert!(s.select(&a, "c1").is_none());
    assert!(s.select_second(&a, "c1").is_none());
    assert_eq!(raised(&s), before + 3);
    assert_eq!(json(&s)["raise"]["id"], 1);
    assert_eq!(s.snapshot().current_conv_id, "");
    assert_eq!(json(&s)["windows"].as_array().unwrap().len(), 1);
}

#[test]
fn no_more_windows_than_the_maximum() {
    let (mut s, a, _) = two_accounts();
    let convs: Vec<_> = (0..MAX_WINDOWS + 2)
        .map(|i| conv(&format!("n{i}"), "x", Some(1)))
        .collect();
    s.set_conversations(&a, convs);
    for i in 0..MAX_WINDOWS {
        assert!(matches!(
            open(&mut s, &a, &format!("n{i}")).0,
            WinOpen::Opened(_)
        ));
    }
    assert_eq!(open(&mut s, &a, "n8").0, WinOpen::Refused);
    // One that is open still comes forward when the limit is reached.
    assert_eq!(open(&mut s, &a, "n3").0, WinOpen::Exists(4));
    assert!(s.window_close(2));
    assert!(matches!(open(&mut s, &a, "n8").0, WinOpen::Opened(_)));
    assert!(!s.window_close(99));
}

#[test]
fn sending_from_a_window_goes_to_its_conversation_and_stays_there() {
    let (mut s, a, _) = two_accounts();
    open(&mut s, &a, "c1");
    s.select(&a, "c2").unwrap();
    let sent = s.begin_send(&a, "c1", "from the window").unwrap();
    assert_eq!(sent.conversation.0, "c1");
    assert_eq!(s.window_message_rows(1).len(), 1);
    assert!(s.window_message_rows(1)[0].pending);
    assert!(s.message_rows().is_empty());
    s.finish_send(&sent.local_id, Err(ErrorKind::Network));
    assert!(s.window_message_rows(1)[0].failed);
    // A quote of a message of the window.
    let again = s
        .begin_send_with(&a, "c1", "answer", Some(&sent.local_id), &[])
        .unwrap();
    assert_eq!(again.reply_to.unwrap().0, sent.local_id);
}

#[test]
fn only_the_window_in_focus_counts_as_read() {
    let (mut s, a, b) = two_accounts();
    s.select(&a, "c2").unwrap();
    // Opened without the person asking (the restore): not the one worked in.
    s.window_open(&a, "c1", None, false);
    s.apply_event(&a, Event::Message(msg("c1", "m1", "unseen", false, 5)));
    assert_eq!(unread(&s, &a, "c1"), 1, "shown in a window nobody works in");
    // Working in the window reads it, and says so to the backend.
    let job = s.window_focus(1, true).expect("it had an unread message");
    assert_eq!(job.conversation.0, "c1");
    assert_eq!(unread(&s, &a, "c1"), 0);
    assert!(s.window_focus(1, true).is_none(), "nothing more to say");
    // While it is the one worked in, a message there is read at once; one for the main pane is not.
    s.apply_event(&a, Event::Message(msg("c1", "m2", "seen", false, 6)));
    s.apply_event(&a, Event::Message(msg("c2", "m3", "main", false, 7)));
    assert_eq!((unread(&s, &a, "c1"), unread(&s, &a, "c2")), (0, 1));
    assert_eq!(json(&s)["focused"], 1);
    // Left again: the window's chat counts as unread, the main pane's as before.
    s.window_focus(1, false);
    assert_eq!(json(&s)["focused"], 0);
    s.apply_event(&a, Event::Message(msg("c1", "m4", "later", false, 8)));
    assert_eq!(unread(&s, &a, "c1"), 1);
    // The main window is worked in again (id 0): no window is the focus.
    s.window_focus(1, true);
    assert_eq!(json(&s)["focused"], 1);
    assert!(s.window_focus(0, true).is_none());
    assert_eq!(json(&s)["focused"], 0);
    // A window that is closed is not the focus any more.
    s.window_focus(1, true);
    s.window_close(1);
    assert_eq!(json(&s)["focused"], 0);
    let _ = b;
}

#[test]
fn a_window_goes_with_its_account() {
    let (mut s, a, b) = two_accounts();
    open(&mut s, &a, "c1");
    open(&mut s, &b, "c9");
    s.set_accounts_state(&b, AccState::Blocked);
    assert_eq!(json(&s)["windows"].as_array().unwrap().len(), 1);
    s.remove_slot(&a);
    assert!(json(&s)["windows"].as_array().unwrap().is_empty());
}

#[test]
fn the_panic_lock_empties_the_windows_and_the_titles_follow_the_language() {
    let (mut s, a, _) = two_accounts();
    let (_, job) = open(&mut s, &a, "c1");
    let job = job.unwrap();
    s.set_history(
        &a,
        &job.conversation,
        &[msg("c1", "m1", "secret", false, 1)],
    );
    let open_now = s.lock_clear();
    assert_eq!(open_now.windows, vec![(a.clone(), "c1".to_string())]);
    assert!(s.window_message_rows(1).is_empty());
    assert_eq!(
        json(&s)["windows"].as_array().unwrap().len(),
        1,
        "the window stays"
    );
    assert_eq!(
        s.win_history_jobs(&a).len(),
        1,
        "its history can be loaded again"
    );
    s.set_language("de");
    assert_eq!(json(&s)["windows"][0]["title"], "Old");
}

#[test]
fn history_jobs_after_a_resync_include_the_windows() {
    let (mut s, a, _) = two_accounts();
    s.select(&a, "c2").unwrap();
    open(&mut s, &a, "c1");
    assert_eq!(s.history_jobs(&a).len(), 2);
}

// ---- the hub ----

fn view(h: &Harness) -> WindowsView {
    h.core.windows_view()
}

fn open_cmd(account: &str, conversation: &str) -> Command {
    Command::Window(WindowCommand::Open {
        account: account.into(),
        conversation: conversation.into(),
    })
}

fn saved_windows(dir: &std::path::Path) -> serde_json::Value {
    read_json(&dir.join("gui.json"))["windows"].clone()
}

#[tokio::test]
async fn a_window_is_opened_remembered_and_comes_back_at_the_next_start() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("windows-restore", &factory);
    h.ready(&["p1"]).await;
    h.send(open_cmd("corp:p1", "c1"));
    until_ok("window", || view(&h).ids_json == "[1]").await;
    until_ok("history", || !h.core.window_message_rows(1).is_empty()).await;
    assert!(h.core.message_rows().is_empty());
    // Its place is kept.
    h.send(Command::Window(WindowCommand::Geometry {
        id: 1,
        x: 11,
        y: 22,
        w: 444,
        h: 555,
    }));
    until_ok("saved", || {
        saved_windows(&h.dir)[0]["geometry"]["w"] == 444 && saved_windows(&h.dir)[0]["open"] == true
    })
    .await;
    // Nonsense is not kept.
    h.send(Command::Window(WindowCommand::Geometry {
        id: 1,
        x: 0,
        y: 0,
        w: 3,
        h: 3,
    }));
    // The program ends: the windows close, but stay in the list.
    h.send(Command::Window(WindowCommand::BeginQuit));
    h.send(Command::Window(WindowCommand::Close(1)));
    h.idle().await;
    let dir = h.dir.clone();
    until_ok("still open in the file", || {
        let w = saved_windows(&dir);
        w[0]["open"] == true && w[0]["geometry"]["w"] == 444
    })
    .await;
    drop(h);
    let f2 = FakeFactory::new(&["p1"]);
    let again = start_in(dir.clone(), &f2, |_, _| {});
    again.ready(&["p1"]).await;
    until_ok("restored", || view(&again).ids_json == "[1]").await;
    let state: serde_json::Value = serde_json::from_str(&view(&again).state_json).unwrap();
    assert_eq!(state["windows"][0]["geometry"]["x"], 11);
    assert_eq!(state["windows"][0]["convId"], "c1");
    until_ok("history", || !again.core.window_message_rows(1).is_empty()).await;
    // Not worked in: nothing was said to the service.
    assert_eq!(view(&again).focused, 0);
}

#[tokio::test]
async fn closing_a_window_by_hand_forgets_that_it_was_open() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("windows-close", &factory);
    h.ready(&["p1"]).await;
    h.send(open_cmd("corp:p1", "c1"));
    until_ok("window", || view(&h).ids_json == "[1]").await;
    h.send(Command::Window(WindowCommand::Close(1)));
    until_ok("closed", || view(&h).ids_json == "[]").await;
    until_ok("saved", || saved_windows(&h.dir)[0]["open"] == false).await;
    // A chat that is gone at the service is not opened by the restore.
    h.send(Command::SetUi("restoreWindows".into(), "false".into()));
    until_ok("setting", || {
        serde_json::from_str::<serde_json::Value>(&view(&h).state_json).unwrap()["restore"] == false
    })
    .await;
}

#[tokio::test]
async fn without_the_choice_nothing_comes_back_and_the_list_is_cleared() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("windows-no-restore", &factory);
    h.ready(&["p1"]).await;
    h.send(open_cmd("corp:p1", "c1"));
    until_ok("window", || view(&h).ids_json == "[1]").await;
    until_ok("saved", || saved_windows(&h.dir)[0]["open"] == true).await;
    h.send(Command::SetUi("restoreWindows".into(), "false".into()));
    until_ok("file", || {
        read_json(&h.dir.join("gui.json"))["restoreWindows"] == false
    })
    .await;
    h.send(Command::Window(WindowCommand::BeginQuit));
    let dir = h.dir.clone();
    drop(h);
    let again = start_in(dir.clone(), &FakeFactory::new(&["p1"]), |_, _| {});
    again.ready(&["p1"]).await;
    again.idle().await;
    assert_eq!(view(&again).ids_json, "[]");
    until_ok("cleared", || saved_windows(&dir)[0]["open"] == false).await;
}

#[tokio::test]
async fn a_chat_that_is_gone_is_not_restored_and_a_wipe_forgets_the_windows() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("windows-gone", &factory, |_, dir| {
        // An earlier run left a window of a conversation that does not exist any more.
        std::fs::write(
            dir.join("gui.json"),
            r#"{"windows":[{"account":"corp:p1","conversation":"gone","open":true,"geometry":null}]}"#,
        )
        .unwrap();
    });
    h.ready(&["p1"]).await;
    h.idle().await;
    assert_eq!(view(&h).ids_json, "[]");
    until_ok("not open in the file", || {
        saved_windows(&h.dir)[0]["open"] == false
    })
    .await;
    // Delete all local data: the windows are gone, the file holds none.
    h.send(open_cmd("corp:p1", "c1"));
    until_ok("window", || view(&h).ids_json == "[1]").await;
    h.send(Command::DeleteAllLocalData);
    until_ok("wiped", || view(&h).ids_json == "[]").await;
    until_ok("file gone", || !h.dir.join("gui.json").exists()).await;
}

#[tokio::test]
async fn a_notification_for_a_chat_in_a_window_raises_that_window_not_the_main_one() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("windows-notify", &factory);
    h.ready(&["p1"]).await;
    h.send(open_cmd("corp:p1", "c1"));
    until_ok("window", || view(&h).ids_json == "[1]").await;
    let raised = |h: &Harness| {
        serde_json::from_str::<serde_json::Value>(&view(h).state_json).unwrap()["raise"]["n"]
            .as_u64()
            .unwrap()
    };
    let (before, shown) = (raised(&h), h.core.notify_view().show_request);
    h.send(Command::Notify(crate::core::NotifyCommand::Open {
        account: "corp:p1".into(),
        conversation: "c1".into(),
    }));
    until_ok("raised", || raised(&h) > before).await;
    assert_eq!(
        h.core.notify_view().show_request,
        shown,
        "the main window stays"
    );
    assert_eq!(h.core.snapshot().current_conv_id, "");
    // A chat without a window opens in the main window as before.
    h.send(Command::Notify(crate::core::NotifyCommand::Open {
        account: "corp:p1".into(),
        conversation: "c2".into(),
    }));
    h.until("selected", |s| s.current_conv_id == "c2").await;
}
