//! The split view's second conversation, what counts as read, and the saved display choices.

use super::*;

fn second_json(s: &State) -> serde_json::Value {
    serde_json::from_str(&s.snapshot().second).unwrap()
}

#[test]
fn the_second_pane_has_its_own_history_header_and_sends_to_its_conversation() {
    let (mut s, a, b) = two_accounts();
    assert_eq!(s.snapshot().second, "");
    let first = s.select(&a, "c1").unwrap();
    s.set_history(
        &a,
        &first.conversation,
        &[msg("c1", "m1", "one", false, 10)],
    );
    // The same conversation cannot be in both panes; an unknown one is refused.
    assert!(s.select_second(&a, "c1").is_none());
    assert!(s.select_second(&a, "nope").is_none());
    let job = s.select_second(&b, "c9").unwrap();
    assert_eq!(job.conversation.0, "c9");
    let json = second_json(&s);
    assert_eq!(
        (json["title"].as_str(), json["accountId"].as_str()),
        (Some("Mid"), Some(b.as_str()))
    );
    assert_eq!(json["accountAbbr"], s.accounts_rows()[1].abbr);
    assert_eq!(s.snapshot().focused_pane, 1);
    // The first pane keeps its selection and rows.
    assert_eq!(s.snapshot().current_conv_id, "c1");
    assert_eq!(s.message_rows().len(), 1);
    // A history for the second pane lands there only.
    assert!(s.set_history(&b, &job.conversation, &[msg("c9", "x1", "other", false, 5)]));
    assert_eq!(s.second_message_rows()[0].text, "other");
    assert_eq!(s.message_rows()[0].text, "one");
    // A message of the second conversation shows in the second pane only.
    s.apply_event(&b, Event::Message(msg("c9", "x2", "more", false, 6)));
    assert_eq!(
        (s.second_message_rows().len(), s.message_rows().len()),
        (2, 1)
    );
    // A draft goes to the pane it was written in.
    let sent = s.begin_send(&b, "c9", "from pane two").unwrap();
    assert_eq!(sent.conversation.0, "c9");
    assert_eq!(s.second_message_rows().len(), 3);
    assert!(s.second_message_rows()[2].pending);
    assert_eq!(s.message_rows().len(), 1);
    s.finish_send(&sent.local_id, Err(ErrorKind::Network));
    assert!(s.second_message_rows()[2].failed);
    assert!(
        s.begin_send(&b, "c1", "wrong").is_none(),
        "not shown in any pane"
    );
    // Choosing the second pane's conversation in the first pane moves it over.
    assert!(s.select(&b, "c9").is_some());
    assert_eq!(s.snapshot().second, "");
    assert_eq!(s.snapshot().focused_pane, 0);
}

#[test]
fn only_the_conversation_in_the_focused_pane_counts_as_read() {
    let (mut s, a, b) = two_accounts();
    s.select(&a, "c1").unwrap();
    s.select_second(&b, "c9").unwrap();
    let unread = |s: &State, acct: &str, c: &str| {
        s.conversation_rows()
            .into_iter()
            .find(|r| r.account_id == acct && r.conv_id == c)
            .unwrap()
            .unread
    };
    // Pane two is focused: a message for it is read, one for pane one is shown but unread.
    s.apply_event(&b, Event::Message(msg("c9", "x1", "to two", false, 5)));
    s.apply_event(&a, Event::Message(msg("c1", "m1", "to one", false, 6)));
    assert_eq!((unread(&s, &b, "c9"), unread(&s, &a, "c1")), (0, 1));
    assert_eq!(s.message_rows().len(), 1, "it is shown anyway");
    // Back to pane one: its conversation is read now, and the hub is told.
    let job = s.set_focus(0).expect("it had unread messages");
    assert_eq!(job.conversation.0, "c1");
    assert_eq!(unread(&s, &a, "c1"), 0);
    assert!(s.set_focus(0).is_none(), "nothing left to say");
    // Now pane two is the one that counts as unread.
    s.apply_event(&b, Event::Message(msg("c9", "x2", "again", false, 7)));
    assert_eq!(unread(&s, &b, "c9"), 1);
    assert_eq!(s.set_focus(1).unwrap().conversation.0, "c9");
    assert_eq!(unread(&s, &b, "c9"), 0);
    // A list reload does not bring back the unread count of the conversation in focus.
    let mut again = conv("c9", "Mid", Some(5_000));
    again.unread = 4;
    s.set_conversations(&b, vec![again]);
    assert_eq!(unread(&s, &b, "c9"), 0);
    // Without a second pane the focus is the first one.
    s.close_second();
    assert!(s.set_focus(1).is_none());
    assert_eq!(s.snapshot().focused_pane, 0);
}

#[test]
fn the_second_pane_goes_with_its_account() {
    let (mut s, a, b) = two_accounts();
    s.select(&a, "c1").unwrap();
    s.select_second(&b, "c9").unwrap();
    s.set_accounts_state(&b, AccState::Blocked);
    assert_eq!(s.snapshot().second, "");
    assert_eq!(s.snapshot().focused_pane, 0);
    assert!(s.second_message_rows().is_empty());
    assert_eq!(s.snapshot().current_conv_id, "c1");
    s.select_second(&a, "c2").unwrap();
    s.remove_slot(&a);
    assert_eq!(s.snapshot().second, "");
}

