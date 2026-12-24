//! Verifying people, the people of a conversation and the key backup,
//! against the fake backend. Synthetic names only; the recovery keys below are
//! made up and open nothing.

use serde_json::Value;
use whinchat_protocol::{
    KeyBackupState, Member, Person, Verification, VerificationInfo, VerificationState,
};

use super::*;
use crate::core::KeyCommand;
use crate::core::notify::{NotificationSink, RecordingSink};

const KEY: &str = "EsTc DEMO 0000 1111";

fn keys() -> Command {
    Command::Keys(KeyCommand::CloseBackup)
}

async fn rig(name: &str) -> (Arc<FakeFactory>, Harness, Arc<RecordingSink>) {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        let mut c = f.caps.lock().unwrap();
        c.device_verification = true;
        c.key_backup = true;
    }));
    let sink = Arc::new(RecordingSink::default());
    let s = sink.clone();
    let h = start_with(name, &factory, move |config, _| {
        config.notify_sink = Some(s as Arc<dyn NotificationSink>);
    });
    h.ready(&["p1"]).await;
    (factory, h, sink)
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn member(id: &str, name: &str, v: Verification) -> Member {
    Member {
        person: Person {
            id: AccountId(id.into()),
            display_name: name.into(),
            detail: Some(id.into()),
        },
        verification: v,
    }
}

fn person_event(id: &str, with: &str, state: VerificationState) -> Event {
    Event::Verification(VerificationInfo {
        id: VerificationId(id.into()),
        with: AccountId(with.into()),
        state,
    })
}