#[tokio::test]
async fn a_read_receipt_goes_out_for_the_pane_in_focus_only() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("second-pane", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    let marked = |c: &str| {
        f.calls()
            .iter()
            .filter(|x| **x == format!("mark_read {c}"))
            .count()
    };
    h.select("corp:p1", "c1");
    until_ok("c1 read", || marked("c1") == 1).await;
    h.send(Command::SelectSecond {
        account: "corp:p1".into(),
        conversation: "c2".into(),
    });
    until_ok("second shown", || {
        h.core.snapshot().second.contains("\"c2\"")
    })
    .await;
    until_ok("c2 read", || marked("c2") == 1).await;
    // The person goes back to pane one: nothing was unread there, no new receipt.
    h.send(Command::FocusPane(0));
    // A message for the first pane's conversation while pane two is the one in use.
    h.send(Command::FocusPane(1));
    h.idle().await;
    f.emit(Event::Message(msg("c1", "late", "hello", false, 99)));
    until_ok("unread", || {
        h.core
            .conversation_rows()
            .iter()
            .any(|r| r.conv_id == "c1" && r.unread == 1)
    })
    .await;
    assert_eq!(marked("c1"), 1, "shown but not worked in: not read");
    h.send(Command::FocusPane(0));
    until_ok("read on focus", || marked("c1") == 2).await;
    assert!(h.core.conversation_rows().iter().all(|r| r.unread == 0));
    // Closing the second pane.
    h.send(Command::SelectSecond {
        account: String::new(),
        conversation: String::new(),
    });
    until_ok("closed", || h.core.snapshot().second.is_empty()).await;
    assert!(h.core.second_message_rows().is_empty());
}

#[tokio::test]
async fn display_choices_are_saved_and_a_command_line_override_is_not() {
    let factory = FakeFactory::new(&[]);
    let h = start_with("ui-choices", &factory, |c, _| {
        c.font_scale_override = Some(140);
        c.compact_override = Some(true);
    });
    let s = h.core.snapshot();
    assert_eq!((s.font_scale, s.compact, s.split_ratio), (140, true, 50));
    assert_eq!(
        (s.send_mode.as_str(), s.reduced_motion.as_str()),
        ("enter", "system")
    );
    h.send(Command::SetUi("sendMode".into(), "ctrl-enter".into()));
    h.send(Command::SetUi("splitRatio".into(), "99".into()));
    h.send(Command::SetUi("split".into(), "true".into()));
    h.send(Command::SetUi("fontScale".into(), "banana".into()));
    h.send(Command::SetUi("nope".into(), "1".into()));
    let path = h.dir.join("gui.json");
    until_ok("saved", || {
        let j = read_json(&path);
        j["splitRatio"] == 75 && j["sendMode"] == "ctrl-enter" && j["split"] == true
    })
    .await;
    let j = read_json(&path);
    assert_eq!(j["fontScale"], 100, "the override of this run is not saved");
    assert_eq!(j["compact"], false);
    assert_eq!(h.core.snapshot().font_scale, 140);
    // A later run reads them.
    let again = start_in(h.dir.clone(), &factory, |_, _| {});
    let s = again.core.snapshot();
    assert_eq!((s.font_scale, s.split, s.split_ratio), (100, true, 75));
    assert_eq!(s.send_mode, "ctrl-enter");
}

#[test]
fn an_own_message_that_failed_later_replaces_its_echo_as_failed() {
    let (mut s, a, _) = two_accounts();
    s.select(&a, "c1").unwrap();
    let sent = s.begin_send(&a, "c1", "queued").unwrap();
    // Queued by the service: the call returned, the message shows as sent.
    s.finish_send(&sent.local_id, Ok(()));
    assert!(!s.message_rows()[0].failed);
    // The service refuses it later.
    let failed = Message {
        failed: true,
        ..msg("c1", "t1", "queued", true, 10)
    };
    s.apply_event(&a, Event::Message(failed));
    let rows = s.message_rows();
    assert_eq!(rows.len(), 1, "no second copy");
    assert!(rows[0].failed);
}

#[test]
fn a_failed_echo_and_the_same_failed_message_in_the_history_show_once() {
    let (mut s, a, _) = two_accounts();
    let job = s.select(&a, "c1").unwrap();
    let sent = s.begin_send(&a, "c1", "refused").unwrap();
    s.finish_send(&sent.local_id, Err(ErrorKind::Network));
    assert!(s.message_rows()[0].failed);
    // The service kept the refused message in its history.
    let failed = Message {
        failed: true,
        ..msg("c1", "t1", "refused", true, 10)
    };
    s.set_history(&a, &job.conversation, &[failed]);
    let rows = s.message_rows();
    assert_eq!(rows.len(), 1, "no second failed copy");
    assert!(rows[0].failed);
}