#[tokio::test]
async fn a_person_is_asked_to_verify_and_the_dialog_names_them() {
    let (factory, h, _) = rig("keys-person").await;
    let f = factory.fake("p1");
    h.send(Command::Keys(KeyCommand::StartPersonVerification {
        account: "corp:p1".into(),
        person: "@bob:x.invalid".into(),
    }));
    h.until("waiting", |s| {
        s.verify_json.contains(r#""state":"waiting""#)
    })
    .await;
    assert!(
        f.calls()
            .contains(&"start_verification p1-acct @bob:x.invalid".to_string())
    );
    let v = json_of(&h.core.snapshot().verify_json);
    assert_eq!(
        (v["with"].as_str(), v["account"].as_str()),
        (Some("@bob:x.invalid"), Some("corp:p1"))
    );
    // The own account is the flow with another device: no person.
    h.send(Command::CloseVerification);
    h.until("idle", |s| s.verify_json.contains(r#""state":"idle""#))
        .await;
    h.send(Command::StartVerification("corp:p1".into()));
    h.until("waiting", |s| {
        s.verify_json.contains(r#""state":"waiting""#)
    })
    .await;
    assert_eq!(json_of(&h.core.snapshot().verify_json)["with"], "");
}

#[tokio::test]
async fn an_incoming_request_of_a_person_is_announced_and_never_accepted_by_itself() {
    let (factory, h, sink) = rig("keys-incoming").await;
    let f = factory.fake("p1");
    f.emit(person_event(
        "v5",
        "@bob:x.invalid",
        VerificationState::Requested,
    ));
    h.until("requested", |s| {
        s.verify_json.contains(r#""state":"requested""#)
    })
    .await;
    let v = json_of(&h.core.snapshot().verify_json);
    assert_eq!(v["with"], "@bob:x.invalid");
    let sent = sink.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].body.contains("@bob:x.invalid"), "{:?}", sent[0]);
    assert_eq!(sent[0].account, "corp:p1");
    assert!(sent[0].conversation.is_empty());
    // Strictly the person's answer: nothing was sent to the backend.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        f.calls()
            .iter()
            .all(|c| !c.starts_with("accept_verification"))
    );
    h.send(Command::AcceptVerification("corp:p1".into()));
    until_ok("accepted", || {
        f.calls().contains(&"accept_verification v5".to_string())
    })
    .await;
    // Declining ends it at the backend.
    h.send(Command::CancelVerification("corp:p1".into()));
    until_ok("cancelled", || {
        f.calls().contains(&"cancel_verification v5".to_string())
    })
    .await;
}

#[tokio::test]
async fn a_request_of_another_device_of_the_account_has_no_person_but_is_announced() {
    let (factory, h, sink) = rig("keys-device").await;
    factory
        .fake("p1")
        .emit(person_event("v6", "p1-acct", VerificationState::Requested));
    h.until("requested", |s| {
        s.verify_json.contains(r#""state":"requested""#)
    })
    .await;
    assert_eq!(json_of(&h.core.snapshot().verify_json)["with"], "");
    assert_eq!(sink.sent().len(), 1);
    assert!(!sink.sent()[0].body.contains('@'));
}

#[tokio::test]
async fn hidden_notification_content_does_not_name_the_person() {
    let (factory, h, sink) = rig("keys-hidden").await;
    h.send(Command::SetNotificationHideContent(true));
    h.until("hidden", |s| s.notification_hide_content).await;
    factory.fake("p1").emit(person_event(
        "v7",
        "@bob:x.invalid",
        VerificationState::Requested,
    ));
    h.until("requested", |s| {
        s.verify_json.contains(r#""state":"requested""#)
    })
    .await;
    assert!(!sink.sent()[0].body.contains("bob"));
}

#[tokio::test]
async fn the_members_come_with_their_verification_and_refresh_when_one_is_verified() {
    let (factory, h, _) = rig("keys-members").await;
    let f = factory.fake("p1");
    *f.members.lock().unwrap() = vec![
        member("@bob:x.invalid", "Demo Bob", Verification::Unverified),
        member("@carol:x.invalid", "Demo Carol", Verification::Verified),
    ];
    h.send(Command::Keys(KeyCommand::LoadMembers {
        account: "corp:p1".into(),
        conversation: "c1".into(),
    }));
    h.until("ready", |s| s.members_json.contains(r#""state":"ready""#))
        .await;
    let m = json_of(&h.core.snapshot().members_json);
    assert_eq!(m["truncated"], false);
    assert_eq!(m["members"][0]["name"], "Demo Bob");
    assert_eq!(m["members"][0]["verification"], "unverified");
    assert_eq!(m["members"][1]["verification"], "verified");
    // Bob gets verified: the list is read again and shows it.
    *f.members.lock().unwrap() = vec![
        member("@bob:x.invalid", "Demo Bob", Verification::Verified),
        member("@carol:x.invalid", "Demo Carol", Verification::Verified),
    ];
    f.emit(person_event(
        "v1",
        "@bob:x.invalid",
        VerificationState::Done,
    ));
    h.until("refreshed", |s| {
        json_of(&s.members_json)["members"][0]["verification"] == "verified"
    })
    .await;
    h.send(Command::Keys(KeyCommand::CloseMembers));
    h.until("idle", |s| s.members_json.contains(r#""state":"idle""#))
        .await;
}

#[tokio::test]
async fn a_member_list_the_host_cut_is_shown_as_incomplete() {
    let (factory, h, _) = rig("keys-members-cut").await;
    let f = factory.fake("p1");
    *f.members.lock().unwrap() = vec![member(
        "@bob:x.invalid",
        "Demo Bob",
        Verification::Unverified,
    )];
    f.members_cut.store(true, Ordering::Relaxed);
    h.send(Command::Keys(KeyCommand::LoadMembers {
        account: "corp:p1".into(),
        conversation: "c1".into(),
    }));
    h.until("ready", |s| s.members_json.contains(r#""state":"ready""#))
        .await;
    let m = json_of(&h.core.snapshot().members_json);
    assert_eq!(m["truncated"], true);
    assert_eq!(m["members"][0]["name"], "Demo Bob");
}

#[tokio::test]
async fn members_of_a_backend_without_verification_are_refused_without_a_call() {
    let factory = FakeFactory::new(&["p2"]);
    let h = start("keys-members-none", &factory);
    h.ready(&["p2"]).await;
    h.send(Command::Keys(KeyCommand::LoadMembers {
        account: "corp:p2".into(),
        conversation: "c1".into(),
    }));
    h.until("failed", |s| s.members_json.contains(r#""state":"failed""#))
        .await;
    assert!(
        factory
            .fake("p2")
            .calls()
            .iter()
            .all(|c| !c.starts_with("list_members"))
    );
}

#[tokio::test]
async fn the_key_backup_is_set_up_only_on_request_and_the_key_is_handed_out_once() {
    let (factory, h, _) = rig("keys-backup").await;
    let f = factory.fake("p1");
    assert!(h.core.accounts_rows()[0].cap_key_backup);
    // Reading the state is not setting it up.
    h.send(Command::Keys(KeyCommand::RefreshBackup("corp:p1".into())));
    h.until("disabled", |s| {
        s.key_backup_json.contains(r#""state":"disabled""#)
    })
    .await;
    assert!(f.calls().iter().all(|c| c != "enable_key_backup"));
    assert_eq!(h.core.take_recovery_key("corp:p1"), "");

    h.send(Command::Keys(KeyCommand::EnableBackup("corp:p1".into())));
    h.until("key waits", |s| {
        s.key_backup_json.contains(r#""keyWaiting":true"#)
    })
    .await;
    let snap = h.core.snapshot();
    assert!(!snap.key_backup_json.contains("EsTc") && !snap.key_backup_json.contains("DEMO"));
    assert!(!format!("{:?}", h.core.snapshot().key_backup_json).contains(KEY));
    assert_eq!(json_of(&snap.key_backup_json)["state"], "enabled");
    // Another account cannot take it; the right one does, once.
    assert_eq!(h.core.take_recovery_key("corp:other"), "");
    assert_eq!(h.core.take_recovery_key("corp:p1"), KEY);
    assert_eq!(h.core.take_recovery_key("corp:p1"), "");
    h.until("no key", |s| {
        s.key_backup_json.contains(r#""keyWaiting":false"#)
    })
    .await;
    // The call log of the backend does not hold the key either.
    assert!(f.calls().iter().all(|c| !c.contains("DEMO")));
}

#[tokio::test]
async fn closing_the_backup_dialog_drops_a_key_nobody_took() {
    let (_, h, _) = rig("keys-backup-close").await;
    h.send(Command::Keys(KeyCommand::EnableBackup("corp:p1".into())));
    h.until("key waits", |s| {
        s.key_backup_json.contains(r#""keyWaiting":true"#)
    })
    .await;
    h.send(keys());
    h.until("idle", |s| s.key_backup_json.contains(r#""state":"idle""#))
        .await;
    assert_eq!(h.core.take_recovery_key("corp:p1"), "");
}

#[tokio::test]
async fn a_backup_is_restored_with_the_typed_key_and_a_wrong_key_is_an_error() {
    let (factory, h, _) = rig("keys-restore").await;
    let f = factory.fake("p1");
    *f.backup.lock().unwrap() = KeyBackupState::Incomplete;
    h.send(Command::Keys(KeyCommand::RefreshBackup("corp:p1".into())));
    h.until("incomplete", |s| {
        s.key_backup_json.contains(r#""state":"incomplete""#)
    })
    .await;
    h.send(Command::Keys(KeyCommand::RestoreBackup {
        account: "corp:p1".into(),
        key: Password("EsTc WRONG".into()),
    }));
    h.until("error", |s| {
        !json_of(&s.key_backup_json)["error"]
            .as_str()
            .unwrap()
            .is_empty()
    })
    .await;
    assert_eq!(
        json_of(&h.core.snapshot().key_backup_json)["state"],
        "incomplete"
    );
    h.send(Command::Keys(KeyCommand::RestoreBackup {
        account: "corp:p1".into(),
        key: Password(KEY.into()),
    }));
    h.until("restored", |s| {
        s.key_backup_json.contains(r#""restored":true"#)
    })
    .await;
    let v = json_of(&h.core.snapshot().key_backup_json);
    assert_eq!(
        (v["state"].as_str(), v["error"].as_str()),
        (Some("enabled"), Some(""))
    );
    assert!(f.calls().iter().all(|c| !c.contains("DEMO")));
}

#[tokio::test]
async fn a_backend_without_key_backup_is_not_asked() {
    let factory = FakeFactory::new(&["p2"]);
    let h = start("keys-backup-none", &factory);
    h.ready(&["p2"]).await;
    assert!(!h.core.accounts_rows()[0].cap_key_backup);
    h.send(Command::Keys(KeyCommand::EnableBackup("corp:p2".into())));
    h.send(Command::Keys(KeyCommand::RefreshBackup("corp:p2".into())));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        factory
            .fake("p2")
            .calls()
            .iter()
            .all(|c| !c.contains("key_backup"))
    );
    assert_eq!(json_of(&h.core.snapshot().key_backup_json)["state"], "idle");
}
